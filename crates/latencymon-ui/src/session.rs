use arc_swap::ArcSwap;
use crossbeam_channel::RecvTimeoutError;
use latencymon_core::{
    AppConfig, BackendKind, CpuRow, CpuSpeedCheck, DriverRange, MeasuringMethod, MetricsAggregator,
    MonitorConfig, RawKernelEvent, SessionSnapshot, SessionState, SystemInfo,
};
use latencymon_etw::EtwKernelSession;
use latencymon_probe::{
    LatencyProbeBackend, ProbeConfig, ProbeCpuTarget, ProbeSample, UserModeBackend,
    measure_cpu_speed_sanity_check,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Coordinates a live ETW kernel capture + User-Mode High-Res Latency Probe + background
/// `MetricsAggregator` publishing lock-free `Arc<SessionSnapshot>` updates at 4 Hz (every 250 ms).
pub struct LiveMonitorSession {
    shared_snapshot: Arc<ArcSwap<SessionSnapshot>>,
    live_monitor_config: Arc<ArcSwap<MonitorConfig>>,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl LiveMonitorSession {
    pub fn start(
        config: AppConfig,
        is_elevated: bool,
        system_info: SystemInfo,
        mut cpu_speed: CpuSpeedCheck,
        mut cpus: Vec<CpuRow>,
    ) -> Result<Self, String> {
        let total_cpus = cpus.len();
        let mut monitored_cpus = Vec::with_capacity(total_cpus);
        for cpu in &mut cpus {
            cpu.monitored = config.cpus.is_monitored(cpu.cpu_index);
            if cpu.monitored {
                monitored_cpus.push(ProbeCpuTarget {
                    cpu_index: cpu.cpu_index,
                    group: cpu.group,
                    group_number: cpu.group_number,
                });
            }
            cpu.isr_count = 0;
            cpu.highest_isr_us = 0.0;
            cpu.total_isr_us = 0.0;
            cpu.dpc_count = 0;
            cpu.highest_dpc_us = 0.0;
            cpu.total_dpc_us = 0.0;
            cpu.interrupt_percent = 0.0;
        }

        // Run CPU speed sanity check if enabled in Options -> General
        if config.general.perform_cpu_speed_check {
            cpu_speed = measure_cpu_speed_sanity_check(system_info.logical_cpus.max(1));
        }

        // Snapshot loaded kernel modules, running processes, and existing TID->PID map
        // right before starting ETW so the very first ISR/DPC/HardFault resolves accurately.
        let (drivers, resolver) = latencymon_sysinfo::enumerate_loaded_drivers();
        let driver_ranges: Vec<DriverRange> = resolver
            .ranges()
            .iter()
            .map(|r| DriverRange {
                base: r.base,
                end: r.end,
                driver_idx: r.driver_index,
            })
            .collect();
        let processes = latencymon_sysinfo::enumerate_running_processes();
        let tid_to_pid = latencymon_sysinfo::enumerate_thread_to_pid_map();

        let mut probe = UserModeBackend::new();
        let probe_tid_for_etw = match config.general.measuring_method {
            MeasuringMethod::InterruptToUserProcess => Some(probe.probe_tid()),
            _ => None,
        };

        let (batch_tx, batch_rx) = crossbeam_channel::bounded::<Vec<RawKernelEvent>>(4096);
        let mut etw = EtwKernelSession::start(&config.etw, probe_tid_for_etw, batch_tx)
            .map_err(|e| e.to_string())?;
        let (eff_buf_kb, eff_min_buf, eff_max_buf) = etw.effective_buffer_config();

        // Start active User-Mode probe thread:
        // - InterruptToUserProcess: thread wakes periodically at AVRT_PRIORITY_CRITICAL while ETW
        //   measures exact unquantized ReadyThread -> CSwitch dispatch latency on its TID.
        // - KernelTimer: thread directly reports waitable-timer overshoot jitter.
        let (probe_tx, probe_rx) = crossbeam_channel::bounded::<ProbeSample>(2048);
        if matches!(
            config.general.measuring_method,
            MeasuringMethod::InterruptToUserProcess | MeasuringMethod::KernelTimer
        ) {
            let probe_cfg = ProbeConfig {
                method: config.general.measuring_method,
                mode: config.general.measuring_mode,
                interval_ms: config.general.measuring_interval_ms,
                monitored_cpus,
                total_cpus,
                emit_timer_overshoot: config.general.measuring_method
                    == MeasuringMethod::KernelTimer,
            };
            if let Err(err) = probe.start(probe_cfg, probe_tx) {
                etw.stop();
                return Err(format!("Failed to start active latency probe: {err}"));
            }
        }

        let stop_on_lost = config.general.stop_on_lost_buffers;
        let live_monitor_config = Arc::new(ArcSwap::from_pointee(config.monitor.clone()));
        let monitor_cfg_for_worker = live_monitor_config.clone();
        let mut aggregator = MetricsAggregator::new(
            config,
            BackendKind::UserModeEtwAndProbe,
            is_elevated,
            system_info,
            cpu_speed,
            drivers,
            driver_ranges,
            processes,
            cpus,
            tid_to_pid,
        );
        aggregator.set_effective_etw_config(eff_buf_kb, eff_min_buf, eff_max_buf);
        aggregator.set_tid_fallback(latencymon_sysinfo::resolve_pid_from_tid);
        aggregator.set_path_normalizer(latencymon_sysinfo::normalize_nt_path);

        let initial_snap = Arc::new(aggregator.publish_snapshot(SessionState::Running, 0.0));
        let shared_snapshot = Arc::new(ArcSwap::from(initial_snap));
        let shared_for_worker = shared_snapshot.clone();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_for_worker = stop_flag.clone();

        let worker = std::thread::Builder::new()
            .name("latencymon-aggregator".into())
            .spawn(move || {
                let start_instant = Instant::now();
                let mut last_publish = Instant::now();
                let mut last_loss_poll = Instant::now();
                let mut final_state = SessionState::Stopped;

                while !stop_for_worker.load(Ordering::Relaxed) {
                    // Sync live Monitor tab recording toggle & thresholds without restarting ETW
                    aggregator.update_monitor_config((**monitor_cfg_for_worker.load()).clone());

                    let wait = Duration::from_millis(50).min(
                        Duration::from_millis(250)
                            .saturating_sub(last_publish.elapsed())
                            .max(Duration::from_millis(10)),
                    );

                    match batch_rx.recv_timeout(wait) {
                        Ok(batch) => {
                            let elapsed = start_instant.elapsed().as_secs_f64();
                            aggregator.ingest_batch(&batch, elapsed);
                            while let Ok(more) = batch_rx.try_recv() {
                                aggregator.ingest_batch(&more, elapsed);
                                if last_publish.elapsed() >= Duration::from_millis(250) {
                                    break;
                                }
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }

                    // Drain all pending active latency probe samples
                    while let Ok(sample) = probe_rx.try_recv() {
                        aggregator.ingest_probe_sample(sample.cpu_index, sample.latency_us);
                    }

                    // Poll ETW session for lost events / lost real-time buffers once per second
                    if last_loss_poll.elapsed() >= Duration::from_secs(1) {
                        last_loss_poll = Instant::now();
                        let loss = etw.query_loss_counters();
                        let total_lost_events =
                            loss.events_lost.saturating_add(etw.dropped_events());
                        aggregator
                            .set_etw_loss_stats(total_lost_events, loss.real_time_buffers_lost);
                        if stop_on_lost
                            && (total_lost_events > 0 || loss.real_time_buffers_lost > 0)
                        {
                            final_state = SessionState::StoppedBuffersLost;
                            stop_for_worker.store(true, Ordering::SeqCst);
                            break;
                        }
                    }

                    // Publish immutable UI snapshot at 4 Hz
                    if last_publish.elapsed() >= Duration::from_millis(250) {
                        last_publish = Instant::now();
                        let elapsed = start_instant.elapsed().as_secs_f64();
                        let snap = aggregator.publish_snapshot(SessionState::Running, elapsed);
                        shared_for_worker.store(Arc::new(snap));
                    }
                }

                // Clean teardown of probe + ETW session + final drain
                probe.stop();
                etw.stop();
                let final_elapsed = start_instant.elapsed().as_secs_f64();
                while let Ok(sample) = probe_rx.try_recv() {
                    aggregator.ingest_probe_sample(sample.cpu_index, sample.latency_us);
                }
                while let Ok(rem) = batch_rx.try_recv() {
                    aggregator.ingest_batch(&rem, final_elapsed);
                }
                let final_snap = aggregator.publish_snapshot(final_state, final_elapsed);
                shared_for_worker.store(Arc::new(final_snap));
            })
            .map_err(|e| format!("Failed to spawn aggregator thread: {e}"))?;

        Ok(Self {
            shared_snapshot,
            live_monitor_config,
            stop_flag,
            worker: Some(worker),
        })
    }

    pub fn update_monitor_config(&self, cfg: MonitorConfig) {
        self.live_monitor_config.store(Arc::new(cfg));
    }

    pub fn latest_snapshot(&self) -> Arc<SessionSnapshot> {
        self.shared_snapshot.load_full()
    }

    pub fn stop(mut self) -> Arc<SessionSnapshot> {
        self.stop_inner();
        self.shared_snapshot.load_full()
    }

    fn stop_inner(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LiveMonitorSession {
    fn drop(&mut self) {
        self.stop_inner();
    }
}
