use latencymon_core::RawKernelEvent;

/// Standard Windows ETW Kernel Provider GUIDs (big-endian u128 representation matches standard GUID layout).
pub const PERF_INFO_GUID: [u8; 16] = guid_bytes(0xce1d_bfb4, 0x137e, 0x4da6, [0x87, 0xb0, 0x3f, 0x59, 0xaa, 0x10, 0x2c, 0xbc]);
pub const PAGE_FAULT_GUID: [u8; 16] = guid_bytes(0x3d6f_a8d3, 0xfe05, 0x11d0, [0x9d, 0xda, 0x00, 0xc0, 0x4f, 0xd7, 0xba, 0x7c]);
pub const THREAD_GUID: [u8; 16] = guid_bytes(0x3d6f_a8d1, 0xfe05, 0x11d0, [0x9d, 0xda, 0x00, 0xc0, 0x4f, 0xd7, 0xba, 0x7c]);
pub const PROCESS_GUID: [u8; 16] = guid_bytes(0x3d6f_a8d0, 0xfe05, 0x11d0, [0x9d, 0xda, 0x00, 0xc0, 0x4f, 0xd7, 0xba, 0x7c]);
pub const IMAGE_LOAD_GUID: [u8; 16] = guid_bytes(0x2cb1_5d1d, 0x5fc1, 0x11d2, [0xab, 0xe1, 0x00, 0xa0, 0xc9, 0x11, 0xf5, 0x18]);

const fn guid_bytes(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let b1 = d1.to_le_bytes();
    let b2 = d2.to_le_bytes();
    let b3 = d3.to_le_bytes();
    [
        b1[0], b1[1], b1[2], b1[3],
        b2[0], b2[1],
        b3[0], b3[1],
        d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7],
    ]
}

// PerfInfo opcodes
pub const OPCODE_ISR_MSI: u8 = 51;
pub const OPCODE_THREADED_DPC: u8 = 66;
pub const OPCODE_ISR: u8 = 67;
pub const OPCODE_DPC: u8 = 68;
pub const OPCODE_TIMER_DPC: u8 = 69;

// PageFault opcodes
pub const OPCODE_HARD_FAULT: u8 = 32;

// Process / Thread / Image opcodes
pub const OPCODE_START: u8 = 1;
pub const OPCODE_END: u8 = 2;
pub const OPCODE_DC_START: u8 = 3;
pub const OPCODE_IMAGE_UNLOAD: u8 = 2;
pub const OPCODE_IMAGE_LOAD: u8 = 10;
pub const OPCODE_CSWITCH: u8 = 36;
pub const OPCODE_READY_THREAD: u8 = 50;

/// Windows `KTHREAD_STATE::Waiting` value in `CSwitch.OldThreadState` (byte offset 14).
const KTHREAD_STATE_WAITING: u8 = 5;

/// Ultra-low-overhead state tracker that pairs `ReadyThread` (50) -> `CSwitch` (36)
/// events strictly for our active `TIME_CRITICAL` probe thread (`target_tid`), yielding
/// exact kernel-to-user-process scheduling latency in microseconds (immune to Windows
/// waitable-timer tick quantization).
///
/// Tracks `CSwitch_OUT`'s `OldThreadState` so thread migrations caused by
/// `SetThreadGroupAffinity` (`OldThreadState != Waiting`) are never mistaken for
/// timer wait wakeups.
#[derive(Debug)]
pub struct ProbeWakeupTracker {
    last_ready_qpc: Option<i64>,
    was_waiting: bool,
}

impl Default for ProbeWakeupTracker {
    fn default() -> Self {
        Self {
            last_ready_qpc: None,
            was_waiting: true,
        }
    }
}

impl ProbeWakeupTracker {
    #[inline]
    pub fn process_thread_sched_event(
        &mut self,
        opcode: u8,
        target_tid: u32,
        cpu_index: u32,
        event_qpc: i64,
        qpc_freq: f64,
        data: &[u8],
    ) -> Option<RawKernelEvent> {
        if target_tid == 0 || data.len() < 4 {
            return None;
        }
        // Both ReadyThread (TThreadId) and CSwitch_V2/V3/V4 (NewThreadId) store the target
        // thread ID at byte offset 0..4, allowing 99.99% of unrelated events to be rejected
        // in a single u32 compare with zero allocations.
        let first_tid = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);

