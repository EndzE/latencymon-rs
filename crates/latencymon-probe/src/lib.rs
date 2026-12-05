use crossbeam_channel::Sender;
use latencymon_core::{BackendKind, CpuSpeedCheck, MeasuringMethod, MeasuringMode};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;
use thiserror::Error;

/// Ring-0 features that require a signed kernel-mode driver (explicitly out of scope for now).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ring0Capability {
    InterruptToDpcLatency,
    SmiAndCpuStallMeasurement,
    InDepthIrqlTightLoopTests,
}

impl Ring0Capability {
    pub fn title(self) -> &'static str {
        match self {
            Self::InterruptToDpcLatency => "Interrupt to DPC Latency (Ring-0)",
            Self::SmiAndCpuStallMeasurement => "SMI & CPU Stall Measurement",
            Self::InDepthIrqlTightLoopTests => "In-Depth Latency Tests (IRQL Tight Loops)",
        }
    }

    pub fn placeholder_reason(self) -> &'static str {
        match self {
            Self::InterruptToDpcLatency => {
                "Measuring raw hardware interrupt to DPC dispatch latency requires a kernel-mode driver (out of scope for this portable user-mode build)."
            }
            Self::SmiAndCpuStallMeasurement => {
                "Detecting firmware System Management Interrupts (SMIs) and masked-interrupt CPU stalls requires executing tight loops at elevated IRQL in ring-0."
            }
            Self::InDepthIrqlTightLoopTests => {
                "In-Depth Latency Tests run isolated tight loops at HIGH_LEVEL, CLOCK_LEVEL, and DISPATCH_LEVEL IRQLs with maskable interrupts disabled, requiring a kernel-mode driver."
            }
        }
    }
}

