use serde::{Deserialize, Serialize};

/// Inclusion / exclusion substring filter matching LatencyMon's Edit Display Filter dialog.
/// Supports comma- or semicolon-separated terms (case-insensitive).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DisplayFilter {
    pub include: String,
    pub exclude: String,
}

impl DisplayFilter {
    pub fn is_active(&self) -> bool {
        !self.include.trim().is_empty() || !self.exclude.trim().is_empty()
    }

    pub fn clear(&mut self) {
        self.include.clear();
        self.exclude.clear();
    }

    pub fn matches(&self, haystack: &str) -> bool {
        let lower = haystack.to_ascii_lowercase();

        let include_terms: Vec<String> = split_terms(&self.include);
        if !include_terms.is_empty() && !include_terms.iter().any(|t| lower.contains(t.as_str())) {
            return false;
        }

        let exclude_terms: Vec<String> = split_terms(&self.exclude);
        if exclude_terms.iter().any(|t| lower.contains(t.as_str())) {
            return false;
        }

        true
    }
}

fn split_terms(raw: &str) -> Vec<String> {
    raw.split([',', ';'])
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_include_and_exclude_case_insensitive() {
        let f = DisplayFilter {
            include: "nvlddmkm, dxgkrnl".into(),
            exclude: "audio".into(),
        };
        assert!(f.matches("nvlddmkm.sys NVIDIA Display Driver"));
        assert!(f.matches("DXGKRNL.SYS DirectX Graphics"));
        assert!(!f.matches("nvlddmkm.sys Audio Bridge"));
        assert!(!f.matches("ndis.sys Network Driver"));
    }
}
