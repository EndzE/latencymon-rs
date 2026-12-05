pub mod decoder;

use crossbeam_channel::Sender;
use latencymon_core::{EtwConfig, RawKernelEvent};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;
use thiserror::Error;

pub const SESSION_NAME: &str = "LatencyMonRsKernelSession";

#[derive(Debug, Error)]
pub enum EtwError {
    #[error("ETW kernel tracing requires Administrator privileges (launch elevated or build without no-uac-manifest)")]
    AccessDenied,
    #[error("ETW session failed (Win32 error {code}): {message}")]
    Win32 { code: u32, message: String },
    #[error("ETW is only supported on Windows")]
    UnsupportedPlatform,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct EtwLossCounters {
    pub events_lost: u64,
    pub real_time_buffers_lost: u64,
}

/// Live Private ETW System Logger (`EVENT_TRACE_SYSTEM_LOGGER_MODE`) consuming
/// real-time kernel ISR, DPC, Hard Pagefault, ImageLoad, Process, and Thread events.
pub struct EtwKernelSession {
    #[cfg(windows)]
    session_handle: u64,
    #[cfg(windows)]
    trace_handle: u64,
    stop_flag: Arc<AtomicBool>,
    consumer_thread: Option<JoinHandle<()>>,
}

impl EtwKernelSession {
    /// Starts the real-time Private ETW System Logger session.
    ///
    /// When `probe_tid` is `Some(...)`, also enables `SystemSchedulerProviderGuid`
    /// (`CONTEXT_SWITCH | DISPATCHER`) and filters `ReadyThread` -> `CSwitch` strictly
    /// to that thread ID to produce exact kernel-to-user-process dispatch latency samples.
    pub fn start(
        config: &EtwConfig,
        probe_tid: Option<Arc<AtomicU32>>,
        batch_tx: Sender<Vec<RawKernelEvent>>,
    ) -> Result<Self, EtwError> {
        #[cfg(windows)]
        {
            Self::start_windows(config, probe_tid, batch_tx)
        }
        #[cfg(not(windows))]
        {
            let _ = (config, probe_tid, batch_tx);
            Err(EtwError::UnsupportedPlatform)
        }
    }

    /// Queries the live ETW session for lost events and lost real-time buffers.
    pub fn query_loss_counters(&self) -> EtwLossCounters {
        #[cfg(windows)]
        {
            use windows::Win32::System::Diagnostics::Etw::{
                CONTROLTRACE_HANDLE, ControlTraceW, EVENT_TRACE_CONTROL_QUERY,
                EVENT_TRACE_PROPERTIES,
            };
            use windows::core::PCWSTR;

            if self.session_handle == 0 {
                return EtwLossCounters::default();
            }
            let wide_name = session_name_wide();
            let mut prop_buf = alloc_properties_buf(&wide_name);
            let props = prop_buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;

            let err = unsafe {
                ControlTraceW(
                    CONTROLTRACE_HANDLE {
                        Value: self.session_handle,
                    },
                    PCWSTR(wide_name.as_ptr()),
                    props,
                    EVENT_TRACE_CONTROL_QUERY,
                )
            };
            if err.0 == 0 {
                let p = unsafe { &*props };
                EtwLossCounters {
                    events_lost: p.EventsLost as u64,
                    real_time_buffers_lost: p.RealTimeBuffersLost as u64,
                }
            } else {
                EtwLossCounters::default()
            }
        }
        #[cfg(not(windows))]
        {
            EtwLossCounters::default()
        }
    }