#[derive(Debug, Error)]
pub enum ProbeError {
    #[error("{0} requires a kernel-mode driver (planned placeholder; out of scope for now)")]
    RequiresKernelDriver(&'static str),
    #[error("probe failed: {0}")]
    Runtime(#[from] anyhow::Error),
}

#[derive(Debug, Clone)]
pub struct ProbeConfig {
    pub method: MeasuringMethod,
    pub mode: MeasuringMode,
    pub interval_ms: u32,
    pub monitored_cpus: Vec<u32>,
    /// When `true` (e.g., `MeasuringMethod::KernelTimer`), directly emits waitable-timer
    /// overshoot samples. When `false` (`MeasuringMethod::InterruptToUserProcess`), the
    /// thread still drives periodic `TIME_CRITICAL` timer wakeups while ETW measures exact
    /// kernel `ReadyThread` -> `CSwitch` dispatch latency on `probe_tid()`.
    pub emit_timer_overshoot: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ProbeSample {
    pub cpu_index: u32,
    pub latency_us: f64,
}

/// Abstraction between the active User-Mode probe backend and a future Ring-0 kernel driver backend.
pub trait LatencyProbeBackend: Send {
    fn backend_kind(&self) -> BackendKind;

    fn supports(&self, cap: Ring0Capability) -> bool;

    fn start(&mut self, config: ProbeConfig, tx: Sender<ProbeSample>) -> Result<(), ProbeError>;

    fn stop(&mut self);

    fn run_in_depth_irql_tests(&mut self) -> Result<(), ProbeError> {
        Err(ProbeError::RequiresKernelDriver(
            Ring0Capability::InDepthIrqlTightLoopTests.title(),
        ))
    }
}

/// Zero-driver, Secure Boot & HVCI-safe user-mode active latency probe.
///
/// Uses Windows 10/11 `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` paired with a
/// `THREAD_PRIORITY_TIME_CRITICAL` thread and sub-microsecond QPC timestamps to measure
/// kernel timer -> dispatcher -> user-mode thread wakeup latency across monitored CPUs
/// (supporting multi-group >64 CPU topologies via `SetThreadGroupAffinity`).
#[derive(Default)]
pub struct UserModeBackend {
    stop_flag: Arc<AtomicBool>,
    probe_tid: Arc<AtomicU32>,
    worker: Option<JoinHandle<()>>,
}

impl UserModeBackend {
    pub fn new() -> Self {
        Self {
            stop_flag: Arc::new(AtomicBool::new(false)),
            probe_tid: Arc::new(AtomicU32::new(0)),
            worker: None,
        }
    }

    /// Returns a shared handle to the active probe worker's OS thread ID (`0` when stopped).
    /// Passed to the ETW consumer so `ReadyThread` -> `CSwitch` events for this thread
    /// yield exact, unquantized kernel-to-user-process dispatch latency.
    pub fn probe_tid(&self) -> Arc<AtomicU32> {
        self.probe_tid.clone()
    }
}

impl LatencyProbeBackend for UserModeBackend {
    fn backend_kind(&self) -> BackendKind {
        BackendKind::UserModeEtwAndProbe
    }

    fn supports(&self, _cap: Ring0Capability) -> bool {
        false
    }

    fn start(&mut self, config: ProbeConfig, tx: Sender<ProbeSample>) -> Result<(), ProbeError> {
        if config.method.requires_kernel_driver() {
            return Err(ProbeError::RequiresKernelDriver(
                Ring0Capability::InterruptToDpcLatency.title(),
            ));
        }
        self.stop();

        if config.method == MeasuringMethod::None {
            return Ok(());
        }

        self.stop_flag.store(false, Ordering::SeqCst);
        self.probe_tid.store(0, Ordering::SeqCst);
        let stop_flag = self.stop_flag.clone();
        let probe_tid = self.probe_tid.clone();

        let worker = std::thread::Builder::new()
            .name("latencymon-latency-probe".into())
            .spawn(move || {
                run_user_mode_probe_loop(config, tx, stop_flag, probe_tid);
            })
            .map_err(|e| ProbeError::Runtime(anyhow::anyhow!("failed to spawn probe thread: {e}")))?;

        self.worker = Some(worker);
        Ok(())
    }

    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.probe_tid.store(0, Ordering::SeqCst);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for UserModeBackend {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
fn run_user_mode_probe_loop(
    config: ProbeConfig,
    tx: Sender<ProbeSample>,
    stop_flag: Arc<AtomicBool>,
    probe_tid: Arc<AtomicU32>,
) {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    use windows::Win32::System::SystemInformation::GROUP_AFFINITY;
    use windows::Win32::System::Threading::{
        AVRT_PRIORITY_CRITICAL, AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
        AvSetMmThreadPriority, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW,
        GetCurrentProcessorNumberEx, GetCurrentThread, GetCurrentThreadId, SetThreadGroupAffinity,
        SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_TIME_CRITICAL, TIMER_ALL_ACCESS,
        WaitForSingleObject,
    };
    use windows::core::{PCWSTR, w};

    unsafe {
        let cur_thread = GetCurrentThread();
        // Register ONLY this lightweight probe thread with Windows MMCSS "Pro Audio" at
        // AVRT_PRIORITY_CRITICAL (real-time priority 26) — the exact scheduling class used
        // by real-time audio engines on Windows. This prevents csrss/dwm/System threads
        // (priority 15-24) from preempting the probe while keeping the UI at normal priority.
        let mut mmcss_task_idx = 0u32;
        let mmcss_handle = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut mmcss_task_idx).ok();
        if let Some(h) = mmcss_handle {
            let _ = AvSetMmThreadPriority(h, AVRT_PRIORITY_CRITICAL);
        } else {
            let _ = SetThreadPriority(cur_thread, THREAD_PRIORITY_TIME_CRITICAL);
        }
        probe_tid.store(GetCurrentThreadId(), Ordering::Release);

        // Prefer high-resolution waitable timer (Windows 10 1803+, sub-millisecond precision
        // without altering global OS timer resolution); fall back to standard timer if needed.
        let timer = CreateWaitableTimerExW(
            None,
            PCWSTR::null(),
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS.0,
        )
        .or_else(|_| CreateWaitableTimerExW(None, PCWSTR::null(), 0, TIMER_ALL_ACCESS.0));

        let Ok(timer) = timer else {
            probe_tid.store(0, Ordering::Release);
            if let Some(h) = mmcss_handle {
                let _ = AvRevertMmThreadCharacteristics(h);
            }
            return;
        };

        let mut qpc_freq_raw = 10_000_000i64;
        let _ = QueryPerformanceFrequency(&mut qpc_freq_raw);
        let qpc_freq = qpc_freq_raw.max(1) as f64;

        let interval_ms = config.interval_ms.clamp(1, 1000) as i64;
        let due_relative_100ns = -(interval_ms * 10_000);
        let expected_delta_ticks = (interval_ms as f64 * qpc_freq) / 1000.0;

        let monitored = if config.monitored_cpus.is_empty() {
            vec![0u32]
        } else {
            config.monitored_cpus.clone()
        };

        // Pin to the first monitored CPU if strict mode or if CPU subset is restricted
        let mut cpu_cursor = 0usize;

        while !stop_flag.load(Ordering::Relaxed) {
            let target_cpu = monitored[cpu_cursor % monitored.len()];
            if config.mode == MeasuringMode::RunOnEachCpuStrict {
                let group = (target_cpu / 64) as u16;
                let bit = target_cpu % 64;
                let affinity = GROUP_AFFINITY {
                    Mask: 1usize << bit,
                    Group: group,
                    Reserved: [0; 3],
                };
                let _ = SetThreadGroupAffinity(cur_thread, &affinity, None);
                cpu_cursor = cpu_cursor.wrapping_add(1);
            }

            let mut start_qpc = 0i64;
            if config.emit_timer_overshoot {
                let _ = QueryPerformanceCounter(&mut start_qpc);
            }

            if SetWaitableTimer(timer, &due_relative_100ns, 0, None, None, false).is_err() {
                break;
            }

            let wait_res = WaitForSingleObject(timer, 5_000);
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }
            if wait_res != WAIT_OBJECT_0 {
                continue;
            }

            if config.emit_timer_overshoot {
                let mut wake_qpc = 0i64;
                let _ = QueryPerformanceCounter(&mut wake_qpc);

                let actual_ticks = (wake_qpc - start_qpc) as f64;
                let overshoot_ticks = (actual_ticks - expected_delta_ticks).max(0.0);
                let latency_us = (overshoot_ticks * 1_000_000.0) / qpc_freq;

                let cpu_index = if config.mode == MeasuringMode::RunOnEachCpuStrict {
                    target_cpu
                } else {
                    let pn = GetCurrentProcessorNumberEx();
                    (pn.Group as u32) * 64 + (pn.Number as u32)
                };

                if tx
                    .try_send(ProbeSample {
                        cpu_index,
                        latency_us,
                    })
                    .is_err()
                {
                    if stop_flag.load(Ordering::Relaxed) {
                        break;
                    }
                }
            }
        }

        probe_tid.store(0, Ordering::Release);
        let _ = CloseHandle(timer);
        if let Some(h) = mmcss_handle {
            let _ = AvRevertMmThreadCharacteristics(h);
        }
    }
}

#[cfg(not(windows))]
fn run_user_mode_probe_loop(
    _config: ProbeConfig,
    _tx: Sender<ProbeSample>,
    _stop_flag: Arc<AtomicBool>,
    _probe_tid: Arc<AtomicU32>,
) {
}

/// Performs a lightweight CPU speed sanity check (LatencyMon `CPU SPEED` section).
/// Runs a brief ~8 ms compute burst so modern dynamic P-state CPUs wake out of C-states,
/// then queries `CallNtPowerInformation(ProcessorInformation)` to compare nominal vs.
/// active frequency and flag severe throttling (< 80% of nominal).
pub fn measure_cpu_speed_sanity_check(logical_cpus: u32) -> CpuSpeedCheck {
    #[cfg(windows)]
    {
        use std::hint::black_box;
        use std::time::{Duration, Instant};
        use windows::Win32::System::Power::{CallNtPowerInformation, ProcessorInformation};

        #[repr(C)]
        #[derive(Default, Clone, Copy)]
        struct ProcessorPowerInformation {
            number: u32,
            max_mhz: u32,
            current_mhz: u32,
            mhz_limit: u32,
            max_idle_state: u32,
            current_idle_state: u32,
        }

        // Brief 8 ms active burst to encourage P-state ramp before sampling current_mhz
        let t0 = Instant::now();
        let mut acc = 1u64;
        while t0.elapsed() < Duration::from_millis(8) {
            for _ in 0..4096 {
                acc = acc.wrapping_mul(6364136223846793005).wrapping_add(1);
            }
            black_box(acc);
        }

        let detected_cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        let count = detected_cpus.max(logical_cpus as usize).clamp(1, 512);
        let mut out = vec![ProcessorPowerInformation::default(); count];
        let status = unsafe {
            CallNtPowerInformation(
                ProcessorInformation,
                None,
                0,
                Some(out.as_mut_ptr() as *mut core::ffi::c_void),
                (out.len() * std::mem::size_of::<ProcessorPowerInformation>()) as u32,
            )
        };
        if status.0 == 0 {
            let reported_mhz = out.iter().map(|p| p.max_mhz).max().unwrap_or(0);
            let measured_mhz = out.iter().map(|p| p.current_mhz).max().unwrap_or(0);
            let throttling_suspected =
                reported_mhz > 0 && measured_mhz > 0 && (measured_mhz as f64) < (reported_mhz as f64 * 0.80);
            return CpuSpeedCheck {
                reported_mhz,
                measured_mhz: if measured_mhz > 0 {
                    Some(measured_mhz)
                } else {
                    None
                },
                throttling_suspected,
            };
        }
        CpuSpeedCheck::default()
    }
    #[cfg(not(windows))]
    {
        let _ = logical_cpus;
        CpuSpeedCheck::default()
    }
}

/// Placeholder kernel-driver backend reserved for a future `latencymon-drv` implementation.
#[derive(Default)]
pub struct StubKernelDriverBackend;

impl LatencyProbeBackend for StubKernelDriverBackend {
    fn backend_kind(&self) -> BackendKind {
        BackendKind::KernelDriverAndEtw
    }

    fn supports(&self, _cap: Ring0Capability) -> bool {
        false
    }

    fn start(&mut self, _config: ProbeConfig, _tx: Sender<ProbeSample>) -> Result<(), ProbeError> {
        Err(ProbeError::RequiresKernelDriver(
            "Kernel driver backend is not bundled in this build",
        ))
    }

    fn stop(&mut self) {}
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn user_mode_probe_produces_real_microsecond_samples() {
        let mut backend = UserModeBackend::new();
        let tid_handle = backend.probe_tid();
        let (tx, rx) = crossbeam_channel::bounded(64);
        backend
            .start(
                ProbeConfig {
                    method: MeasuringMethod::KernelTimer,
                    mode: MeasuringMode::RunOnceAnywhere,
                    interval_ms: 5,
                    monitored_cpus: vec![0],
                    emit_timer_overshoot: true,
                },
                tx,
            )
            .unwrap();

        let sample = rx
            .recv_timeout(Duration::from_millis(500))
            .expect("expected at least one high-res timer latency sample");
        assert_ne!(tid_handle.load(Ordering::Acquire), 0, "expected active probe TID");
        backend.stop();
        assert_eq!(tid_handle.load(Ordering::Acquire), 0, "expected cleared probe TID after stop");

        assert!(sample.latency_us.is_finite());
        assert!(sample.latency_us >= 0.0);
        assert!(sample.latency_us < 250_000.0);
    }

    #[test]
    fn ring0_method_returns_placeholder_error() {
        let mut backend = UserModeBackend::new();
        let (tx, _rx) = crossbeam_channel::bounded(4);
        let err = backend
            .start(
                ProbeConfig {
                    method: MeasuringMethod::InterruptToDpc,
                    mode: MeasuringMode::RunOnceAnywhere,
                    interval_ms: 10,
                    monitored_cpus: vec![0],
                    emit_timer_overshoot: false,
                },
                tx,
            )
            .unwrap_err();
        assert!(matches!(err, ProbeError::RequiresKernelDriver(_)));
    }

    #[test]
    fn cpu_speed_sanity_check_reads_reported_mhz() {
        let check = measure_cpu_speed_sanity_check(4);
        assert!(check.reported_mhz > 500, "expected nominal MHz > 500, got {}", check.reported_mhz);
    }
}
