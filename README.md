# LatencyMon-RS

> Clean-room, portable Windows real-time DPC/ISR, hard pagefault, and scheduling latency analyzer built in Rust + GPUI — zero kernel drivers, Secure Boot / HVCI & anti-cheat friendly, with Dark Mode by default.

[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20x64-blue.svg)](#system-requirements)
[![Backend](https://img.shields.io/badge/Telemetry-Private%20ETW%20%2B%20MMCSS-green.svg)](#how-it-works)
[![Interface](https://img.shields.io/badge/Interface-GPUI%20%28Dark%20Default%29-blueviolet.svg)](#tabs--views)
[![License](https://img.shields.io/badge/License-MIT-lightgrey.svg)](LICENSE)

---

> [!IMPORTANT]
> ### Zero Kernel Driver — Secure Boot, HVCI & Anti-Cheat Safe
> **LatencyMon-RS never installs or loads a ring-0 `.sys` driver.**
>
> Instead, it combines a real-time Windows Private System ETW Logger (`SystemInterrupt`, `SystemMemory`, `SystemProcess`, `SystemScheduler`) with a dedicated MMCSS `"Pro Audio"` (`AVRT_PRIORITY_CRITICAL`) user-mode probe thread to capture exact microsecond ISR, DPC, hard pagefault, and kernel-to-user-process scheduling latencies without conflicting with HVCI, VBS, or kernel anti-cheats.
>
> Ring-0-only diagnostics (`Interrupt to DPC latency`, `SMI / CPU stalls`, and `In-Depth IRQL Tight Loop Tests`) are clearly badged as planned placeholders.

---

## Features

- **Real-Time Kernel Telemetry (ETW):** Streams hardware ISRs (`ISR` / `ISR_MSI`), DPCs (`DPC` / `ThreadedDPC` / `TimerDPC`), hard pagefaults (attributed accurately via `TThreadId`), loaded kernel images, and process/thread lifecycle events at 4 Hz with raw QPC timestamps.
- **Unquantized Scheduling Latency Probe:** Measures true `ReadyThread → CSwitch` dispatch latency for a real-time MMCSS `"Pro Audio"` thread — immune to Windows' `0.5 ms` / `15.625 ms` waitable-timer tick quantization — alongside an optional `Kernel timer latency` mode.
- **Modern GPU-Accelerated Dark UI:** Built on GPUI with **Dark** (default), **Sapphire**, and **Light** themes, a unified custom titlebar with Windows 11 Snap Layouts support, live **60%–150% UI scaling slider**, and always-visible draggable scrollbars on every scrollable panel.
- **Live 60s Spike Timeline & Percentiles:** Interactive GPU-painted timeline plotting Process Latency, DPC spikes, and ISR spikes with hover crosshair inspection, **Pause / Resume** freeze control, **Top Offenders** quick card, and windowed **P95 / P99** stats alongside Current, Highest, and Average.
- **Hybrid P-Core / E-Core Awareness:** Full `GetLogicalProcessorInformationEx` topology detection (supporting multi-group >64 CPU systems) with a real-time per-core heat grid and `P` / `E` efficiency badges.
- **Rich Process & Driver Inspection:** Native 16×16 Windows `.exe` icons, PE version/company/description enrichment (including PPL/SYSTEM `svchost.exe` fallback via `SystemProcessIdInformation`), live search, Display Filter, sortable columns, and instant right-click context menu (`Copy row`, `Open file location in Explorer`, `Inspect file properties`).
- **One-Click Exports & Clipboard Capture:** Exports LatencyMon-compatible plain-text reports, CSV tables for every tab, and native `CF_DIB` window screenshots (`Ctrl+Shift+S`).
- **Strictly Portable Single-EXE Layout:** Zero Windows Registry or `%APPDATA%` writes. Everything lives in a single self-contained `latencymon-rs.exe` and a lazily created adjacent `data/` directory.

---

## System Requirements

| Requirement | Details |
|---|---|
| **Operating System** | Windows 10 (1803+) / Windows 11 (64-bit) |
| **Permissions** | Administrator (embedded UAC manifest; required for Windows Kernel ETW tracing) |
| **Dependencies** | None (single self-contained native Rust executable) |
| **Kernel Driver** | None required (Secure Boot, HVCI, and anti-cheat compatible) |
| **Storage** | Portable — place `latencymon-rs.exe` anywhere; settings/exports stay in `./data/` |

---

## Quick Start

1. Download **`latencymon-rs.exe`** from [Releases](https://github.com/EndzE/latencymon-rs/releases).
2. Place it in any folder (for example, `C:\Tools\LatencyMon-RS\`).
3. Double-click **`latencymon-rs.exe`**, accept the UAC elevation prompt, and click **Start** (`Ctrl+M`).

> [!TIP]
> To diagnose gaming microstutters or audio dropouts, leave LatencyMon-RS running in the background while reproducing the workload, then inspect the **Top Offenders** card on **Main**, peak execution times on **Drivers**, and core saturation on **CPUs**.

---

## Tabs & Views

| Tab | Description |
|---|---|
| **Main** | Real-time suitability verdict banner, Current / Highest / Average / P95 / P99 KPIs, smooth gradient latency bars, interactive 60s **Live Spike Timeline** (with Pause/Resume), and **Top Offenders** quick card. |
| **Stats** | Full LatencyMon-format diagnostic text report (hardware/BIOS SMBIOS info, CPU speed sanity check, latency histograms, ISR/DPC/hard-pagefault summaries) with one-click copy and `.txt` export. |
| **Processes** | Running processes with native 16×16 icons, PID, hard pagefault count, highest/total resolution time, company, and file description. |
| **Drivers** | All loaded kernel modules with ISR/DPC counts, highest/total execution times, company, and description. |
| **CPUs** | Real-time per-core **Logical Processor Heat Grid** with hybrid `P`/`E` core badges + sortable per-CPU ISR/DPC utilization table. |
| **Monitor** | Optional live event log capturing individual DPCs, ISRs, and hard pagefaults exceeding configurable thresholds (off by default to minimize overhead; toggleable live mid-session). |

---

## Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+M` | Start monitoring |
| `Ctrl+S` | Stop monitoring |
| `Ctrl+,` | Open Options |
| `Ctrl+Shift+C` | Copy full diagnostic report text to clipboard |
| `Ctrl+Shift+S` | Copy window screenshot (`CF_DIB`) to clipboard |
| `F1` | Open Help & Metrics Guide |
| `Esc` | Close active modal or menu |

---

## Portable Layout & Configuration

LatencyMon-RS creates a single `data/` folder next to the executable only when needed:

```text
LatencyMon-RS/
├── latencymon-rs.exe
└── data/
    ├── config.toml      # Saved appearance, ETW, CPU, and monitor settings
    ├── exports/         # Exported .txt reports and .csv snapshots
    └── logs/            # Created only when RUST_LOG is explicitly set
```

### Options Overview (`Ctrl+,`)

- **Appearance:** Theme (`Dark`, `Sapphire`, `Light`, `System`), live-preview **UI Scaling** slider (`60%`–`150%`), and table grid lines.
- **General:** Measuring method (`Interrupt to user process latency`, `Kernel timer latency`, `None`), probe mode (`Run once anywhere` / `Run on each CPU (strict)`), auto-sort toggles, auto-start analysis, **Auto-start live spike timeline**, ETW lost-buffer auto-stop, and CPU speed sanity check.
- **ETW:** Configurable Private System Logger buffer size (`KB`), min/max buffer count, and max file size.
- **CPUs:** Per-core monitoring toggles with Select All / Unselect All.
- **Monitor:** Live event recording toggle and independent DPC / ISR microsecond thresholds + hard pagefault recording switch.

---

## How It Works

1. **Private System ETW Session (`latencymon-etw`):** Starts an in-memory real-time `EVENT_TRACE_SYSTEM_LOGGER_MODE` session (`LatencyMonRsKernelSession`) using raw QPC timestamps (`PROCESS_TRACE_MODE_RAW_TIMESTAMP`). Enables `SystemInterruptProvider`, `SystemMemoryProvider`, `SystemProcessProvider`, and `SystemSchedulerProvider` via `EnableTraceEx2`.
2. **MMCSS Pro Audio Probe (`latencymon-probe`):** Runs a minimal worker thread registered under Windows MMCSS `"Pro Audio"` (`AVRT_PRIORITY_CRITICAL`, real-time priority 26) waking periodically on a high-resolution waitable timer. The ETW consumer pairs `ReadyThread` (Opcode 50) → `CSwitch` (Opcode 36) strictly on that thread's TID, discarding unrelated threads in a single `u32` check with zero allocations.
3. **Lock-Free Aggregation (`latencymon-core` + `latencymon-ui`):** Batched kernel events are resolved against an `O(log N)` kernel module address table and published via `ArcSwap` immutable snapshots at 4 Hz to the GPUI render loop.

---

## Building from Source

Requires the **Rust toolchain** (edition 2024) on Windows 10/11 x64 with the MSVC build tools.

```powershell
# Run the full workspace test suite (no UAC prompt needed for tests)
cargo test --workspace --no-default-features --features no-uac-manifest

# Build the single-exe portable release binary (embeds UAC requireAdministrator manifest)
cargo build --release --bin latencymon-rs
```

The compiled executable will be at `target\release\latencymon-rs.exe`.

> [!NOTE]
> For non-elevated UI development without triggering UAC, build with `--no-default-features --features no-uac-manifest`.

---

## License

Distributed under the MIT License. See [`LICENSE`](LICENSE) for details.