    pub fn stop(&mut self) {
        #[cfg(windows)]
        {
            use windows::Win32::System::Diagnostics::Etw::{
                CONTROLTRACE_HANDLE, CloseTrace, ControlTraceW, EVENT_TRACE_CONTROL_STOP,
                EVENT_TRACE_PROPERTIES, PROCESSTRACE_HANDLE,
            };
            use windows::core::PCWSTR;

            // 1. Stop the ETW kernel session FIRST so Windows flushes all remaining real-time
            //    buffers cleanly to ProcessTrace before the consumer exits.
            if self.session_handle != 0 {
                let wide_name = session_name_wide();
                let mut prop_buf = alloc_properties_buf(&wide_name);
                let props = prop_buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
                unsafe {
                    let _ = ControlTraceW(
                        CONTROLTRACE_HANDLE {
                            Value: self.session_handle,
                        },
                        PCWSTR(wide_name.as_ptr()),
                        props,
                        EVENT_TRACE_CONTROL_STOP,
                    );
                }
                self.session_handle = 0;
            }

            // 2. Signal the buffer callback to finish after draining flushed buffers, then close handle.
            self.stop_flag.store(true, Ordering::SeqCst);

            if self.trace_handle != 0 && self.trace_handle != u64::MAX {
                unsafe {
                    let _ = CloseTrace(PROCESSTRACE_HANDLE {
                        Value: self.trace_handle,
                    });
                }
                self.trace_handle = 0;
            }
        }

        #[cfg(not(windows))]
        {
            self.stop_flag.store(true, Ordering::SeqCst);
        }

        if let Some(handle) = self.consumer_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for EtwKernelSession {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
#[derive(Clone, Copy)]
struct ProbeDiagEvent {
    kind: &'static str,
    qpc: i64,
    cpu: u32,
    header_pid: u32,
    header_tid: u32,
    a: u32,
    b: u32,
    c: i8,
    d: i8,
    e: u8,
    f: i8,
}

#[cfg(windows)]
struct ConsumerContext {
    qpc_freq: f64,
    tx: Sender<Vec<RawKernelEvent>>,
    batch: Vec<RawKernelEvent>,
    stop_flag: Arc<AtomicBool>,
    probe_tid: Option<Arc<AtomicU32>>,
    probe_tracker: decoder::ProbeWakeupTracker,
    last_ready_diag: Option<ProbeDiagEvent>,
    recent_probe_events: std::collections::VecDeque<ProbeDiagEvent>,
    recent_heavy_dpcs: std::collections::VecDeque<(i64, u32, &'static str, u64, f64)>,
    spikes_logged: u32,
}

#[cfg(windows)]
impl ConsumerContext {
    fn flush(&mut self) {
        if !self.batch.is_empty() {
            let to_send = std::mem::replace(&mut self.batch, Vec::with_capacity(256));
            let _ = self.tx.try_send(to_send);
        }
    }
}

#[cfg(windows)]
impl EtwKernelSession {
    fn start_windows(
        config: &EtwConfig,
        probe_tid: Option<Arc<AtomicU32>>,
        batch_tx: Sender<Vec<RawKernelEvent>>,
    ) -> Result<Self, EtwError> {
        use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS};
        use windows::Win32::System::Diagnostics::Etw::{
            CONTROLTRACE_HANDLE, ControlTraceW, EVENT_CONTROL_CODE_ENABLE_PROVIDER,
            EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES,
            EVENT_TRACE_REAL_TIME_MODE, EVENT_TRACE_SYSTEM_LOGGER_MODE, EnableTraceEx2, OpenTraceW,
            PROCESSTRACE_HANDLE, PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_RAW_TIMESTAMP,
            PROCESS_TRACE_MODE_REAL_TIME, ProcessTrace, SYSTEM_INTERRUPT_KW_DPC,
            SYSTEM_INTERRUPT_KW_GENERAL, SYSTEM_MEMORY_KW_HARD_FAULTS, SYSTEM_PROCESS_KW_GENERAL,
            SYSTEM_PROCESS_KW_LOADER, SYSTEM_PROCESS_KW_THREAD, SYSTEM_SCHEDULER_KW_CONTEXT_SWITCH,
            SYSTEM_SCHEDULER_KW_DISPATCHER, StartTraceW, SystemInterruptProviderGuid,
            SystemMemoryProviderGuid, SystemProcessProviderGuid, SystemSchedulerProviderGuid,
            TRACE_LEVEL_VERBOSE, WNODE_FLAG_TRACED_GUID,
        };
        use windows::Win32::System::Performance::QueryPerformanceFrequency;
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
        };
        use windows::core::{PCWSTR, PWSTR};

        let wide_name = session_name_wide();
        let enable_scheduler_probe = probe_tid.is_some();

        // 1. Clean up any stale session left over from a previous abrupt exit.
        {
            let mut stop_buf = alloc_properties_buf(&wide_name);
            let stop_props = stop_buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
            unsafe {
                let _ = ControlTraceW(
                    CONTROLTRACE_HANDLE { Value: 0 },
                    PCWSTR(wide_name.as_ptr()),
                    stop_props,
                    EVENT_TRACE_CONTROL_STOP,
                );
            }
        }

        // 2. Start Private System Logger session (QPC clock, real-time mode).
        //    When SystemSchedulerProvider (CSwitch + ReadyThread) is active, ensure generous
        //    buffer headroom so high context-switch rates never trigger lost-buffer stops.
        let mut prop_buf = alloc_properties_buf(&wide_name);
        let props = unsafe { &mut *(prop_buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES) };
        props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        props.Wnode.ClientContext = 1; // QPC clock
        props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE | EVENT_TRACE_SYSTEM_LOGGER_MODE;
        let base_buf_kb = if enable_scheduler_probe {
            config.buffer_size_kb.max(64)
        } else {
            config.buffer_size_kb
        };
        let base_min_buf = if enable_scheduler_probe {
            config.min_buffers.max(32)
        } else {
            config.min_buffers
        };
        let base_max_buf = if enable_scheduler_probe {
            config.max_buffers.max(128)
        } else {
            config.max_buffers
        };
        props.BufferSize = base_buf_kb.clamp(4, 1024);
        props.MinimumBuffers = base_min_buf.clamp(2, 512);
        props.MaximumBuffers = base_max_buf.clamp(props.MinimumBuffers, 1024);
        props.FlushTimer = 1; // Flush real-time buffers every 1 second

        let mut session_handle = CONTROLTRACE_HANDLE { Value: 0 };
        let start_err = unsafe {
            StartTraceW(
                &mut session_handle,
                PCWSTR(wide_name.as_ptr()),
                prop_buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES,
            )
        };
        if start_err == ERROR_ACCESS_DENIED {
            return Err(EtwError::AccessDenied);
        }
        if start_err != ERROR_SUCCESS {
            return Err(EtwError::Win32 {
                code: start_err.0,
                message: format!("StartTraceW failed for {SESSION_NAME}"),
            });
        }

        // 3. Enable modern Windows 10/11 System Trace Providers via EnableTraceEx2:
        //    - SystemInterruptProvider: hardware ISRs (GENERAL) + DPCs (DPC)
        //    - SystemMemoryProvider: hard pagefaults (HARD_FAULTS)
        //    - SystemProcessProvider: process/thread lifecycle + kernel image loads
        //    - SystemSchedulerProvider (optional): ReadyThread + CSwitch for exact probe wakeup latency
        let mut providers: Vec<(&str, &windows::core::GUID, u64)> = vec![
            (
                "SystemInterruptProvider",
                &SystemInterruptProviderGuid,
                SYSTEM_INTERRUPT_KW_GENERAL | SYSTEM_INTERRUPT_KW_DPC,
            ),
            (
                "SystemMemoryProvider",
                &SystemMemoryProviderGuid,
                SYSTEM_MEMORY_KW_HARD_FAULTS,
            ),
            (
                "SystemProcessProvider",
                &SystemProcessProviderGuid,
                SYSTEM_PROCESS_KW_GENERAL | SYSTEM_PROCESS_KW_THREAD | SYSTEM_PROCESS_KW_LOADER,
            ),
        ];
        if enable_scheduler_probe {
            providers.push((
                "SystemSchedulerProvider",
                &SystemSchedulerProviderGuid,
                SYSTEM_SCHEDULER_KW_CONTEXT_SWITCH | SYSTEM_SCHEDULER_KW_DISPATCHER,
            ));
        }

        for (name, guid, keywords) in providers {
            let err = unsafe {
                EnableTraceEx2(
                    session_handle,
                    guid,
                    EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                    TRACE_LEVEL_VERBOSE as u8,
                    keywords,
                    0,
                    0,
                    None,
                )
            };
            if err != ERROR_SUCCESS {
                let mut stop_buf = alloc_properties_buf(&wide_name);
                unsafe {
                    let _ = ControlTraceW(
                        session_handle,
                        PCWSTR(wide_name.as_ptr()),
                        stop_buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES,
                        EVENT_TRACE_CONTROL_STOP,
                    );
                }
                if err == ERROR_ACCESS_DENIED {
                    return Err(EtwError::AccessDenied);
                }
                return Err(EtwError::Win32 {
                    code: err.0,
                    message: format!("EnableTraceEx2({name}) failed"),
                });
            }
        }

        // 4. Query QPC frequency for tick -> microsecond conversion.
        let mut qpc_freq_raw = 10_000_000i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut qpc_freq_raw);
        }
        let qpc_freq = (qpc_freq_raw.max(1)) as f64;

        // 5. Open real-time consumer handle.
        let stop_flag = Arc::new(AtomicBool::new(false));
        let ctx_box = Box::new(ConsumerContext {
            qpc_freq,
            tx: batch_tx,
            batch: Vec::with_capacity(256),
            stop_flag: stop_flag.clone(),
            probe_tid,
            probe_tracker: decoder::ProbeWakeupTracker::default(),
            last_ready_diag: None,
            recent_probe_events: std::collections::VecDeque::with_capacity(16),
            recent_heavy_dpcs: std::collections::VecDeque::with_capacity(16),
            spikes_logged: 0,
        });
        let ctx_ptr = Box::into_raw(ctx_box);

        let mut logger_name_mut = wide_name.clone();
        let mut logfile = EVENT_TRACE_LOGFILEW::default();
        logfile.LoggerName = PWSTR(logger_name_mut.as_mut_ptr());
        logfile.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME
            | PROCESS_TRACE_MODE_EVENT_RECORD
            | PROCESS_TRACE_MODE_RAW_TIMESTAMP;
        logfile.Anonymous2.EventRecordCallback = Some(etw_event_record_callback);
        logfile.BufferCallback = Some(etw_buffer_callback);
        logfile.Context = ctx_ptr as *mut core::ffi::c_void;

        let trace_handle = unsafe { OpenTraceW(&mut logfile) };
        if trace_handle.Value == u64::MAX || trace_handle.Value == 0 {
            unsafe {
                let _ = Box::from_raw(ctx_ptr);
                let mut stop_buf = alloc_properties_buf(&wide_name);
                let _ = ControlTraceW(
                    session_handle,
                    PCWSTR(wide_name.as_ptr()),
                    stop_buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES,
                    EVENT_TRACE_CONTROL_STOP,
                );
            }
            return Err(EtwError::Win32 {
                code: 0,
                message: "OpenTraceW returned INVALID_PROCESSTRACE_HANDLE".into(),
            });
        }

        let trace_handle_val = trace_handle.Value;
        let ctx_addr = ctx_ptr as usize;

        // 6. Spawn dedicated high-priority consumer thread running ProcessTrace.
        let consumer_thread = std::thread::Builder::new()
            .name("latencymon-etw-consumer".into())
            .spawn(move || {
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                    let handles = [PROCESSTRACE_HANDLE {
                        Value: trace_handle_val,
                    }];
                    let _ = ProcessTrace(&handles, None, None);

                    // Flush remaining events and reclaim ConsumerContext safely after ProcessTrace exits.
                    let mut ctx = Box::from_raw(ctx_addr as *mut ConsumerContext);
                    ctx.flush();
                }
            })
            .map_err(|e| EtwError::Win32 {
                code: 0,
                message: format!("failed to spawn ETW consumer thread: {e}"),
            })?;

