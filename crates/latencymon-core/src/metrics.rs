use crate::conclusion::Conclusion;
use crate::config::MeasuringMethod;
use std::collections::VecDeque;
use std::sync::Arc;

/// Standard LatencyMon microsecond bucket boundaries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LatencyBuckets {
    pub lt_250: u64,
    pub b_250_500: u64,
    pub b_500_1000: u64,
    pub b_1000_2000: u64,
    pub b_2000_4000: u64,
    pub gt_4000: u64,
}

impl LatencyBuckets {
    pub fn record_us(&mut self, us: f64) {
        if us < 250.0 {
            self.lt_250 += 1;
        } else if us < 500.0 {
            self.b_250_500 += 1;
        } else if us < 1000.0 {
            self.b_500_1000 += 1;
        } else if us < 2000.0 {
            self.b_1000_2000 += 1;
        } else if us < 4000.0 {
            self.b_2000_4000 += 1;
        } else {
            self.gt_4000 += 1;
        }
    }

    pub fn total(&self) -> u64 {
        self.lt_250
            + self.b_250_500
            + self.b_500_1000
            + self.b_1000_2000
            + self.b_2000_4000
            + self.gt_4000
    }
}

/// Fixed-memory rolling window for fast P50 / P95 / P99 computation in microseconds.
#[derive(Debug, Clone)]
pub struct RollingPercentiles {
    capacity: usize,
    samples: VecDeque<f64>,
}

impl RollingPercentiles {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(16),
            samples: VecDeque::with_capacity(capacity.max(16)),
        }
    }

    pub fn push(&mut self, value_us: f64) {
        if self.samples.len() >= self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(value_us.max(0.0));
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    pub fn summary(&self) -> PercentileSummary {
        if self.samples.is_empty() {
            return PercentileSummary::default();
        }
        let mut sorted: Vec<f64> = self.samples.iter().copied().collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let len = sorted.len();
        let sum: f64 = sorted.iter().sum();

        PercentileSummary {
            count: len as u64,
            avg_us: sum / len as f64,
            p50_us: percentile_at(&sorted, 0.50),
            p95_us: percentile_at(&sorted, 0.95),
            p99_us: percentile_at(&sorted, 0.99),
            max_us: *sorted.last().unwrap_or(&0.0),
        }
    }
}