        if opcode == OPCODE_CSWITCH && first_tid != target_tid {
            // Track CSwitch_OUT for our probe thread: only wakeups following an actual
            // Waiting state (WaitForSingleObject) represent real timer-to-thread dispatch.
            if data.len() >= 8 {
                let old_tid = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
                if old_tid == target_tid {
                    self.was_waiting = if data.len() >= 15 {
                        data[14] == KTHREAD_STATE_WAITING
                    } else {
                        true
                    };
                    if !self.was_waiting {
                        self.last_ready_qpc = None;
                    }
                }
            }
            return None;
        }

        if first_tid != target_tid {
            return None;
        }

        match opcode {
            OPCODE_READY_THREAD => {
                if self.was_waiting {
                    self.last_ready_qpc = Some(event_qpc);
                }
                None
            }
            OPCODE_CSWITCH => {
                let ready_qpc = self.last_ready_qpc.take()?;
                if event_qpc < ready_qpc {
                    return None;
                }
                let latency_us = ticks_to_us(event_qpc, ready_qpc, qpc_freq);
                if latency_us.is_finite() && latency_us <= 1_000_000.0 {
                    Some(RawKernelEvent::ProcessWakeupLatency {
                        cpu_index,
                        latency_us,
                    })
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

/// Pure, bounds-checked decoder translating raw Windows ETW kernel payloads into `RawKernelEvent`.
#[allow(clippy::too_many_arguments)]
pub fn decode_kernel_event(
    provider_guid: [u8; 16],
    opcode: u8,
    is_64bit: bool,
    cpu_index: u32,
    header_pid: u32,
    end_qpc: i64,
    qpc_freq: f64,
    data: &[u8],
) -> Option<RawKernelEvent> {
    let ptr_size: usize = if is_64bit { 8 } else { 4 };

    if provider_guid == PERF_INFO_GUID {
        match opcode {
            OPCODE_DPC | OPCODE_THREADED_DPC | OPCODE_TIMER_DPC => {
                // Layout: InitialTime (i64, 8 bytes), Routine (ptr_size)
                if data.len() < 8 + ptr_size {
                    return None;
                }
                let initial_qpc = read_i64(data, 0)?;
                let routine_addr = read_ptr(data, 8, ptr_size)?;
                let duration_us = ticks_to_us(end_qpc, initial_qpc, qpc_freq);
                Some(RawKernelEvent::Dpc {
                    cpu_index,
                    routine_addr,
                    duration_us,
                })
            }
            OPCODE_ISR | OPCODE_ISR_MSI => {
                // Layout: InitialTime (i64, 8), Routine (ptr_size), ReturnValue (u8), Vector (u16)
                if data.len() < 8 + ptr_size {
                    return None;
                }
                let initial_qpc = read_i64(data, 0)?;
                let routine_addr = read_ptr(data, 8, ptr_size)?;
                let vector = read_u16(data, 8 + ptr_size + 1).unwrap_or(0);
                let duration_us = ticks_to_us(end_qpc, initial_qpc, qpc_freq);
                Some(RawKernelEvent::Isr {
                    cpu_index,
                    routine_addr,
                    duration_us,
                    vector,
                })
            }
            _ => None,
        }
    } else if provider_guid == PAGE_FAULT_GUID {
        if opcode == OPCODE_HARD_FAULT {
            // Layout: InitialTime (i64, 8), ReadOffset (u64, 8), VirtualAddress (ptr),
            // FileObject (ptr), TThreadId (u32, 4), ByteCount (u32, 4)
            let tid_off = 16 + ptr_size * 2;
            if data.len() < tid_off + 8 {
                return None;
            }
            let initial_qpc = read_i64(data, 0)?;
            let virtual_addr = read_ptr(data, 16, ptr_size)?;
            let thread_id = read_u32(data, tid_off)?;
            let byte_count = read_u32(data, tid_off + 4)?;
            let duration_us = ticks_to_us(end_qpc, initial_qpc, qpc_freq);
            let process_id = if header_pid != 0 && header_pid != u32::MAX {
                Some(header_pid)
            } else {
                None
            };
            Some(RawKernelEvent::HardPagefault {
                cpu_index,
                process_id,
                thread_id,
                virtual_addr,
                duration_us,
                byte_count,
            })
        } else {
            None
        }
    } else if provider_guid == THREAD_GUID {
        match opcode {
            OPCODE_START | OPCODE_DC_START => {
                // Layout: ProcessId (u32, 0), TThreadId (u32, 4)
                if data.len() < 8 {
                    return None;
                }
                let process_id = read_u32(data, 0)?;
                let thread_id = read_u32(data, 4)?;
                Some(RawKernelEvent::ThreadStart {
                    process_id,
                    thread_id,
                })
            }
            OPCODE_END => {
                if data.len() < 8 {
                    return None;
                }
                let thread_id = read_u32(data, 4)?;
                Some(RawKernelEvent::ThreadEnd { thread_id })
            }
            _ => None,
        }
    } else if provider_guid == PROCESS_GUID {
        match opcode {
            OPCODE_START | OPCODE_DC_START => {
                // Process_V3/V4: UniqueProcessKey (ptr), ProcessId (u32), ParentId (u32), ...
                if data.len() < ptr_size + 4 {
                    return None;
                }
                let process_id = read_u32(data, ptr_size)?;
                // ImageFileName is a null-terminated ASCII string near the end of the payload
                let image_name = extract_trailing_ascii_exe_name(data)
                    .unwrap_or_else(|| format!("PID {process_id}"));
                Some(RawKernelEvent::ProcessStart {
                    process_id,
                    image_name,
                })
            }
            _ => None,
        }
    } else if provider_guid == IMAGE_LOAD_GUID {
        match opcode {
            OPCODE_IMAGE_LOAD | OPCODE_DC_START => {
                // Image_Load: ImageBase (ptr), ImageSize (ptr), ProcessId (u32), ...
                if data.len() < ptr_size * 2 + 4 {
                    return None;
                }
                let base_address = read_ptr(data, 0, ptr_size)?;
                let image_size = read_ptr(data, ptr_size, ptr_size)?;
                // Only track kernel-space images
                if is_64bit && base_address < 0xFFFF_0000_0000_0000 {
                    return None;
                }
                let file_path = extract_trailing_utf16_path(data, ptr_size * 2 + 4)
                    .unwrap_or_else(|| format!("0x{base_address:016X}"));
                Some(RawKernelEvent::KernelImageLoad {
                    base_address,
                    image_size,
                    file_path,
                })
            }
            OPCODE_IMAGE_UNLOAD => {
                if data.len() < ptr_size {
                    return None;
                }
                let base_address = read_ptr(data, 0, ptr_size)?;
                if is_64bit && base_address < 0xFFFF_0000_0000_0000 {
                    return None;
                }
                Some(RawKernelEvent::KernelImageUnload { base_address })
            }
            _ => None,
        }
    } else {
        None
    }
}

pub fn ticks_to_us(end_qpc: i64, start_qpc: i64, qpc_freq: f64) -> f64 {
    if qpc_freq <= 0.0 || end_qpc <= start_qpc {
        return 0.0;
    }
    ((end_qpc - start_qpc) as f64 * 1_000_000.0) / qpc_freq
}

fn read_i64(data: &[u8], off: usize) -> Option<i64> {
    let bytes: [u8; 8] = data.get(off..off + 8)?.try_into().ok()?;
    Some(i64::from_le_bytes(bytes))
}

fn read_u32(data: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn read_u16(data: &[u8], off: usize) -> Option<u16> {
    let bytes: [u8; 2] = data.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_ptr(data: &[u8], off: usize, ptr_size: usize) -> Option<u64> {
    if ptr_size == 8 {
        let bytes: [u8; 8] = data.get(off..off + 8)?.try_into().ok()?;
        Some(u64::from_le_bytes(bytes))
    } else {
        let bytes: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
        Some(u32::from_le_bytes(bytes) as u64)
    }
}

fn extract_trailing_ascii_exe_name(data: &[u8]) -> Option<String> {
    // Scan printable ASCII substrings ending in ".exe"
    let mut best: Option<&str> = None;
    let mut i = 0usize;
    while i < data.len() {
        if data[i].is_ascii_graphic() {
            let start = i;
            while i < data.len() && data[i].is_ascii_graphic() {
                i += 1;
            }
            if let Ok(s) = std::str::from_utf8(&data[start..i])
                && s.len() >= 5
                && s.to_ascii_lowercase().ends_with(".exe")
            {
                best = Some(s);
            }
        } else {
            i += 1;
        }
    }
    best.map(|s| s.rsplit(['\\', '/']).next().unwrap_or(s).to_string())
}

fn extract_trailing_utf16_path(data: &[u8], min_off: usize) -> Option<String> {
    if data.len() <= min_off + 4 {
        return None;
    }
    // Look for a UTF-16LE path starting with '\' (0x5C, 0x00)
    let tail = &data[min_off..];
    for pos in 0..tail.len().saturating_sub(6) {
        if tail[pos] == b'\\' && tail[pos + 1] == 0 {
            let mut units = Vec::new();
            let mut p = pos;
            while p + 1 < tail.len() {
                let u = u16::from_le_bytes([tail[p], tail[p + 1]]);
                if u == 0 {
                    break;
                }
                units.push(u);
                p += 2;
            }
            if units.len() >= 4 {
                let s = String::from_utf16_lossy(&units);
                if s.contains('.') {
                    return Some(s);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_64bit_dpc_and_isr_events() {
        // qpc_freq = 10 MHz -> 10 ticks = 1 us
        let mut dpc = Vec::new();
        dpc.extend_from_slice(&1_000_000i64.to_le_bytes());
        dpc.extend_from_slice(&0xFFFF_F800_1234_5678u64.to_le_bytes());

        let ev = decode_kernel_event(
            PERF_INFO_GUID,
            OPCODE_DPC,
            true,
            3,
            0,
            1_005_000, // +5000 ticks = 500 us
            10_000_000.0,
            &dpc,
        )
        .unwrap();

        match ev {
            RawKernelEvent::Dpc {
                cpu_index,
                routine_addr,
                duration_us,
            } => {
                assert_eq!(cpu_index, 3);
                assert_eq!(routine_addr, 0xFFFF_F800_1234_5678);
                assert!((duration_us - 500.0).abs() < 0.001);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        let mut isr = Vec::new();
        isr.extend_from_slice(&2_000_000i64.to_le_bytes());
        isr.extend_from_slice(&0xFFFF_F800_AAAA_0000u64.to_le_bytes());
        isr.push(1u8); // ReturnValue
        isr.extend_from_slice(&0x0061u16.to_le_bytes()); // Vector

        let ev2 = decode_kernel_event(
            PERF_INFO_GUID,
            OPCODE_ISR_MSI,
            true,
            0,
            0,
            2_000_250, // +250 ticks = 25 us
            10_000_000.0,
            &isr,
        )
        .unwrap();

        match ev2 {
            RawKernelEvent::Isr {
                cpu_index,
                routine_addr,
                duration_us,
                vector,
            } => {
                assert_eq!(cpu_index, 0);
                assert_eq!(routine_addr, 0xFFFF_F800_AAAA_0000);
                assert!((duration_us - 25.0).abs() < 0.001);
                assert_eq!(vector, 0x0061);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn decodes_64bit_hard_pagefault_event() {
        let mut pf = Vec::new();
        pf.extend_from_slice(&5_000_000i64.to_le_bytes()); // InitialTime
        pf.extend_from_slice(&0u64.to_le_bytes()); // ReadOffset
        pf.extend_from_slice(&0x0000_7FF1_0000_1000u64.to_le_bytes()); // VirtualAddress
        pf.extend_from_slice(&0xFFFF_9000_0000_0000u64.to_le_bytes()); // FileObject
        pf.extend_from_slice(&8844u32.to_le_bytes()); // TThreadId
        pf.extend_from_slice(&4096u32.to_le_bytes()); // ByteCount

        let ev = decode_kernel_event(
            PAGE_FAULT_GUID,
            OPCODE_HARD_FAULT,
            true,
            2,
            u32::MAX,
            5_012_000, // +12000 ticks = 1200 us at 10 MHz
            10_000_000.0,
            &pf,
        )
        .unwrap();

        match ev {
            RawKernelEvent::HardPagefault {
                cpu_index,
                process_id,
                thread_id,
                virtual_addr,
                duration_us,
                byte_count,
            } => {
                assert_eq!(cpu_index, 2);
                assert_eq!(process_id, None);
                assert_eq!(thread_id, 8844);
                assert_eq!(virtual_addr, 0x0000_7FF1_0000_1000);
                assert!((duration_us - 1200.0).abs() < 0.001);
                assert_eq!(byte_count, 4096);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn tracks_ready_thread_to_cswitch_probe_wakeup_latency() {
        let mut tracker = ProbeWakeupTracker::default();
        let probe_tid = 7777u32;
        let other_tid = 1234u32;

        // Unrelated threads are ignored cleanly
        assert!(
            tracker
                .process_thread_sched_event(
                    OPCODE_READY_THREAD,
                    probe_tid,
                    0,
                    1_000_000,
                    10_000_000.0,
                    &other_tid.to_le_bytes(),
                )
                .is_none()
        );
        assert!(
            tracker
                .process_thread_sched_event(
                    OPCODE_CSWITCH,
                    probe_tid,
                    0,
                    1_000_500,
                    10_000_000.0,
                    &other_tid.to_le_bytes(),
                )
                .is_none()
        );

        // ReadyThread for probe_tid at t = 2_000_000 (10 MHz -> 10 ticks = 1 us)
        assert!(
            tracker
                .process_thread_sched_event(
                    OPCODE_READY_THREAD,
                    probe_tid,
                    1,
                    2_000_000,
                    10_000_000.0,
                    &probe_tid.to_le_bytes(),
                )
                .is_none()
        );

        // CSwitch onto probe_tid 235 ticks later -> 23.5 us on CPU 4
        let mut cswitch = Vec::new();
        cswitch.extend_from_slice(&probe_tid.to_le_bytes()); // NewThreadId
        cswitch.extend_from_slice(&0u32.to_le_bytes()); // OldThreadId (Idle)

        let ev = tracker
            .process_thread_sched_event(
                OPCODE_CSWITCH,
                probe_tid,
                4,
                2_000_235,
                10_000_000.0,
                &cswitch,
            )
            .expect("expected ProcessWakeupLatency event");

        match ev {
            RawKernelEvent::ProcessWakeupLatency {
                cpu_index,
                latency_us,
            } => {
                assert_eq!(cpu_index, 4);
                assert!((latency_us - 23.5).abs() < 0.001);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // Subsequent CSwitch without a matching ReadyThread produces nothing
        assert!(
            tracker
                .process_thread_sched_event(
                    OPCODE_CSWITCH,
                    probe_tid,
                    4,
                    2_001_000,
                    10_000_000.0,
                    &cswitch,
                )
                .is_none()
        );

        // CSwitch_OUT with OldThreadState == 1 (Ready, e.g. SetThreadGroupAffinity migration)
        // must suppress the ensuing ReadyThread -> CSwitch_IN migration pair.
        let mut cswitch_out_migrate = vec![0u8; 20];
        cswitch_out_migrate[0..4].copy_from_slice(&other_tid.to_le_bytes()); // NewThreadId
        cswitch_out_migrate[4..8].copy_from_slice(&probe_tid.to_le_bytes()); // OldThreadId
        cswitch_out_migrate[14] = 1; // Ready (not Waiting)
        assert!(
            tracker
                .process_thread_sched_event(
                    OPCODE_CSWITCH,
                    probe_tid,
                    4,
                    2_002_000,
                    10_000_000.0,
                    &cswitch_out_migrate,
                )
                .is_none()
        );
        assert!(
            tracker
                .process_thread_sched_event(
                    OPCODE_READY_THREAD,
                    probe_tid,
                    4,
                    2_002_010,
                    10_000_000.0,
                    &probe_tid.to_le_bytes(),
                )
                .is_none()
        );
        assert!(
            tracker
                .process_thread_sched_event(
                    OPCODE_CSWITCH,
                    probe_tid,
                    5,
                    2_002_090,
                    10_000_000.0,
                    &cswitch,
                )
                .is_none()
        );

        // CSwitch_OUT with OldThreadState == 5 (Waiting) re-enables wakeup tracking
        cswitch_out_migrate[14] = KTHREAD_STATE_WAITING;
        assert!(
            tracker
                .process_thread_sched_event(
                    OPCODE_CSWITCH,
                    probe_tid,
                    5,
                    2_003_000,
                    10_000_000.0,
                    &cswitch_out_migrate,
                )
                .is_none()
        );
        assert!(
            tracker
                .process_thread_sched_event(
                    OPCODE_READY_THREAD,
                    probe_tid,
                    5,
                    2_004_000,
                    10_000_000.0,
                    &probe_tid.to_le_bytes(),
                )
                .is_none()
        );
        let ev2 = tracker
            .process_thread_sched_event(
                OPCODE_CSWITCH,
                probe_tid,
                5,
                2_004_150,
                10_000_000.0,
                &cswitch,
            )
            .expect("expected ProcessWakeupLatency after Waiting state");
        match ev2 {
            RawKernelEvent::ProcessWakeupLatency { latency_us, .. } => {
                assert!((latency_us - 15.0).abs() < 0.001);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
}