        Ok(Self {
            session_handle: session_handle.Value,
            trace_handle: trace_handle_val,
            stop_flag,
            consumer_thread: Some(consumer_thread),
        })
    }
}

#[cfg(windows)]
unsafe extern "system" fn etw_buffer_callback(
    logfile: *mut windows::Win32::System::Diagnostics::Etw::EVENT_TRACE_LOGFILEW,
) -> u32 {
    if logfile.is_null() {
        return 0;
    }
    let ctx_ptr = unsafe { (*logfile).Context } as *mut ConsumerContext;
    if ctx_ptr.is_null() {
        return 1;
    }
    let ctx = unsafe { &mut *ctx_ptr };
    ctx.flush();
    if ctx.stop_flag.load(Ordering::Relaxed) {
        0 // Returning 0 asks ProcessTrace to stop cleanly
    } else {
        1
    }
}

#[cfg(windows)]
unsafe extern "system" fn etw_event_record_callback(
    record: *mut windows::Win32::System::Diagnostics::Etw::EVENT_RECORD,
) {
    use windows::Win32::System::Diagnostics::Etw::EVENT_HEADER_FLAG_64_BIT_HEADER;

    if record.is_null() {
        return;
    }
    let rec = unsafe { &*record };
    if rec.UserContext.is_null() {
        return;
    }
    let ctx = unsafe { &mut *(rec.UserContext as *mut ConsumerContext) };

    let guid = rec.EventHeader.ProviderId;
    let d1 = guid.data1.to_le_bytes();
    let d2 = guid.data2.to_le_bytes();
    let d3 = guid.data3.to_le_bytes();
    let d4 = guid.data4;
    let guid_bytes = [
        d1[0], d1[1], d1[2], d1[3], d2[0], d2[1], d3[0], d3[1], d4[0], d4[1], d4[2], d4[3], d4[4],
        d4[5], d4[6], d4[7],
    ];

    let opcode = rec.EventHeader.EventDescriptor.Opcode;
    let is_64bit = (rec.EventHeader.Flags & EVENT_HEADER_FLAG_64_BIT_HEADER as u16) != 0;
    let cpu_index = unsafe { rec.BufferContext.Anonymous.ProcessorIndex } as u32;
    let header_pid = rec.EventHeader.ProcessId;
    let end_qpc = rec.EventHeader.TimeStamp;

    let user_data: &[u8] = if !rec.UserData.is_null() && rec.UserDataLength > 0 {
        unsafe { std::slice::from_raw_parts(rec.UserData as *const u8, rec.UserDataLength as usize) }
    } else {
        &[]
    };

    // Ultra-fast path for high-frequency scheduler events (ReadyThread / CSwitch):
    // immediately discard any event not belonging to our active probe thread.
    if guid_bytes == decoder::THREAD_GUID
        && (opcode == decoder::OPCODE_READY_THREAD || opcode == decoder::OPCODE_CSWITCH)
    {
        if let Some(ref tid_atom) = ctx.probe_tid {
            let target_tid = tid_atom.load(Ordering::Relaxed);
            if target_tid != 0 && user_data.len() >= 4 {
                let first_tid = u32::from_le_bytes([
                    user_data[0],
                    user_data[1],
                    user_data[2],
                    user_data[3],
                ]);
                let old_tid = if opcode == decoder::OPCODE_CSWITCH && user_data.len() >= 8 {
                    u32::from_le_bytes([user_data[4], user_data[5], user_data[6], user_data[7]])
                } else {
                    0
                };

                // Track CSwitch OUT for our probe thread for spike diagnostics
                if opcode == decoder::OPCODE_CSWITCH && old_tid == target_tid && first_tid != target_tid {
                    let diag = ProbeDiagEvent {
                        kind: "CSwitch_OUT",
                        qpc: end_qpc,
                        cpu: cpu_index,
                        header_pid,
                        header_tid: rec.EventHeader.ThreadId,
                        a: first_tid, // NewThreadId that preempted/replaced us
                        b: if user_data.len() >= 20 {
                            u32::from_le_bytes([
                                user_data[16],
                                user_data[17],
                                user_data[18],
                                user_data[19],
                            ])
                        } else {
                            0
                        },
                        c: user_data.get(8).copied().unwrap_or(0) as i8,  // NewThreadPriority
                        d: user_data.get(9).copied().unwrap_or(0) as i8,  // OldThreadPriority (us)
                        e: user_data.get(14).copied().unwrap_or(0),       // OldThreadState
                        f: user_data.get(12).copied().unwrap_or(0) as i8, // OldThreadWaitReason
                    };
                    if ctx.recent_probe_events.len() >= 12 {
                        ctx.recent_probe_events.pop_front();
                    }
                    ctx.recent_probe_events.push_back(diag);
                }

                if first_tid == target_tid {
                    if opcode == decoder::OPCODE_READY_THREAD {
                        let diag = ProbeDiagEvent {
                            kind: "ReadyThread",
                            qpc: end_qpc,
                            cpu: cpu_index,
                            header_pid,
                            header_tid: rec.EventHeader.ThreadId,
                            a: first_tid,
                            b: user_data.len() as u32,
                            c: user_data.get(4).copied().unwrap_or(0) as i8, // AdjustReason
                            d: user_data.get(5).copied().unwrap_or(0) as i8, // AdjustIncrement
                            e: user_data.get(6).copied().unwrap_or(0),       // Flag
                            f: user_data.get(7).copied().unwrap_or(0) as i8, // Reserved
                        };
                        ctx.last_ready_diag = Some(diag);
                        if ctx.recent_probe_events.len() >= 12 {
                            ctx.recent_probe_events.pop_front();
                        }
                        ctx.recent_probe_events.push_back(diag);
                    } else if opcode == decoder::OPCODE_CSWITCH {
                        let diag = ProbeDiagEvent {
                            kind: "CSwitch_IN",
                            qpc: end_qpc,
                            cpu: cpu_index,
                            header_pid,
                            header_tid: rec.EventHeader.ThreadId,
                            a: old_tid,
                            b: if user_data.len() >= 20 {
                                u32::from_le_bytes([
                                    user_data[16],
                                    user_data[17],
                                    user_data[18],
                                    user_data[19],
                                ])
                            } else {
                                0
                            }, // NewThreadWaitTime
                            c: user_data.get(8).copied().unwrap_or(0) as i8,  // NewThreadPriority (us)
                            d: user_data.get(9).copied().unwrap_or(0) as i8,  // OldThreadPriority
                            e: user_data.get(10).copied().unwrap_or(0),       // PreviousCState
                            f: user_data.get(14).copied().unwrap_or(0) as i8, // OldThreadState
                        };
                        if ctx.recent_probe_events.len() >= 12 {
                            ctx.recent_probe_events.pop_front();
                        }
                        ctx.recent_probe_events.push_back(diag);

                        if let Some(ev) = ctx.probe_tracker.process_thread_sched_event(
                            opcode,
                            target_tid,
                            cpu_index,
                            end_qpc,
                            ctx.qpc_freq,
                            user_data,
                        ) {
                            if let RawKernelEvent::ProcessWakeupLatency { latency_us, .. } = ev {
                                if latency_us > 500.0 && ctx.spikes_logged < 30 {
                                    ctx.spikes_logged += 1;
                                    log_probe_spike(ctx, target_tid, latency_us, diag);
                                }
                            }
                            ctx.batch.push(ev);
                            if ctx.batch.len() >= 256 {
                                ctx.flush();
                            }
                        }
                        return;
                    }

                    if let Some(ev) = ctx.probe_tracker.process_thread_sched_event(
                        opcode,
                        target_tid,
                        cpu_index,
                        end_qpc,
                        ctx.qpc_freq,
                        user_data,
                    ) {
                        ctx.batch.push(ev);
                        if ctx.batch.len() >= 256 {
                            ctx.flush();
                        }
                    }
                }
            }
        }
        return;
    }

    if let Some(ev) = decoder::decode_kernel_event(
        guid_bytes,
        opcode,
        is_64bit,
        cpu_index,
        header_pid,
        end_qpc,
        ctx.qpc_freq,
        user_data,
    ) {
        match &ev {
            RawKernelEvent::Dpc {
                cpu_index,
                routine_addr,
                duration_us,
            } if *duration_us >= 50.0 => {
                if ctx.recent_heavy_dpcs.len() >= 12 {
                    ctx.recent_heavy_dpcs.pop_front();
                }
                ctx.recent_heavy_dpcs.push_back((
                    end_qpc,
                    *cpu_index,
                    "DPC",
                    *routine_addr,
                    *duration_us,
                ));
            }
            RawKernelEvent::Isr {
                cpu_index,
                routine_addr,
                duration_us,
                ..
            } if *duration_us >= 50.0 => {
                if ctx.recent_heavy_dpcs.len() >= 12 {
                    ctx.recent_heavy_dpcs.pop_front();
                }
                ctx.recent_heavy_dpcs.push_back((
                    end_qpc,
                    *cpu_index,
                    "ISR",
                    *routine_addr,
                    *duration_us,
                ));
            }
            _ => {}
        }
        ctx.batch.push(ev);
        if ctx.batch.len() >= 256 {
            ctx.flush();
        }
    }
}

