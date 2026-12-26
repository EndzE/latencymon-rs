use crate::conclusion::Conclusion;
use crate::config::AppConfig;
use crate::events::RawKernelEvent;
use crate::metrics::{
    BackendKind, CpuRow, CpuSpeedCheck, DriverRow, EtwSessionStats, LatencyBuckets, MonitorEvent,
    MonitorEventKind, ProcessRow, RollingPercentiles, SessionSnapshot, SessionState, SystemInfo,
    TimelinePoint,
};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

type TidFallbackFn = Box<dyn Fn(u32) -> Option<u32> + Send>;
type PathNormalizerFn = Box<dyn Fn(&str) -> String + Send>;

#[derive(Debug, Clone, Copy)]
pub struct DriverRange {
    pub base: u64,
    pub end: u64,
    pub driver_idx: usize,
}

/// Real-time telemetry aggregator fed by ETW consumer batches and active latency probe samples.
/// Produces immutable `SessionSnapshot` objects at 4 Hz for lock-free GPUI rendering.
pub struct MetricsAggregator {
    config: AppConfig,
    backend: BackendKind,
    is_elevated: bool,
    system_info: SystemInfo,
    cpu_speed: CpuSpeedCheck,

    drivers: Vec<DriverRow>,
    driver_ranges: Vec<DriverRange>,
    unknown_driver_idx: Option<usize>,

    processes: HashMap<u32, ProcessRow>,
    tid_to_pid: HashMap<u32, u32>,
    tid_fallback: Option<TidFallbackFn>,
    path_normalizer: Option<PathNormalizerFn>,

    cpus: Vec<CpuRow>,
    prev_cpu_exec_us: Vec<f64>,
    last_publish_elapsed: f64,

    // Active latency probe stats
    current_latency_us: f64,
    highest_latency_us: f64,
    total_latency_us: f64,
    latency_sample_count: u64,
    latency_buckets: LatencyBuckets,
    windowed_percentiles: RollingPercentiles,

    // Global ISR aggregates
    highest_isr_us: f64,
    highest_isr_driver: String,
    highest_isr_desc: String,
    total_isr_count: u64,
    total_isr_us: f64,
    isr_buckets: LatencyBuckets,

    // Global DPC aggregates
    highest_dpc_us: f64,
    highest_dpc_driver: String,
    highest_dpc_desc: String,
    total_dpc_count: u64,
    total_dpc_us: f64,
    dpc_buckets: LatencyBuckets,

    // Global Hard Pagefault aggregates
    highest_hpf_us: f64,
    highest_hpf_process: String,
    total_hard_pagefaults: u64,

    // Rolling 60s timeline (@ 4 Hz = 240 points)
    timeline: VecDeque<TimelinePoint>,
    tick_max_latency_us: f64,
    tick_max_dpc_us: f64,
    tick_max_isr_us: f64,
    tick_hard_pagefaults: u32,

    // Monitor event ring buffer (populated only when config.monitor.enabled)
    monitor_events: VecDeque<Arc<MonitorEvent>>,
    cached_monitor_events: Arc<Vec<Arc<MonitorEvent>>>,
    monitor_events_dirty: bool,

    // ETW counters
    etw_stats: EtwSessionStats,
    prev_events_processed: u64,
}

