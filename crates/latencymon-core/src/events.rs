/// Compact kernel telemetry events decoded from Windows ETW buffers with minimal overhead.
#[derive(Debug, Clone)]
pub enum RawKernelEvent {
    Isr {
        cpu_index: u32,
        routine_addr: u64,
        duration_us: f64,
        vector: u16,
    },
    Dpc {
        cpu_index: u32,
        routine_addr: u64,
        duration_us: f64,
    },
    HardPagefault {
        cpu_index: u32,
        process_id: Option<u32>,
        thread_id: u32,
        virtual_addr: u64,
        duration_us: f64,
        byte_count: u32,
    },
    ThreadStart {
        process_id: u32,
        thread_id: u32,
    },
    ThreadEnd {
        thread_id: u32,
    },
    ProcessStart {
        process_id: u32,
        image_name: String,
    },
    KernelImageLoad {
        base_address: u64,
        image_size: u64,
        file_path: String,
    },
    KernelImageUnload {
        base_address: u64,
    },
    /// Exact kernel-to-user-process scheduling wakeup latency (`ReadyThread` -> `CSwitch`)
    /// measured on our dedicated `TIME_CRITICAL` probe thread via raw ETW QPC timestamps.
    ProcessWakeupLatency {
        cpu_index: u32,
        latency_us: f64,
    },
}