/// Best-effort cleanup for any orphaned `LatencyMonRsKernelSession` (safe to call on panic/exit).
pub fn stop_stale_session() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Diagnostics::Etw::{
            CONTROLTRACE_HANDLE, ControlTraceW, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_PROPERTIES,
        };
        use windows::core::PCWSTR;

        let wide_name = session_name_wide();
        let mut stop_buf = alloc_properties_buf(&wide_name);
        let stop_props = stop_buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
        unsafe {
            let _ = ControlTraceW(
                CONTROLTRACE_HANDLE { Value: 0 },
                PCWSTR(wide_name.as_ptr()),
                stop_props,
                EVENT_TRACE_CONTROL_STOP,
            );
        }
    }
}

#[cfg(windows)]
fn session_name_wide() -> Vec<u16> {
    SESSION_NAME.encode_utf16().chain([0]).collect()
}

#[cfg(windows)]
fn alloc_properties_buf(wide_name: &[u16]) -> Vec<u8> {
    use windows::Win32::System::Diagnostics::Etw::EVENT_TRACE_PROPERTIES;

    let header_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
    let name_bytes = wide_name.len() * 2;
    let total_size = header_size + name_bytes + 512;
    let mut buf = vec![0u8; total_size];

    let props = unsafe { &mut *(buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES) };
    props.Wnode.BufferSize = total_size as u32;
    props.LoggerNameOffset = header_size as u32;

    // Copy logger name right after EVENT_TRACE_PROPERTIES
    unsafe {
        let dst = buf.as_mut_ptr().add(header_size) as *mut u16;
        std::ptr::copy_nonoverlapping(wide_name.as_ptr(), dst, wide_name.len());
    }
    buf
}

