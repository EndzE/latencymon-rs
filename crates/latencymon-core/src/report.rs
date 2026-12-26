use crate::metrics::{CpuRow, DriverRow, LatencyBuckets, MonitorEvent, ProcessRow, SessionSnapshot};
use anyhow::Result;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

pub fn format_duration_hms(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

fn write_buckets(out: &mut String, title: &str, buckets: &LatencyBuckets) {
    let _ = writeln!(out, "{title}:");
    let _ = writeln!(out, "  < 250 µs:          {}", buckets.lt_250);
    let _ = writeln!(out, "  250 - 500 µs:      {}", buckets.b_250_500);
    let _ = writeln!(out, "  500 - 1000 µs:     {}", buckets.b_500_1000);
    let _ = writeln!(out, "  1000 - 2000 µs:    {}", buckets.b_1000_2000);
    let _ = writeln!(out, "  2000 - 4000 µs:    {}", buckets.b_2000_4000);
    let _ = writeln!(out, "  > 4000 µs:         {}", buckets.gt_4000);
}

/// Renders the full LatencyMon-parity plain-text diagnostic report shown in the Stats tab
/// and used for Copy Report Text / TXT export.
pub fn render_stats_report(snap: &SessionSnapshot) -> String {
    let mut out = String::with_capacity(4096);

    let _ = writeln!(out, "================================================================================");
    let _ = writeln!(out, "LatencyMon-RS Diagnostic Report");
    let _ = writeln!(out, "Backend: {} | State: {} | Duration: {}", snap.backend.label(), snap.state.label(), format_duration_hms(snap.elapsed_secs));
    let _ = writeln!(out, "================================================================================\n");

    let _ = writeln!(out, "CONCLUSION");
    let _ = writeln!(out, "--------------------------------------------------------------------------------");
    let _ = writeln!(out, "{}", snap.conclusion.headline);
    let _ = writeln!(out, "{}", snap.conclusion.detail);
    for rec in &snap.conclusion.recommendations {
        let _ = writeln!(out, "  * {rec}");
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "SYSTEM INFORMATION");
    let _ = writeln!(out, "--------------------------------------------------------------------------------");
    let si = &snap.system_info;
    let _ = writeln!(out, "Computer name:                 {}", non_empty(&si.computer_name));
    let _ = writeln!(out, "OS version:                    {} ({})", non_empty(&si.os_name), non_empty(&si.os_version));
    let _ = writeln!(out, "Hardware:                      {} {}", non_empty(&si.hardware_vendor), si.hardware_model);
    let _ = writeln!(out, "BIOS:                          {}", non_empty(&si.bios_version));
    let _ = writeln!(out, "CPU:                           {}", non_empty(&si.cpu_model));
    let _ = writeln!(out, "Physical / Logical CPUs:       {} / {}", si.physical_cores, si.logical_cpus);
    let _ = writeln!(out, "Total Physical RAM:            {} MB", si.total_ram_mb);
    let _ = writeln!(out, "Active Power Plan:             {}", non_empty(&si.active_power_plan));
    if let Some(tr) = si.timer_resolution_us {
        let _ = writeln!(out, "System Timer Resolution:       {:.3} ms ({:.1} µs)", tr / 1000.0, tr);
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "CPU SPEED");
    let _ = writeln!(out, "--------------------------------------------------------------------------------");
    let _ = writeln!(out, "Reported CPU speed (nominal):  {} MHz", snap.cpu_speed.reported_mhz);
    match snap.cpu_speed.measured_mhz {
        Some(m) => {
            let _ = writeln!(out, "Measured CPU speed:            {} MHz", m);
        }
        None => {
            let _ = writeln!(out, "Measured CPU speed:            Not yet measured");
        }
    }
    if snap.cpu_speed.throttling_suspected {
        let _ = writeln!(out, "Note: Measured speed is notably below reported nominal speed; CPU throttling or power saving may affect execution times.");
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "MEASURED {}", snap.measuring_method.short_metric_name().to_uppercase());
    let _ = writeln!(out, "--------------------------------------------------------------------------------");
    let _ = writeln!(out, "Highest measured latency (µs):         {:.2}", snap.highest_latency_us);
    let _ = writeln!(out, "Average measured latency (µs):         {:.2}", snap.avg_latency_us);
    let _ = writeln!(out, "Windowed P95 / P99 latency (µs):       {:.2} / {:.2}", snap.windowed_percentiles.p95_us, snap.windowed_percentiles.p99_us);
    let _ = writeln!(out, "Total probe samples:                   {}", snap.latency_sample_count);
    write_buckets(&mut out, "Latency distribution", &snap.latency_buckets);
    let _ = writeln!(out);

    let _ = writeln!(out, "REPORTED ISRs");
    let _ = writeln!(out, "--------------------------------------------------------------------------------");
    let _ = writeln!(out, "Highest ISR routine execution time (µs): {:.2}", snap.highest_isr_us);
    let _ = writeln!(out, "Driver with highest ISR execution time:  {} ({})", non_empty(&snap.highest_isr_driver), non_empty(&snap.highest_isr_desc));
    let _ = writeln!(out, "Total ISR count:                         {}", snap.total_isr_count);
    let _ = writeln!(out, "Total time spent in ISRs (ms):           {:.3}", snap.total_isr_us / 1000.0);
    write_buckets(&mut out, "ISR execution distribution", &snap.isr_buckets);
    let _ = writeln!(out);

    let _ = writeln!(out, "REPORTED DPCs");
    let _ = writeln!(out, "--------------------------------------------------------------------------------");
    let _ = writeln!(out, "Highest DPC routine execution time (µs): {:.2}", snap.highest_dpc_us);
    let _ = writeln!(out, "Driver with highest DPC execution time:  {} ({})", non_empty(&snap.highest_dpc_driver), non_empty(&snap.highest_dpc_desc));
    let _ = writeln!(out, "Total DPC count:                         {}", snap.total_dpc_count);
    let _ = writeln!(out, "Total time spent in DPCs (ms):           {:.3}", snap.total_dpc_us / 1000.0);
    write_buckets(&mut out, "DPC execution distribution", &snap.dpc_buckets);
    let _ = writeln!(out);

    let _ = writeln!(out, "REPORTED HARD PAGEFAULTS");
    let _ = writeln!(out, "--------------------------------------------------------------------------------");
    let _ = writeln!(
        out,
        "Highest hard pagefault resolution (µs):  {:.2} ({})",
        snap.highest_hpf_us,
        non_empty(&snap.highest_hpf_process)
    );
    let _ = writeln!(out, "Total number of hard pagefaults:         {}", snap.total_hard_pagefaults);
    let _ = writeln!(out, "Hardest hit process:                     {} ({} faults)", non_empty(&snap.hardest_hit_process), snap.hardest_hit_process_count);
    let _ = writeln!(out);

    let _ = writeln!(out, "REPORTED SMIs / CPU STALLS");
    let _ = writeln!(out, "--------------------------------------------------------------------------------");
    let _ = writeln!(out, "Not available in user-mode build (requires optional ring-0 kernel driver).");
    let _ = writeln!(out);

    let _ = writeln!(out, "ETW SESSION DIAGNOSTICS");
    let _ = writeln!(out, "--------------------------------------------------------------------------------");
    let _ = writeln!(out, "Events processed:              {}", snap.etw_stats.events_processed);
    let _ = writeln!(out, "Events / buffers lost:         {} / {}", snap.etw_stats.events_lost, snap.etw_stats.buffers_lost);
    let _ = writeln!(out, "ETW buffer config:             {} KB x {}..{} buffers", snap.etw_stats.configured_buffer_size_kb, snap.etw_stats.configured_min_buffers, snap.etw_stats.configured_max_buffers);

    out
}

fn non_empty(s: &str) -> &str {
    if s.trim().is_empty() { "N/A" } else { s }
}

pub fn export_drivers_csv(drivers: &[DriverRow], path: &Path) -> Result<()> {
    let mut wtr = csv::Writer::from_path(path)?;
    wtr.write_record([
        "Driver file",
        "ISR count",
        "DPC count",
        "Highest execution (ms)",
        "Total execution (ms)",
        "Highest ISR (us)",
        "Highest DPC (us)",
        "Description",
        "Company",
        "Version",
        "Full path",
    ])?;
    for d in drivers {
        wtr.write_record([
            d.file_name.as_str(),
            &d.isr_count.to_string(),
            &d.dpc_count.to_string(),
            &format!("{:.4}", d.highest_execution_ms()),
            &format!("{:.4}", d.total_execution_ms()),
            &format!("{:.2}", d.highest_isr_us),
            &format!("{:.2}", d.highest_dpc_us),
            d.description.as_str(),
            d.company.as_str(),
            d.version.as_str(),
            d.full_path.as_str(),
        ])?;
    }
    wtr.flush()?;
    Ok(())
}

pub fn export_processes_csv(processes: &[ProcessRow], path: &Path) -> Result<()> {
    let mut wtr = csv::Writer::from_path(path)?;
    wtr.write_record([
        "Process",
        "PID",
        "Hard pagefaults",
        "Highest resolution (us)",
        "Total resolution (ms)",
        "Description",
        "Company",
        "Version",
        "Full path",
    ])?;
    for p in processes {
        wtr.write_record([
            p.image_name.as_str(),
            &p.pid.to_string(),
            &p.hard_pagefaults.to_string(),
            &format!("{:.2}", p.highest_resolution_us),
            &format!("{:.4}", p.total_resolution_ms()),
            p.description.as_str(),
            p.company.as_str(),
            p.version.as_str(),
            p.full_path.as_str(),
        ])?;
    }
    wtr.flush()?;
    Ok(())
}

pub fn export_cpus_csv(cpus: &[CpuRow], path: &Path) -> Result<()> {
    let mut wtr = csv::Writer::from_path(path)?;
    wtr.write_record([
        "CPU",
        "Core Type",
        "Monitored",
        "ISR count",
        "Highest ISR (us)",
        "Total ISR (ms)",
        "DPC count",
        "Highest DPC (us)",
        "Total DPC (ms)",
        "Total execution (ms)",
        "Interrupt %",
    ])?;
    for c in cpus {
        wtr.write_record([
            format!("CPU {}", c.cpu_index).as_str(),
            c.efficiency.badge(),
            if c.monitored { "Yes" } else { "No" },
            c.isr_count.to_string().as_str(),
            format!("{:.2}", c.highest_isr_us).as_str(),
            format!("{:.4}", c.total_isr_us / 1000.0).as_str(),
            c.dpc_count.to_string().as_str(),
            format!("{:.2}", c.highest_dpc_us).as_str(),
            format!("{:.4}", c.total_dpc_us / 1000.0).as_str(),
            format!("{:.4}", c.total_execution_ms()).as_str(),
            format!("{:.2}", c.interrupt_percent).as_str(),
        ])?;
    }
    wtr.flush()?;
    Ok(())
}

pub fn export_monitor_csv(events: &[Arc<MonitorEvent>], path: &Path) -> Result<()> {
    let mut wtr = csv::Writer::from_path(path)?;
    wtr.write_record([
        "Elapsed (s)",
        "Type",
        "CPU",
        "Duration (us)",
        "Driver / Process",
        "Routine / Address",
        "Description",
    ])?;
    for ev in events {
        wtr.write_record([
            &format!("{:.6}", ev.elapsed_secs),
            ev.kind.label(),
            &ev.cpu_index.to_string(),
            &format!("{:.2}", ev.duration_us),
            ev.module_or_process.as_str(),
            &format!("0x{:016X}", ev.routine_or_addr),
            ev.description.as_str(),
        ])?;
    }
    wtr.flush()?;
    Ok(())
}
