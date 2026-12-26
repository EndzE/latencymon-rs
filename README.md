# LatencyMon-RS

[![Release](https://img.shields.io/github/v/release/EndzE/latencymon-rs)](https://github.com/EndzE/latencymon-rs/releases)
[![License](https://img.shields.io/github/license/EndzE/latencymon-rs)](LICENSE)

LatencyMon-RS is a portable Windows tool for diagnosing audio dropouts, gaming microstutters, and system latency spikes. It measures driver interrupt (ISR/DPC) execution times, hard pagefaults, and real-time thread scheduling latency on Windows 10 (1803+) and Windows 11 (x64) without installing a kernel driver.

## Quick Start

**Requirements:** Windows 10 (1803+) or Windows 11 (64-bit) with Administrator privileges (required by Windows for kernel ETW tracing; embedded in the UAC manifest).

1. Download `latencymon-rs.exe` from [Releases](https://github.com/EndzE/latencymon-rs/releases).
2. Place it in any folder (for example, `C:\Tools\LatencyMon-RS\`).
3. Run `latencymon-rs.exe`, accept the UAC prompt, and press **Start** (`Ctrl+M`).

Leave it running while reproducing an audio glitch or frame stutter, then check **Top Offenders** on **Main**, peak execution times on **Drivers**, and per-core load on **CPUs**.

> [!NOTE]
> **No kernel driver required:** LatencyMon-RS never loads a `.sys` driver, so it stays compatible with Secure Boot, HVCI/VBS, and kernel anti-cheats. Ring-0-only diagnostics (`Interrupt to DPC latency`, `SMI & CPU Stall Measurement`, and `In-Depth Latency Tests`) are shown as disabled placeholders.

## Views

| Tab | What it shows |
|---|---|
| **Main** | Real-time suitability verdict, Current / Highest / Average / P95 / P99 latency metrics, a 60-second spike timeline (with hover inspection and Pause/Resume), and a **Top Offenders** summary card. |
| **Stats** | LatencyMon-compatible plain-text diagnostic report (SMBIOS hardware info, CPU speed check, latency histograms, and ISR/DPC/pagefault summaries) with clipboard copy and `.txt` export. |
| **Processes** | Running processes with native icons, PID, hard pagefault counts, resolution times, company, and description, plus search, filtering, sorting, and Explorer/properties context actions. |
| **Drivers** | Loaded kernel modules with ISR/DPC counts, highest and total execution times, company, and file description. |
| **CPUs** | Per-core logical processor heat grid with hybrid `P`/`E` core badges (supporting >64-CPU multi-group systems) and a sortable per-CPU ISR/DPC utilization table. |
| **Monitor** | Optional live event log for individual DPCs, ISRs, and hard pagefaults above configurable microsecond thresholds (off by default to minimize overhead; toggleable mid-session). |

All data tables export to CSV, and `Ctrl+Shift+S` copies a window screenshot (`CF_DIB`) to the clipboard.

## Portable Storage

LatencyMon-RS writes nothing to the Windows Registry or `%APPDATA%`. It creates a `data/` directory next to the executable only when saving settings, exports, or logs:

```text
LatencyMon-RS/
├── latencymon-rs.exe
└── data/
    ├── config.toml            # Saved UI, ETW, CPU, and monitor settings
    ├── exports/               # Exported .txt reports and .csv tables
    └── logs/latencymon-rs.log # Created only when RUST_LOG is set
```

## Reference

<details>
<summary>Keyboard shortcuts</summary>

| Shortcut | Action |
|---|---|
| `Ctrl+M` | Start monitoring |
| `Ctrl+S` | Stop monitoring |
| `Ctrl+,` | Open Options |
| `Ctrl+Shift+C` | Copy full diagnostic report text to clipboard |
| `Ctrl+Shift+S` | Copy window screenshot (`CF_DIB`) to clipboard |
| `F1` | Open Help & Metrics Guide |
| `Esc` | Close active modal or menu |

</details>

<details>
<summary>Configuration & options (<code>data/config.toml</code>)</summary>

All settings can be edited in **Options** (`Ctrl+,`) or directly in `data/config.toml`:

- **`[appearance]`**: `theme` (`"dark"` default, `"sapphire"`, `"light"`, `"system"`), `ui_scale_percent` (`100`, range `60`–`150`), `show_grid_lines` (`true`), `stay_on_top` (`false`), window geometry.
- **`[general]`**: `measuring_method` (`"interrupt_to_user_process"` default, `"kernel_timer"`, `"none"`), `measuring_mode` (`"run_once_anywhere"` default, `"run_on_each_cpu_strict"`), `measuring_interval_ms` (`10`), `auto_sort_drivers` (`true`), `auto_sort_processes` (`true`), `auto_start_analysis` (`false`), `auto_start_live_timeline` (`true`), `stop_on_lost_buffers` (`true`), `perform_cpu_speed_check` (`true`).
- **`[etw]`**: `buffer_size_kb` (`32`), `min_buffers` (`16`), `max_buffers` (`64`), `max_file_size_mb` (`32`). When the scheduler probe is active, LatencyMon-RS raises the runtime floor to 64 KB buffers (32 min / 128 max) to prevent dropped events.
- **`[cpus]`**: `excluded_cpus` (`[]` default, monitoring all logical CPUs).
- **`[monitor]`**: `enabled` (`false`), `record_dpcs` (`true`), `min_dpc_us` (`100`), `record_isrs` (`false`), `min_isr_us` (`100`), `record_hard_pagefaults` (`true`), `max_events` (`100000`).

</details>

<details>
<summary>How it works</summary>

1. **Private System ETW session (`latencymon-etw`):** Starts an in-memory real-time `EVENT_TRACE_SYSTEM_LOGGER_MODE` session (`LatencyMonRsKernelSession`) with raw QPC timestamps (`PROCESS_TRACE_MODE_RAW_TIMESTAMP`). Enables `SystemInterruptProvider`, `SystemMemoryProvider`, `SystemProcessProvider`, and `SystemSchedulerProvider` via `EnableTraceEx2`.
2. **MMCSS Pro Audio probe (`latencymon-probe`):** Runs a worker thread registered with Windows MMCSS `"Pro Audio"` (`AVRT_PRIORITY_CRITICAL`) waking on a high-resolution waitable timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`). The ETW consumer pairs `ReadyThread` -> `CSwitch` strictly on that thread's TID to measure unquantized scheduling dispatch latency.
3. **Lock-free aggregation (`latencymon-core` + `latencymon-ui`):** Kernel events resolve against an `O(log N)` module address table and publish immutable `ArcSwap` snapshots at 4 Hz to the GPUI interface.

</details>

<details>
<summary>Building from source</summary>

Requires the Rust toolchain (edition 2024) on Windows 10/11 x64 with MSVC build tools.

```powershell
# Run workspace tests (no UAC prompt)
cargo test --workspace --no-default-features --features no-uac-manifest

# Build the portable release binary (embeds requireAdministrator UAC manifest)
cargo build --release --bin latencymon-rs
```

The compiled binary is written to `target\release\latencymon-rs.exe`. For non-elevated UI development without triggering UAC, build with `--no-default-features --features no-uac-manifest`.

</details>

## License

MIT. See [LICENSE](LICENSE).
