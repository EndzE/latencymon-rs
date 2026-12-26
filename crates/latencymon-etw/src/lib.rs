pub mod decoder;

use crossbeam_channel::Sender;
use latencymon_core::{EtwConfig, RawKernelEvent};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread::JoinHandle;
use thiserror::Error;

pub const SESSION_NAME: &str = "LatencyMonRsKernelSession";

#[derive(Debug, Error)]
pub enum EtwError {
    #[error("ETW kernel tracing requires Administrator privileges (launch elevated or build with default uac-manifest feature)")]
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
/// real-time kernel ISR, DPC, Hard Pagefault, ImageLoad/Unload, Process, and Thread events.
pub struct EtwKernelSession {
    #[cfg(windows)]
    session_handle: u64,
    #[cfg(windows)]
    trace_handle: u64,
    stop_flag: Arc<AtomicBool>,
    dropped_events: Arc<AtomicU64>,
    effective_buffer_config: (u32, u32, u32),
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

    /// Returns the actual `(buffer_size_kb, min_buffers, max_buffers)` applied to `StartTraceW`.
    pub fn effective_buffer_config(&self) -> (u32, u32, u32) {
        self.effective_buffer_config
    }

    /// Returns the number of decoded events dropped because the bounded aggregator channel was full.
    pub fn dropped_events(&self) -> u64 {
        self.dropped_events.load(Ordering::Relaxed)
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
            let props = prop_buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>();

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
            use windows::Win32::Foundation::ERROR_SUCCESS;
            use windows::Win32::System::Diagnostics::Etw::{
                CONTROLTRACE_HANDLE, CloseTrace, ControlTraceW, EVENT_TRACE_CONTROL_STOP,
                EVENT_TRACE_PROPERTIES, PROCESSTRACE_HANDLE,
            };
            use windows::core::PCWSTR;

            // 1. Stop the ETW kernel session FIRST so Windows flushes all remaining real-time
            //    buffers cleanly to ProcessTrace and signals EOF to the consumer thread.
            let mut stopped_cleanly = false;
            if self.session_handle != 0 {
                let wide_name = session_name_wide();
                let mut prop_buf = alloc_properties_buf(&wide_name);
                let props = prop_buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>();
                let err = unsafe {
                    ControlTraceW(
                        CONTROLTRACE_HANDLE {
                            Value: self.session_handle,
                        },
                        PCWSTR(wide_name.as_ptr()),
                        props,
                        EVENT_TRACE_CONTROL_STOP,
                    )
                };
                stopped_cleanly = err == ERROR_SUCCESS;
                self.session_handle = 0;
            }

            // 2. If stopping the session failed (e.g. session already stopped externally),
            //    signal the buffer callback and close the trace handle to unblock ProcessTrace.
            if !stopped_cleanly {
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

            // 3. Join the consumer thread so it finishes draining flushed buffers before CloseTrace.
            if let Some(handle) = self.consumer_thread.take() {
                let _ = handle.join();
            }

            // 4. Close the trace handle once ProcessTrace has returned.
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
            if let Some(handle) = self.consumer_thread.take() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for EtwKernelSession {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
struct ConsumerContext {
    qpc_freq: f64,
    tx: Sender<Vec<RawKernelEvent>>,
    batch: Vec<RawKernelEvent>,
    stop_flag: Arc<AtomicBool>,
    dropped_events: Arc<AtomicU64>,
    probe_tid: Option<Arc<AtomicU32>>,
    probe_tracker: decoder::ProbeWakeupTracker,
}

#[cfg(windows)]
impl ConsumerContext {
    fn flush(&mut self) {
        if !self.batch.is_empty() {
            let to_send = std::mem::replace(&mut self.batch, Vec::with_capacity(256));
            let count = to_send.len() as u64;
            if self.tx.try_send(to_send).is_err() {
                self.dropped_events.fetch_add(count, Ordering::Relaxed);
            }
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
            CONTROLTRACE_HANDLE, CloseTrace, ControlTraceW, EVENT_CONTROL_CODE_ENABLE_PROVIDER,
            EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_LOGFILEW_0,
            EVENT_TRACE_LOGFILEW_1, EVENT_TRACE_PROPERTIES, EVENT_TRACE_REAL_TIME_MODE,
            EVENT_TRACE_SYSTEM_LOGGER_MODE, EnableTraceEx2, OpenTraceW, PROCESSTRACE_HANDLE,
            PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_RAW_TIMESTAMP,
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
            let stop_props = stop_buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>();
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
        let props = unsafe { &mut *prop_buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>() };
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
        let eff_buf_kb = base_buf_kb.clamp(4, 1024);
        let eff_min_buf = base_min_buf.clamp(2, 512);
        let eff_max_buf = base_max_buf.clamp(eff_min_buf, 1024);
        props.BufferSize = eff_buf_kb;
        props.MinimumBuffers = eff_min_buf;
        props.MaximumBuffers = eff_max_buf;
        props.FlushTimer = 1; // Flush real-time buffers every 1 second

        let mut session_handle = CONTROLTRACE_HANDLE { Value: 0 };
        let start_err = unsafe {
            StartTraceW(
                &mut session_handle,
                PCWSTR(wide_name.as_ptr()),
                prop_buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>(),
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
        //    - SystemProcessProvider: process/thread lifecycle + kernel image loads/unloads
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
                        stop_buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>(),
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
        let dropped_events = Arc::new(AtomicU64::new(0));
        let ctx_box = Box::new(ConsumerContext {
            qpc_freq,
            tx: batch_tx,
            batch: Vec::with_capacity(256),
            stop_flag: stop_flag.clone(),
            dropped_events: dropped_events.clone(),
            probe_tid,
            probe_tracker: decoder::ProbeWakeupTracker::default(),
        });
        let ctx_ptr = Box::into_raw(ctx_box);

        let mut logger_name_mut = wide_name.clone();
        let mut logfile = EVENT_TRACE_LOGFILEW {
            LoggerName: PWSTR(logger_name_mut.as_mut_ptr()),
            Anonymous1: EVENT_TRACE_LOGFILEW_0 {
                ProcessTraceMode: PROCESS_TRACE_MODE_REAL_TIME
                    | PROCESS_TRACE_MODE_EVENT_RECORD
                    | PROCESS_TRACE_MODE_RAW_TIMESTAMP,
            },
            Anonymous2: EVENT_TRACE_LOGFILEW_1 {
                EventRecordCallback: Some(etw_event_record_callback),
            },
            BufferCallback: Some(etw_buffer_callback),
            Context: ctx_ptr.cast::<core::ffi::c_void>(),
            ..Default::default()
        };

        let trace_handle = unsafe { OpenTraceW(&mut logfile) };
        if trace_handle.Value == u64::MAX || trace_handle.Value == 0 {
            unsafe {
                let _ = Box::from_raw(ctx_ptr);
                let mut stop_buf = alloc_properties_buf(&wide_name);
                let _ = ControlTraceW(
                    session_handle,
                    PCWSTR(wide_name.as_ptr()),
                    stop_buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>(),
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
        let consumer_thread = match std::thread::Builder::new()
            .name("latencymon-etw-consumer".into())
            .spawn(move || unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                let handles = [PROCESSTRACE_HANDLE {
                    Value: trace_handle_val,
                }];
                let _ = ProcessTrace(&handles, None, None);

                // Flush remaining events and reclaim ConsumerContext safely after ProcessTrace exits.
                let mut ctx = Box::from_raw(ctx_addr as *mut ConsumerContext);
                ctx.flush();
            }) {
            Ok(handle) => handle,
            Err(e) => {
                // Clean up all allocated Win32/heap resources if spawning the consumer thread fails.
                unsafe {
                    let _ = CloseTrace(trace_handle);
                    let _ = Box::from_raw(ctx_ptr);
                    let mut stop_buf = alloc_properties_buf(&wide_name);
                    let _ = ControlTraceW(
                        session_handle,
                        PCWSTR(wide_name.as_ptr()),
                        stop_buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>(),
                        EVENT_TRACE_CONTROL_STOP,
                    );
                }
                return Err(EtwError::Win32 {
                    code: 0,
                    message: format!("failed to spawn ETW consumer thread: {e}"),
                });
            }
        };

        Ok(Self {
            session_handle: session_handle.Value,
            trace_handle: trace_handle_val,
            stop_flag,
            dropped_events,
            effective_buffer_config: (eff_buf_kb, eff_min_buf, eff_max_buf),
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
    let ctx_ptr = unsafe { (*logfile).Context }.cast::<ConsumerContext>();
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
    use windows::Win32::System::Diagnostics::Etw::{
        EVENT_HEADER_FLAG_64_BIT_HEADER, EVENT_HEADER_FLAG_PROCESSOR_INDEX,
    };

    if record.is_null() {
        return;
    }
    let rec = unsafe { &*record };
    if rec.UserContext.is_null() {
        return;
    }
    let ctx = unsafe { &mut *rec.UserContext.cast::<ConsumerContext>() };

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
    let cpu_index = if (rec.EventHeader.Flags & EVENT_HEADER_FLAG_PROCESSOR_INDEX as u16) != 0 {
        unsafe { rec.BufferContext.Anonymous.ProcessorIndex as u32 }
    } else {
        unsafe { rec.BufferContext.Anonymous.Anonymous.ProcessorNumber as u32 }
    };
    let header_pid = rec.EventHeader.ProcessId;
    let end_qpc = rec.EventHeader.TimeStamp;

    let user_data: &[u8] = if !rec.UserData.is_null() && rec.UserDataLength > 0 {
        unsafe { std::slice::from_raw_parts(rec.UserData.cast::<u8>(), rec.UserDataLength as usize) }
    } else {
        &[]
    };

    // Ultra-fast path for high-frequency scheduler events (ReadyThread / CSwitch):
    // immediately discard any event not involving our active probe thread.
    if guid_bytes == decoder::THREAD_GUID
        && (opcode == decoder::OPCODE_READY_THREAD || opcode == decoder::OPCODE_CSWITCH)
    {
        if let Some(ref tid_atom) = ctx.probe_tid {
            let target_tid = tid_atom.load(Ordering::Relaxed);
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
        let stop_props = stop_buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>();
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

/// Allocates an 8-byte-aligned `EVENT_TRACE_PROPERTIES` buffer with space for the logger name.
#[cfg(windows)]
fn alloc_properties_buf(wide_name: &[u16]) -> Vec<u64> {
    use windows::Win32::System::Diagnostics::Etw::EVENT_TRACE_PROPERTIES;

    let header_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
    let name_bytes = wide_name.len() * 2;
    let total_size = header_size + name_bytes + 512;
    let mut buf = vec![0u64; total_size.div_ceil(8)];
    let actual_bytes = buf.len() * 8;

    let props = unsafe { &mut *buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>() };
    props.Wnode.BufferSize = actual_bytes as u32;
    props.LoggerNameOffset = header_size as u32;

    // Copy logger name right after EVENT_TRACE_PROPERTIES
    unsafe {
        let dst = buf.as_mut_ptr().cast::<u8>().add(header_size).cast::<u16>();
        std::ptr::copy_nonoverlapping(wide_name.as_ptr(), dst, wide_name.len());
    }
    buf
}