#[cfg(windows)]
fn log_probe_spike(
    ctx: &ConsumerContext,
    probe_tid: u32,
    latency_us: f64,
    cswitch_in: ProbeDiagEvent,
) {
    use std::io::Write;

    // Only emit diagnostic spike logs when RUST_LOG is explicitly configured so normal
    // portable runs keep ./data/ clean.
    if std::env::var_os("RUST_LOG").is_none() {
        return;
    }

    let Ok(paths) = latencymon_core::PortablePaths::discover() else {
        return;
    };
    if paths.ensure_logs_dir().is_err() {
        return;
    }
    let log_path = paths.logs_dir().join("probe_spikes.log");
    let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    else {
        return;
    };

    let _ = writeln!(
        f,
        "\n=== SPIKE #{} | probe_tid={} | latency={:.2} us | qpc_freq={:.0} ===",
        ctx.spikes_logged, probe_tid, latency_us, ctx.qpc_freq
    );
    if let Some(r) = ctx.last_ready_diag {
        let _ = writeln!(
            f,
            "  ReadyThread: qpc={} cpu={} header_pid={} header_tid={} len={} adj_reason={} adj_inc={} flag=0x{:02X} res={}",
            r.qpc, r.cpu, r.header_pid, r.header_tid, r.b, r.c, r.d, r.e, r.f
        );
    }
    let _ = writeln!(
        f,
        "  CSwitch_IN : qpc={} cpu={} header_pid={} header_tid={} old_tid={} new_prio={} old_prio={} prev_cstate={} old_state={} new_wait_time={}",
        cswitch_in.qpc,
        cswitch_in.cpu,
        cswitch_in.header_pid,
        cswitch_in.header_tid,
        cswitch_in.a,
        cswitch_in.c,
        cswitch_in.d,
        cswitch_in.e,
        cswitch_in.f,
        cswitch_in.b
    );
    let _ = writeln!(f, "  Recent probe_tid timeline (oldest -> newest):");
    let base_qpc = cswitch_in.qpc;
    for ev in &ctx.recent_probe_events {
        let rel_us = ((ev.qpc - base_qpc) as f64 * 1_000_000.0) / ctx.qpc_freq;
        let _ = writeln!(
            f,
            "    {:+.1} us | {:11} | cpu={:2} | h_pid={:5} h_tid={:5} | a={} b={} c={} d={} e={} f={}",
            rel_us, ev.kind, ev.cpu, ev.header_pid, ev.header_tid, ev.a, ev.b, ev.c, ev.d, ev.e, ev.f
        );
    }
    let _ = writeln!(f, "  Recent heavy DPC/ISR (>=50us):");
    for (qpc, cpu, kind, addr, dur) in &ctx.recent_heavy_dpcs {
        let rel_us = ((*qpc - base_qpc) as f64 * 1_000_000.0) / ctx.qpc_freq;
        let _ = writeln!(
            f,
            "    {:+.1} us | {} | cpu={:2} | dur={:.1} us | routine=0x{:016X}",
            rel_us, kind, cpu, dur, addr
        );
    }
}