fn percentile_at(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PercentileSummary {
    pub count: u64,
    pub avg_us: f64,
    pub p50_us: f64,
    pub p95_us: f64,
    pub p99_us: f64,
    pub max_us: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TimelinePoint {
    pub elapsed_secs: f64,
    pub latency_us: f64,
    pub max_dpc_us: f64,
    pub max_isr_us: f64,
    pub hard_pagefaults: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionState {
    #[default]
    Ready,
    Running,
    Stopped,
    StoppedBuffersLost,
}

impl SessionState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::Running => "Running",
            Self::Stopped => "Stopped",
            Self::StoppedBuffersLost => "Stopped (ETW buffers lost)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackendKind {
    #[default]
    UserModeEtwAndProbe,
    /// Reserved for future clean-room Rust kernel driver.
    KernelDriverAndEtw,
}

impl BackendKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::UserModeEtwAndProbe => "User-Mode ETW + High-Res Probe",
            Self::KernelDriverAndEtw => "Kernel Driver + ETW",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SystemInfo {
    pub computer_name: String,
    pub os_name: String,
    pub os_version: String,
    pub hardware_vendor: String,
    pub hardware_model: String,
    pub bios_version: String,
    pub cpu_model: String,
    pub physical_cores: u32,
    pub logical_cpus: u32,
    pub total_ram_mb: u64,
    pub active_power_plan: String,
    pub timer_resolution_us: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct CpuSpeedCheck {
    pub reported_mhz: u32,
    pub measured_mhz: Option<u32>,
    pub throttling_suspected: bool,
}

#[derive(Debug, Clone, Default)]
pub struct DriverRow {
    pub file_name: String,
    pub full_path: String,
    pub description: String,
    pub company: String,
    pub version: String,
    pub base_address: u64,
    pub isr_count: u64,
    pub dpc_count: u64,
    pub highest_isr_us: f64,
    pub highest_dpc_us: f64,
    pub total_isr_us: f64,
    pub total_dpc_us: f64,
}

impl DriverRow {
    pub fn highest_execution_us(&self) -> f64 {
        self.highest_isr_us.max(self.highest_dpc_us)
    }

    pub fn highest_execution_ms(&self) -> f64 {
        self.highest_execution_us() / 1000.0
    }

    pub fn total_execution_ms(&self) -> f64 {
        (self.total_isr_us + self.total_dpc_us) / 1000.0
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProcessRow {
    pub pid: u32,
    pub image_name: String,
    pub full_path: String,
    pub description: String,
    pub company: String,
    pub version: String,
    pub hard_pagefaults: u64,
    pub highest_resolution_us: f64,
    pub total_resolution_us: f64,
}

impl ProcessRow {
    pub fn total_resolution_ms(&self) -> f64 {
        self.total_resolution_us / 1000.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CoreEfficiency {
    #[default]
    Standard,
    Performance,
    Efficiency,
}

impl CoreEfficiency {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Standard => "",
            Self::Performance => "P",
            Self::Efficiency => "E",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CpuRow {
    /// Contiguous logical processor index (`0..total_logical_cpus`), matching ETW `ProcessorIndex`.
    pub cpu_index: u32,
    /// Windows processor group index (`0` on <= 64-CPU systems).
    pub group: u16,
    /// Processor number within `group` (`0..63`).
    pub group_number: u8,
    pub monitored: bool,
    pub efficiency: CoreEfficiency,
    pub isr_count: u64,
    pub highest_isr_us: f64,
    pub total_isr_us: f64,
    pub dpc_count: u64,
    pub highest_dpc_us: f64,
    pub total_dpc_us: f64,
    /// Estimated recent interrupt/DPC utilization percentage (0.0..=100.0) for heat grid.
    pub interrupt_percent: f64,
}

impl CpuRow {
    pub fn total_execution_ms(&self) -> f64 {
        (self.total_isr_us + self.total_dpc_us) / 1000.0
    }

    pub fn highest_execution_us(&self) -> f64 {
        self.highest_isr_us.max(self.highest_dpc_us)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorEventKind {
    Dpc,
    Isr,
    HardPagefault,
}

impl MonitorEventKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dpc => "DPC",
            Self::Isr => "ISR",
            Self::HardPagefault => "Hard Pagefault",
        }
    }
}

#[derive(Debug, Clone)]
pub struct MonitorEvent {
    pub elapsed_secs: f64,
    pub kind: MonitorEventKind,
    pub cpu_index: u32,
    pub duration_us: f64,
    pub module_or_process: String,
    pub routine_or_addr: u64,
    pub description: String,
}

#[derive(Debug, Clone, Default)]
pub struct EtwSessionStats {
    pub events_processed: u64,
    pub events_per_sec: f64,
    pub events_lost: u64,
    pub buffers_lost: u64,
    pub configured_min_buffers: u32,
    pub configured_max_buffers: u32,
    pub configured_buffer_size_kb: u32,
}

#[derive(Debug, Clone)]
pub struct SessionSnapshot {
    pub state: SessionState,
    pub backend: BackendKind,
    pub measuring_method: MeasuringMethod,
    pub elapsed_secs: f64,
    pub is_elevated: bool,

    pub system_info: SystemInfo,
    pub cpu_speed: CpuSpeedCheck,

    // Active latency probe metrics
    pub current_latency_us: f64,
    pub highest_latency_us: f64,
    pub avg_latency_us: f64,
    pub latency_sample_count: u64,
    pub latency_buckets: LatencyBuckets,
    pub windowed_percentiles: PercentileSummary,

    // ISR aggregates
    pub highest_isr_us: f64,
    pub highest_isr_driver: String,
    pub highest_isr_desc: String,
    pub total_isr_count: u64,
    pub total_isr_us: f64,
    pub isr_buckets: LatencyBuckets,

    // DPC aggregates
    pub highest_dpc_us: f64,
    pub highest_dpc_driver: String,
    pub highest_dpc_desc: String,
    pub total_dpc_count: u64,
    pub total_dpc_us: f64,
    pub dpc_buckets: LatencyBuckets,

    // Hard Pagefault aggregates
    pub highest_hpf_us: f64,
    pub highest_hpf_process: String,
    pub total_hard_pagefaults: u64,
    pub hardest_hit_process: String,
    pub hardest_hit_process_count: u64,

    // Collections
    pub drivers: Vec<DriverRow>,
    pub processes: Vec<ProcessRow>,
    pub cpus: Vec<CpuRow>,
    pub timeline: Vec<TimelinePoint>,
    pub monitor_events: Arc<Vec<Arc<MonitorEvent>>>,

    pub etw_stats: EtwSessionStats,
    pub conclusion: Conclusion,
}

impl Default for SessionSnapshot {
    fn default() -> Self {
        let mut snap = Self {
            state: SessionState::Ready,
            backend: BackendKind::UserModeEtwAndProbe,
            measuring_method: MeasuringMethod::InterruptToUserProcess,
            elapsed_secs: 0.0,
            is_elevated: false,
            system_info: SystemInfo::default(),
            cpu_speed: CpuSpeedCheck::default(),
            current_latency_us: 0.0,
            highest_latency_us: 0.0,
            avg_latency_us: 0.0,
            latency_sample_count: 0,
            latency_buckets: LatencyBuckets::default(),
            windowed_percentiles: PercentileSummary::default(),
            highest_isr_us: 0.0,
            highest_isr_driver: String::new(),
            highest_isr_desc: String::new(),
            total_isr_count: 0,
            total_isr_us: 0.0,
            isr_buckets: LatencyBuckets::default(),
            highest_dpc_us: 0.0,
            highest_dpc_driver: String::new(),
            highest_dpc_desc: String::new(),
            total_dpc_count: 0,
            total_dpc_us: 0.0,
            dpc_buckets: LatencyBuckets::default(),
            highest_hpf_us: 0.0,
            highest_hpf_process: String::new(),
            total_hard_pagefaults: 0,
            hardest_hit_process: String::new(),
            hardest_hit_process_count: 0,
            drivers: Vec::new(),
            processes: Vec::new(),
            cpus: Vec::new(),
            timeline: Vec::new(),
            monitor_events: Arc::new(Vec::new()),
            etw_stats: EtwSessionStats::default(),
            conclusion: Conclusion::idle(),
        };
        snap.conclusion = Conclusion::evaluate(&snap);
        snap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolling_percentiles_compute_p50_p95_p99() {
        let mut rp = RollingPercentiles::new(100);
        for i in 1..=100 {
            rp.push(i as f64);
        }
        let s = rp.summary();
        assert_eq!(s.count, 100);
        assert!((s.p50_us - 50.0).abs() <= 1.0);
        assert!((s.p95_us - 95.0).abs() <= 1.0);
        assert!((s.p99_us - 99.0).abs() <= 1.0);
        assert_eq!(s.max_us, 100.0);
    }

    #[test]
    fn latency_buckets_classify_boundaries() {
        let mut b = LatencyBuckets::default();
        for &v in &[10.0, 249.9, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 9999.0] {
            b.record_us(v);
        }
        assert_eq!(b.lt_250, 2);
        assert_eq!(b.b_250_500, 1);
        assert_eq!(b.b_500_1000, 1);
        assert_eq!(b.b_1000_2000, 1);
        assert_eq!(b.b_2000_4000, 1);
        assert_eq!(b.gt_4000, 2);
        assert_eq!(b.total(), 8);
    }
}