impl MetricsAggregator {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: AppConfig,
        backend: BackendKind,
        is_elevated: bool,
        system_info: SystemInfo,
        cpu_speed: CpuSpeedCheck,
        drivers: Vec<DriverRow>,
        mut driver_ranges: Vec<DriverRange>,
        processes: Vec<ProcessRow>,
        cpus: Vec<CpuRow>,
        tid_to_pid: HashMap<u32, u32>,
    ) -> Self {
        driver_ranges.sort_unstable_by_key(|r| r.base);
        let proc_map: HashMap<u32, ProcessRow> =
            processes.into_iter().map(|p| (p.pid, p)).collect();
        let cpu_len = cpus.len();
        let etw_stats = EtwSessionStats {
            configured_buffer_size_kb: config.etw.buffer_size_kb,
            configured_min_buffers: config.etw.min_buffers,
            configured_max_buffers: config.etw.max_buffers,
            ..Default::default()
        };

        Self {
            config,
            backend,
            is_elevated,
            system_info,
            cpu_speed,
            drivers,
            driver_ranges,
            unknown_driver_idx: None,
            processes: proc_map,
            tid_to_pid,
            tid_fallback: None,
            path_normalizer: None,
            cpus,
            prev_cpu_exec_us: vec![0.0; cpu_len],
            last_publish_elapsed: 0.0,
            current_latency_us: 0.0,
            highest_latency_us: 0.0,
            total_latency_us: 0.0,
            latency_sample_count: 0,
            latency_buckets: LatencyBuckets::default(),
            windowed_percentiles: RollingPercentiles::new(1000),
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
            timeline: VecDeque::with_capacity(240),
            tick_max_latency_us: 0.0,
            tick_max_dpc_us: 0.0,
            tick_max_isr_us: 0.0,
            tick_hard_pagefaults: 0,
            monitor_events: VecDeque::new(),
            cached_monitor_events: Arc::new(Vec::new()),
            monitor_events_dirty: false,
            etw_stats,
            prev_events_processed: 0,
        }
    }

    pub fn set_tid_fallback(&mut self, f: impl Fn(u32) -> Option<u32> + Send + 'static) {
        self.tid_fallback = Some(Box::new(f));
    }

    pub fn set_path_normalizer(&mut self, f: impl Fn(&str) -> String + Send + 'static) {
        self.path_normalizer = Some(Box::new(f));
    }

    pub fn set_effective_etw_config(
        &mut self,
        buffer_size_kb: u32,
        min_buffers: u32,
        max_buffers: u32,
    ) {
        self.etw_stats.configured_buffer_size_kb = buffer_size_kb;
        self.etw_stats.configured_min_buffers = min_buffers;
        self.etw_stats.configured_max_buffers = max_buffers;
    }

    pub fn update_monitor_config(&mut self, monitor: crate::config::MonitorConfig) {
        self.config.monitor = monitor;
    }

    pub fn set_etw_loss_stats(&mut self, events_lost: u64, buffers_lost: u64) {
        self.etw_stats.events_lost = events_lost;
        self.etw_stats.buffers_lost = buffers_lost;
    }

    pub fn ingest_probe_sample(&mut self, cpu_index: u32, latency_us: f64) {
        if !self.config.cpus.is_monitored(cpu_index) {
            return;
        }
        let Some(val) = sanitize_duration_us(latency_us) else {
            return;
        };
        self.current_latency_us = val;
        if val > self.highest_latency_us {
            self.highest_latency_us = val;
        }
        self.total_latency_us += val;
        self.latency_sample_count += 1;
        self.latency_buckets.record_us(val);
        self.windowed_percentiles.push(val);
        if val > self.tick_max_latency_us {
            self.tick_max_latency_us = val;
        }
    }

    pub fn ingest_batch(&mut self, events: &[RawKernelEvent], elapsed_secs: f64) {
        self.etw_stats.events_processed += events.len() as u64;

        for ev in events {
            match ev {
                RawKernelEvent::Isr {
                    cpu_index,
                    routine_addr,
                    duration_us,
                    ..
                } => {
                    if !self.config.general.retrieve_dpc_isr_info
                        || !self.config.cpus.is_monitored(*cpu_index)
                    {
                        continue;
                    }
                    let Some(dur) = sanitize_duration_us(*duration_us) else {
                        continue;
                    };
                    let drv_idx = self.resolve_or_unknown_driver(*routine_addr);
                    let (drv_name, drv_desc) = {
                        let d = &mut self.drivers[drv_idx];
                        d.isr_count += 1;
                        d.total_isr_us += dur;
                        if dur > d.highest_isr_us {
                            d.highest_isr_us = dur;
                        }
                        (d.file_name.clone(), d.description.clone())
                    };

                    self.total_isr_count += 1;
                    self.total_isr_us += dur;
                    self.isr_buckets.record_us(dur);
                    if dur > self.tick_max_isr_us {
                        self.tick_max_isr_us = dur;
                    }
                    if dur > self.highest_isr_us {
                        self.highest_isr_us = dur;
                        self.highest_isr_driver = drv_name.clone();
                        self.highest_isr_desc = drv_desc.clone();
                    }

                    if let Some(cpu) = self.cpus.get_mut(*cpu_index as usize) {
                        cpu.isr_count += 1;
                        cpu.total_isr_us += dur;
                        if dur > cpu.highest_isr_us {
                            cpu.highest_isr_us = dur;
                        }
                    }

                    if self.config.monitor.enabled
                        && self.config.monitor.record_isrs
                        && dur >= self.config.monitor.min_isr_us as f64
                    {
                        self.push_monitor_event(MonitorEvent {
                            elapsed_secs,
                            kind: MonitorEventKind::Isr,
                            cpu_index: *cpu_index,
                            duration_us: dur,
                            module_or_process: drv_name,
                            routine_or_addr: *routine_addr,
                            description: drv_desc,
                        });
                    }
                }

                RawKernelEvent::Dpc {
                    cpu_index,
                    routine_addr,
                    duration_us,
                } => {
                    if !self.config.general.retrieve_dpc_isr_info
                        || !self.config.cpus.is_monitored(*cpu_index)
                    {
                        continue;
                    }
                    let Some(dur) = sanitize_duration_us(*duration_us) else {
                        continue;
                    };
                    let drv_idx = self.resolve_or_unknown_driver(*routine_addr);
                    let (drv_name, drv_desc) = {
                        let d = &mut self.drivers[drv_idx];
                        d.dpc_count += 1;
                        d.total_dpc_us += dur;
                        if dur > d.highest_dpc_us {
                            d.highest_dpc_us = dur;
                        }
                        (d.file_name.clone(), d.description.clone())
                    };

                    self.total_dpc_count += 1;
                    self.total_dpc_us += dur;
                    self.dpc_buckets.record_us(dur);
                    if dur > self.tick_max_dpc_us {
                        self.tick_max_dpc_us = dur;
                    }
                    if dur > self.highest_dpc_us {
                        self.highest_dpc_us = dur;
                        self.highest_dpc_driver = drv_name.clone();
                        self.highest_dpc_desc = drv_desc.clone();
                    }

                    if let Some(cpu) = self.cpus.get_mut(*cpu_index as usize) {
                        cpu.dpc_count += 1;
                        cpu.total_dpc_us += dur;
                        if dur > cpu.highest_dpc_us {
                            cpu.highest_dpc_us = dur;
                        }
                    }

                    if self.config.monitor.enabled
                        && self.config.monitor.record_dpcs
                        && dur >= self.config.monitor.min_dpc_us as f64
                    {
                        self.push_monitor_event(MonitorEvent {
                            elapsed_secs,
                            kind: MonitorEventKind::Dpc,
                            cpu_index: *cpu_index,
                            duration_us: dur,
                            module_or_process: drv_name,
                            routine_or_addr: *routine_addr,
                            description: drv_desc,
                        });
                    }
                }

                RawKernelEvent::HardPagefault {
                    cpu_index,
                    process_id,
                    thread_id,
                    virtual_addr,
                    duration_us,
                    ..
                } => {
                    let Some(dur) = sanitize_duration_us(*duration_us) else {
                        continue;
                    };
                    // In ETW PageFault_HardFault (Opcode 32), `TThreadId` in the payload is the
                    // authoritative faulting thread; `EventHeader.ProcessId` is often the arbitrary
                    // process context executing when disk I/O completed.
                    let pid = if let Some(&cached_pid) = self.tid_to_pid.get(thread_id) {
                        cached_pid
                    } else if let Some(resolved_pid) = self
                        .tid_fallback
                        .as_ref()
                        .and_then(|resolver| resolver(*thread_id))
                    {
                        self.tid_to_pid.insert(*thread_id, resolved_pid);
                        resolved_pid
                    } else {
                        process_id.unwrap_or(4)
                    };

                    let (proc_name, proc_desc) = {
                        let entry = self.processes.entry(pid).or_insert_with(|| ProcessRow {
                            pid,
                            image_name: if pid == 4 {
                                "System".into()
                            } else {
                                format!("PID {pid}")
                            },
                            ..Default::default()
                        });
                        entry.hard_pagefaults += 1;
                        entry.total_resolution_us += dur;
                        if dur > entry.highest_resolution_us {
                            entry.highest_resolution_us = dur;
                        }
                        (entry.image_name.clone(), entry.description.clone())
                    };

                    self.total_hard_pagefaults += 1;
                    self.tick_hard_pagefaults = self.tick_hard_pagefaults.saturating_add(1);
                    if dur > self.highest_hpf_us {
                        self.highest_hpf_us = dur;
                        self.highest_hpf_process = proc_name.clone();
                    }

                    if self.config.monitor.enabled && self.config.monitor.record_hard_pagefaults {
                        self.push_monitor_event(MonitorEvent {
                            elapsed_secs,
                            kind: MonitorEventKind::HardPagefault,
                            cpu_index: *cpu_index,
                            duration_us: dur,
                            module_or_process: proc_name,
                            routine_or_addr: *virtual_addr,
                            description: proc_desc,
                        });
                    }
                }

                RawKernelEvent::ThreadStart {
                    process_id,
                    thread_id,
                } => {
                    self.tid_to_pid.insert(*thread_id, *process_id);
                }

                RawKernelEvent::ThreadEnd { thread_id } => {
                    self.tid_to_pid.remove(thread_id);
                }

                RawKernelEvent::ProcessStart {
                    process_id,
                    image_name,
                } => {
                    self.processes
                        .entry(*process_id)
                        .and_modify(|row| {
                            if row.image_name.starts_with("PID ")
                                || !row.image_name.eq_ignore_ascii_case(image_name)
                            {
                                row.image_name = image_name.clone();
                                row.full_path.clear();
                                row.description.clear();
                                row.company.clear();
                                row.version.clear();
                            }
                        })
                        .or_insert_with(|| ProcessRow {
                            pid: *process_id,
                            image_name: image_name.clone(),
                            ..Default::default()
                        });
                }

                RawKernelEvent::KernelImageLoad {
                    base_address,
                    image_size,
                    file_path,
                } => {
                    if *base_address == 0 || *image_size == 0 {
                        continue;
                    }
                    let end = base_address.saturating_add(*image_size);
                    let normalized_path = match &self.path_normalizer {
                        Some(norm) => norm(file_path),
                        None => file_path.clone(),
                    };
                    let file_name = normalized_path
                        .rsplit(['\\', '/'])
                        .next()
                        .unwrap_or(normalized_path.as_str())
                        .to_string();

                    // Remove any stale overlapping address range before inserting the new load
                    // (handles driver reload at a reused kernel VA even if Image_Unload was missed).
                    self.driver_ranges
                        .retain(|r| r.end <= *base_address || r.base >= end);

                    // Reuse existing enriched DriverRow if already seeded at startup (prevents
                    // duplicate blank rows when ETW Image_DCStart reports loaded drivers).
                    let driver_idx = if let Some(existing_idx) = self
                        .drivers
                        .iter()
                        .position(|d| d.file_name.eq_ignore_ascii_case(&file_name))
                    {
                        if self.drivers[existing_idx].base_address == 0 {
                            self.drivers[existing_idx].base_address = *base_address;
                        }
                        existing_idx
                    } else {
                        let idx = self.drivers.len();
                        self.drivers.push(DriverRow {
                            file_name,
                            full_path: normalized_path,
                            base_address: *base_address,
                            ..Default::default()
                        });
                        idx
                    };

                    self.driver_ranges.push(DriverRange {
                        base: *base_address,
                        end,
                        driver_idx,
                    });
                    self.driver_ranges.sort_unstable_by_key(|r| r.base);
                }

                RawKernelEvent::KernelImageUnload { base_address } => {
                    if *base_address != 0 {
                        self.driver_ranges.retain(|r| r.base != *base_address);
                    }
                }

                RawKernelEvent::ProcessWakeupLatency {
                    cpu_index,
                    latency_us,
                } => {
                    self.ingest_probe_sample(*cpu_index, *latency_us);
                }
            }
        }
    }

    pub fn publish_snapshot(&mut self, state: SessionState, elapsed_secs: f64) -> SessionSnapshot {
        let dt = (elapsed_secs - self.last_publish_elapsed).max(0.05);
        self.last_publish_elapsed = elapsed_secs;

        // Rolling events/sec
        let delta_ev = self
            .etw_stats
            .events_processed
            .saturating_sub(self.prev_events_processed);
        self.prev_events_processed = self.etw_stats.events_processed;
        self.etw_stats.events_per_sec = delta_ev as f64 / dt;

        // Rolling per-CPU interrupt/DPC utilization percentage
        let window_us = dt * 1_000_000.0;
        for (i, cpu) in self.cpus.iter_mut().enumerate() {
            let cur_exec = cpu.total_isr_us + cpu.total_dpc_us;
            let prev = self.prev_cpu_exec_us.get(i).copied().unwrap_or(0.0);
            let delta_exec = (cur_exec - prev).max(0.0);
            if i < self.prev_cpu_exec_us.len() {
                self.prev_cpu_exec_us[i] = cur_exec;
            }
            cpu.interrupt_percent = ((delta_exec / window_us) * 100.0).clamp(0.0, 100.0);
        }

        // Push timeline sample while running
        if state == SessionState::Running {
            if self.timeline.len() >= 240 {
                self.timeline.pop_front();
            }
            self.timeline.push_back(TimelinePoint {
                elapsed_secs,
                latency_us: self.tick_max_latency_us,
                max_dpc_us: self.tick_max_dpc_us,
                max_isr_us: self.tick_max_isr_us,
                hard_pagefaults: self.tick_hard_pagefaults,
            });
            self.tick_max_latency_us = 0.0;
            self.tick_max_dpc_us = 0.0;
            self.tick_max_isr_us = 0.0;
            self.tick_hard_pagefaults = 0;
        }

        // Find hardest-hit process by hard pagefaults
        let mut hardest_proc = String::new();
        let mut hardest_count = 0u64;
        for p in self.processes.values() {
            if p.hard_pagefaults > hardest_count {
                hardest_count = p.hard_pagefaults;
                hardest_proc = p.image_name.clone();
            }
        }

        let avg_latency_us = if self.latency_sample_count > 0 {
            self.total_latency_us / self.latency_sample_count as f64
        } else {
            0.0
        };

        if self.monitor_events_dirty {
            self.cached_monitor_events = Arc::new(self.monitor_events.iter().cloned().collect());
            self.monitor_events_dirty = false;
        }

        let mut snap = SessionSnapshot {
            state,
            backend: self.backend,
            measuring_method: self.config.general.measuring_method,
            elapsed_secs,
            is_elevated: self.is_elevated,
            system_info: self.system_info.clone(),
            cpu_speed: self.cpu_speed.clone(),
            current_latency_us: self.current_latency_us,
            highest_latency_us: self.highest_latency_us,
            avg_latency_us,
            latency_sample_count: self.latency_sample_count,
            latency_buckets: self.latency_buckets,
            windowed_percentiles: self.windowed_percentiles.summary(),
            highest_isr_us: self.highest_isr_us,
            highest_isr_driver: self.highest_isr_driver.clone(),
            highest_isr_desc: self.highest_isr_desc.clone(),
            total_isr_count: self.total_isr_count,
            total_isr_us: self.total_isr_us,
            isr_buckets: self.isr_buckets,
            highest_dpc_us: self.highest_dpc_us,
            highest_dpc_driver: self.highest_dpc_driver.clone(),
            highest_dpc_desc: self.highest_dpc_desc.clone(),
            total_dpc_count: self.total_dpc_count,
            total_dpc_us: self.total_dpc_us,
            dpc_buckets: self.dpc_buckets,
            highest_hpf_us: self.highest_hpf_us,
            highest_hpf_process: self.highest_hpf_process.clone(),
            total_hard_pagefaults: self.total_hard_pagefaults,
            hardest_hit_process: hardest_proc,
            hardest_hit_process_count: hardest_count,
            drivers: self.drivers.clone(),
            processes: self.processes.values().cloned().collect(),
            cpus: self.cpus.clone(),
            timeline: self.timeline.iter().copied().collect(),
            monitor_events: self.cached_monitor_events.clone(),
            etw_stats: self.etw_stats.clone(),
            conclusion: Conclusion::idle(),
        };
        snap.conclusion = Conclusion::evaluate(&snap);
        snap
    }

    fn resolve_driver_index(&self, address: u64) -> Option<usize> {
        let idx = self.driver_ranges.partition_point(|r| r.base <= address);
        if idx == 0 {
            return None;
        }
        let cand = &self.driver_ranges[idx - 1];
        if address < cand.end {
            Some(cand.driver_idx)
        } else {
            None
        }
    }

    fn resolve_or_unknown_driver(&mut self, address: u64) -> usize {
        if let Some(idx) = self.resolve_driver_index(address) {
            return idx;
        }
        if let Some(idx) = self.unknown_driver_idx {
            return idx;
        }
        let idx = self.drivers.len();
        self.drivers.push(DriverRow {
            file_name: "Unknown (Unmapped)".into(),
            description: "Kernel routine outside static module table".into(),
            ..Default::default()
        });
        self.unknown_driver_idx = Some(idx);
        idx
    }

    fn push_monitor_event(&mut self, ev: MonitorEvent) {
        let cap = self.config.monitor.max_events.max(1000);
        if self.monitor_events.len() >= cap {
            self.monitor_events.pop_front();
        }
        self.monitor_events.push_back(Arc::new(ev));
        self.monitor_events_dirty = true;
    }
}

