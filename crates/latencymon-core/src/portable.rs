use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// Manages the strictly portable directory layout adjacent to `latencymon-rs.exe`:
///
/// ```text
/// <exe_dir>/
/// ├── latencymon-rs.exe
/// └── data/
///     ├── config.toml
///     ├── logs/
///     └── exports/
/// ```
///
/// Never writes to Windows Registry or `%APPDATA%`. Directories are created lazily on first write.
#[derive(Debug, Clone)]
pub struct PortablePaths {
    exe_dir: PathBuf,
    data_dir: PathBuf,
}

impl PortablePaths {
    /// Discover the portable root from the running executable's directory.
    pub fn discover() -> Result<Self> {
        let exe = std::env::current_exe().context("failed to determine current executable path")?;
        let exe_dir = exe
            .parent()
            .map(Path::to_path_buf)
            .context("executable path has no parent directory")?;
        Ok(Self::from_exe_dir(exe_dir))
    }

    /// Construct portable paths rooted at a specific directory (useful for tests).
    pub fn from_exe_dir(exe_dir: PathBuf) -> Self {
        let data_dir = exe_dir.join("data");
        Self { exe_dir, data_dir }
    }

    pub fn exe_dir(&self) -> &Path {
        &self.exe_dir
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn config_file(&self) -> PathBuf {
        self.data_dir.join("config.toml")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    pub fn exports_dir(&self) -> PathBuf {
        self.data_dir.join("exports")
    }

    pub fn ensure_data_dir(&self) -> Result<&Path> {
        std::fs::create_dir_all(&self.data_dir)
            .with_context(|| format!("failed to create portable data dir: {}", self.data_dir.display()))?;
        Ok(&self.data_dir)
    }

    pub fn ensure_logs_dir(&self) -> Result<PathBuf> {
        let dir = self.logs_dir();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create logs dir: {}", dir.display()))?;
        Ok(dir)
    }

    pub fn ensure_exports_dir(&self) -> Result<PathBuf> {
        let dir = self.exports_dir();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create exports dir: {}", dir.display()))?;
        Ok(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_strict_single_data_directory() {
        let root = PathBuf::from(r"C:\Portable\LatencyMonRS");
        let paths = PortablePaths::from_exe_dir(root.clone());
        assert_eq!(paths.exe_dir(), root.as_path());
        assert_eq!(paths.data_dir(), root.join("data"));
        assert_eq!(paths.config_file(), root.join("data").join("config.toml"));
        assert_eq!(paths.logs_dir(), root.join("data").join("logs"));
        assert_eq!(paths.exports_dir(), root.join("data").join("exports"));
    }
}
