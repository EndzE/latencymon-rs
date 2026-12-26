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

    pub fn compile(&self) -> CompiledDisplayFilter {
        CompiledDisplayFilter {
            include_terms: split_terms(&self.include),
            exclude_terms: split_terms(&self.exclude),
        }
    }

    pub fn matches(&self, haystack: &str) -> bool {
        self.compile().matches(haystack)
    }
}

/// Pre-parsed inclusion/exclusion filter avoiding repeated allocations when scanning large tables.
#[derive(Debug, Clone, Default)]
pub struct CompiledDisplayFilter {
    include_terms: Vec<String>,
    exclude_terms: Vec<String>,
}

impl CompiledDisplayFilter {
    pub fn is_active(&self) -> bool {
        !self.include_terms.is_empty() || !self.exclude_terms.is_empty()
    }

    /// Matches against any number of field slices without allocating a concatenated string.
    pub fn matches_fields(&self, fields: &[&str], quick_query_lower: &str) -> bool {
        if !self.include_terms.is_empty()
            && !self
                .include_terms
                .iter()
                .any(|term| fields.iter().any(|f| contains_ascii_ci(f, term)))
        {
            return false;
        }

        if self
            .exclude_terms
            .iter()
            .any(|term| fields.iter().any(|f| contains_ascii_ci(f, term)))
        {
            return false;
        }

        quick_query_lower.is_empty()
            || fields
                .iter()
                .any(|f| contains_ascii_ci(f, quick_query_lower))
    }

    pub fn matches(&self, haystack: &str) -> bool {
        self.matches_fields(&[haystack], "")
    }
}

fn contains_ascii_ci(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len())
        .any(|w| w.iter().zip(n).all(|(a, b)| a.to_ascii_lowercase() == *b))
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
