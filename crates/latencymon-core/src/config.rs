use crate::filter::DisplayFilter;
use crate::portable::PortablePaths;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const SUPPORTED_SCALES: &[u16] = &[60, 70, 75, 80, 90, 100, 125, 150];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeKind {
    #[default]
    Dark,
    Sapphire,
    Light,
    System,
}

impl ThemeKind {
    pub const ALL: &'static [ThemeKind] = &[
        ThemeKind::Dark,
        ThemeKind::Sapphire,
        ThemeKind::Light,
        ThemeKind::System,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark (Default)",
            Self::Sapphire => "Sapphire",
            Self::Light => "Light (Windows Standard)",
            Self::System => "System",
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            Self::Dark => Self::Sapphire,
            Self::Sapphire => Self::Light,
            Self::Light => Self::Dark,
            Self::System => Self::Dark,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MeasuringMethod {
    None,
    /// Ring-0 kernel driver placeholder (out of scope for now).
    InterruptToDpc,
    #[default]
    InterruptToUserProcess,
    KernelTimer,
}

impl MeasuringMethod {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None (ETW only)",
            Self::InterruptToDpc => "Interrupt to DPC latency",
            Self::InterruptToUserProcess => "Interrupt to user process latency",
            Self::KernelTimer => "Kernel timer latency",
        }
    }

    pub fn requires_kernel_driver(self) -> bool {
        matches!(self, Self::InterruptToDpc)
    }

    pub fn short_metric_name(self) -> &'static str {
        match self {
            Self::None => "Active latency probe disabled",
            Self::InterruptToDpc => "Interrupt to DPC latency (Requires Kernel Driver)",
            Self::InterruptToUserProcess => "Interrupt to user process latency",
            Self::KernelTimer => "Kernel timer latency",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MeasuringMode {
    #[default]
    RunOnceAnywhere,
    RunOnEachCpuStrict,
}

impl MeasuringMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::RunOnceAnywhere => "Run once anywhere",
            Self::RunOnEachCpuStrict => "Run on each CPU (strict)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme: ThemeKind,
    pub ui_scale_percent: u16,
    pub show_grid_lines: bool,
    pub stay_on_top: bool,
    pub window_width: f32,
    pub window_height: f32,
    pub window_maximized: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: ThemeKind::Dark,
            ui_scale_percent: 100,
            show_grid_lines: true,
            stay_on_top: false,
            window_width: 1220.0,
            window_height: 780.0,
            window_maximized: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub measuring_method: MeasuringMethod,
    pub retrieve_info_at_startup: bool,
    pub retrieve_dpc_isr_info: bool,
    pub auto_sort_drivers: bool,
    pub auto_sort_processes: bool,
    pub auto_start_analysis: bool,
    pub auto_start_live_timeline: bool,
    /// Ring-0 placeholder (requires kernel driver).
    pub measure_smis_and_stalls: bool,
    pub stop_on_lost_buffers: bool,
    pub perform_cpu_speed_check: bool,
    pub measuring_interval_ms: u32,
    pub measuring_mode: MeasuringMode,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            measuring_method: MeasuringMethod::InterruptToUserProcess,
            retrieve_info_at_startup: true,
            retrieve_dpc_isr_info: true,
            auto_sort_drivers: true,
            auto_sort_processes: true,
            auto_start_analysis: false,
            auto_start_live_timeline: true,
            measure_smis_and_stalls: false,
            stop_on_lost_buffers: true,
            perform_cpu_speed_check: true,
            measuring_interval_ms: 10,
            measuring_mode: MeasuringMode::RunOnceAnywhere,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EtwConfig {
    pub max_file_size_mb: u32,
    pub min_buffers: u32,
    pub max_buffers: u32,
    pub buffer_size_kb: u32,
}

impl Default for EtwConfig {
    fn default() -> Self {
        Self {
            max_file_size_mb: 32,
            min_buffers: 16,
            max_buffers: 64,
            buffer_size_kb: 32,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CpuSelectionConfig {
    /// Logical CPU indices explicitly excluded from monitoring. Empty means monitor all CPUs.
    pub excluded_cpus: Vec<u32>,
}

impl CpuSelectionConfig {
    pub fn is_monitored(&self, cpu_index: u32) -> bool {
        !self.excluded_cpus.contains(&cpu_index)
    }

    pub fn set_monitored(&mut self, cpu_index: u32, monitored: bool) {
        if monitored {
            self.excluded_cpus.retain(|&c| c != cpu_index);
        } else if !self.excluded_cpus.contains(&cpu_index) {
            self.excluded_cpus.push(cpu_index);
            self.excluded_cpus.sort_unstable();
        }
    }

    pub fn select_all(&mut self) {
        self.excluded_cpus.clear();
    }

    pub fn unselect_all(&mut self, total_cpus: u32) {
        self.excluded_cpus = (0..total_cpus).collect();
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorConfig {
    /// Off by default to avoid hard-pagefault objectivity overhead.
    pub enabled: bool,
    pub record_dpcs: bool,
    pub min_dpc_us: u64,
    pub record_isrs: bool,
    pub min_isr_us: u64,
    pub record_hard_pagefaults: bool,
    pub max_events: usize,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            record_dpcs: true,
            min_dpc_us: 100,
            record_isrs: false,
            min_isr_us: 100,
            record_hard_pagefaults: true,
            max_events: 100_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppConfig {
    pub appearance: AppearanceConfig,
    pub general: GeneralConfig,
    pub etw: EtwConfig,
    pub cpus: CpuSelectionConfig,
    pub monitor: MonitorConfig,
    pub filter: DisplayFilter,
}

impl AppConfig {
    pub fn load_or_default(paths: &PortablePaths) -> Result<Self> {
        let cfg_path = paths.config_file();
        if !cfg_path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(&cfg_path)
            .with_context(|| format!("failed to read config: {}", cfg_path.display()))?;
        let mut parsed: Self = toml::from_str(&raw)
            .with_context(|| format!("failed to parse TOML config: {}", cfg_path.display()))?;
        parsed.sanitize();
        Ok(parsed)
    }

    pub fn save(&self, paths: &PortablePaths) -> Result<()> {
        paths.ensure_data_dir()?;
        let cfg_path = paths.config_file();
        let tmp_path = cfg_path.with_extension("toml.tmp");
        let serialized = toml::to_string_pretty(self).context("failed to serialize config")?;
        std::fs::write(&tmp_path, serialized)
            .with_context(|| format!("failed to write temp config: {}", tmp_path.display()))?;
        std::fs::rename(&tmp_path, &cfg_path)
            .with_context(|| format!("failed to move temp config to: {}", cfg_path.display()))?;
        Ok(())
    }

    pub fn sanitize(&mut self) {
        self.appearance.ui_scale_percent = self.appearance.ui_scale_percent.clamp(60, 150);
        // Prevent selecting unavailable ring-0 modes until kernel driver is implemented.
        if self.general.measuring_method.requires_kernel_driver() {
            self.general.measuring_method = MeasuringMethod::InterruptToUserProcess;
        }
        self.general.measure_smis_and_stalls = false;
        self.general.measuring_interval_ms = self.general.measuring_interval_ms.clamp(1, 1000);
        self.etw.buffer_size_kb = self.etw.buffer_size_kb.clamp(4, 1024);
        self.etw.min_buffers = self.etw.min_buffers.clamp(2, 512);
        self.etw.max_buffers = self.etw.max_buffers.clamp(self.etw.min_buffers, 1024);
        self.etw.max_file_size_mb = self.etw.max_file_size_mb.clamp(1, 2048);
        self.monitor.max_events = self.monitor.max_events.clamp(1_000, 500_000);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_is_dark_and_monitor_is_off() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.appearance.theme, ThemeKind::Dark);
        assert_eq!(cfg.appearance.ui_scale_percent, 100);
        assert!(cfg.appearance.show_grid_lines);
        assert!(!cfg.monitor.enabled);
        assert_eq!(
            cfg.general.measuring_method,
            MeasuringMethod::InterruptToUserProcess
        );
    }

    #[test]
    fn toml_roundtrip_and_sanitize() {
        let mut cfg = AppConfig::default();
        cfg.appearance.theme = ThemeKind::Sapphire;
        cfg.appearance.ui_scale_percent = 125;
        cfg.etw.min_buffers = 32;
        cfg.etw.max_buffers = 128;
        cfg.cpus.set_monitored(0, false);

        let serialized = toml::to_string_pretty(&cfg).unwrap();
        let mut restored: AppConfig = toml::from_str(&serialized).unwrap();
        restored.sanitize();
        assert_eq!(cfg, restored);
    }
}