/// Guards against occasional QPC wrap/clock skew outliers (> 10 seconds in a single routine).
/// Returns `None` so corrupt outliers are discarded rather than inflating `< 250 µs` counts.
fn sanitize_duration_us(raw: f64) -> Option<f64> {
    if !raw.is_finite() || raw < 0.0 || raw > 10_000_000.0 {
        None
    } else {
        Some(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregates_isr_dpc_and_hard_pagefault_with_tid_lookup() {
        let mut cfg = AppConfig::default();
        cfg.monitor.enabled = true;
        cfg.monitor.min_dpc_us = 100;

        let drivers = vec![DriverRow {
            file_name: "nvlddmkm.sys".into(),
            description: "NVIDIA Kernel Driver".into(),
            base_address: 0xFFFF_F800_1000,
            ..Default::default()
        }];
        let ranges = vec![DriverRange {
            base: 0xFFFF_F800_1000,
            end: 0xFFFF_F800_5000,
            driver_idx: 0,
        }];
        let procs = vec![ProcessRow {
            pid: 4242,
            image_name: "daw.exe".into(),
            ..Default::default()
        }];
        let cpus = vec![CpuRow {
            cpu_index: 0,
            monitored: true,
            ..Default::default()
        }];
        let mut tid_map = HashMap::new();
        tid_map.insert(9001, 4242);

        let mut agg = MetricsAggregator::new(
            cfg,
            BackendKind::UserModeEtwAndProbe,
            true,
            SystemInfo::default(),
            CpuSpeedCheck::default(),
            drivers,
            ranges,
            procs,
            cpus,
            tid_map,
        );

        agg.ingest_batch(
            &[
                RawKernelEvent::Dpc {
                    cpu_index: 0,
                    routine_addr: 0xFFFF_F800_2200,
                    duration_us: 1450.0,
                },
                RawKernelEvent::Isr {
                    cpu_index: 0,
                    routine_addr: 0xFFFF_F800_1100,
                    duration_us: 120.0,
                    vector: 0x51,
                },
                RawKernelEvent::HardPagefault {
                    cpu_index: 0,
                    process_id: Some(4), // Completion context is System, but TThreadId belongs to daw.exe
                    thread_id: 9001,
                    virtual_addr: 0x7FF0_0000,
                    duration_us: 820.0,
                    byte_count: 4096,
                },
                RawKernelEvent::ProcessWakeupLatency {
                    cpu_index: 0,
                    latency_us: 24.5,
                },
                RawKernelEvent::ProcessWakeupLatency {
                    cpu_index: 0,
                    latency_us: 112.0,
                },
            ],
            1.25,
        );

        let snap = agg.publish_snapshot(SessionState::Running, 1.25);
        assert_eq!(snap.highest_dpc_driver, "nvlddmkm.sys");
        assert!((snap.highest_dpc_us - 1450.0).abs() < 0.01);
        assert_eq!(snap.total_isr_count, 1);
        assert_eq!(snap.total_hard_pagefaults, 1);
        assert_eq!(snap.hardest_hit_process, "daw.exe");
        assert_eq!(snap.latency_sample_count, 2);
        assert!((snap.current_latency_us - 112.0).abs() < 0.01);
        assert!((snap.highest_latency_us - 112.0).abs() < 0.01);
        assert!((snap.avg_latency_us - 68.25).abs() < 0.01);
        assert_eq!(snap.monitor_events.len(), 2); // 1 DPC >= 100us + 1 HPF
        assert_eq!(snap.timeline.len(), 1);
        assert!((snap.timeline[0].max_dpc_us - 1450.0).abs() < 0.01);
        assert!((snap.timeline[0].latency_us - 112.0).abs() < 0.01);

        // Snapshot without new monitor events reuses the exact same Arc allocation
        let snap2 = agg.publish_snapshot(SessionState::Running, 1.5);
        assert!(Arc::ptr_eq(&snap.monitor_events, &snap2.monitor_events));
    }

    #[test]
    fn discards_invalid_outliers_and_updates_placeholders_and_unloads() {
        let cfg = AppConfig::default();
        let drivers = vec![DriverRow {
            file_name: "old.sys".into(),
            base_address: 0xFFFF_F800_1000,
            ..Default::default()
        }];
        let ranges = vec![DriverRange {
            base: 0xFFFF_F800_1000,
            end: 0xFFFF_F800_5000,
            driver_idx: 0,
        }];
        let cpus = vec![CpuRow {
            cpu_index: 0,
            monitored: true,
            ..Default::default()
        }];

        let mut agg = MetricsAggregator::new(
            cfg,
            BackendKind::UserModeEtwAndProbe,
            true,
            SystemInfo::default(),
            CpuSpeedCheck::default(),
            drivers,
            ranges,
            Vec::new(),
            cpus,
            HashMap::new(),
        );

        // Outliers must be discarded, not counted as 0.0 us
        agg.ingest_batch(
            &[
                RawKernelEvent::Dpc {
                    cpu_index: 0,
                    routine_addr: 0xFFFF_F800_2000,
                    duration_us: f64::NAN,
                },
                RawKernelEvent::Dpc {
                    cpu_index: 0,
                    routine_addr: 0xFFFF_F800_2000,
                    duration_us: 20_000_000.0,
                },
                RawKernelEvent::HardPagefault {
                    cpu_index: 0,
                    process_id: Some(777),
                    thread_id: 888,
                    virtual_addr: 0x1000,
                    duration_us: 500.0,
                    byte_count: 4096,
                },
                // ProcessStart arrives after HPF placeholder ("PID 777")
                RawKernelEvent::ProcessStart {
                    process_id: 777,
                    image_name: "synth.exe".into(),
                },
                // Unload old.sys and load new.sys at the same address
                RawKernelEvent::KernelImageUnload {
                    base_address: 0xFFFF_F800_1000,
                },
                RawKernelEvent::KernelImageLoad {
                    base_address: 0xFFFF_F800_1000,
                    image_size: 0x4000,
                    file_path: r"\SystemRoot\System32\drivers\new.sys".into(),
                },
                RawKernelEvent::Dpc {
                    cpu_index: 0,
                    routine_addr: 0xFFFF_F800_2000,
                    duration_us: 300.0,
                },
            ],
            1.0,
        );

        let snap = agg.publish_snapshot(SessionState::Running, 1.0);
        assert_eq!(snap.total_dpc_count, 1);
        assert_eq!(snap.dpc_buckets.lt_250, 0);
        assert_eq!(snap.highest_dpc_driver, "new.sys");
        assert_eq!(snap.hardest_hit_process, "synth.exe");
    }
}
