/// Parsed SMBIOS hardware & BIOS fields extracted from raw firmware tables (Type 0, 1, 2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SmbiosInfo {
    pub bios_vendor: String,
    pub bios_version: String,
    pub bios_date: String,
    pub system_manufacturer: String,
    pub system_product: String,
    pub board_manufacturer: String,
    pub board_product: String,
}

impl SmbiosInfo {
    pub fn display_bios(&self) -> String {
        let mut parts = Vec::new();
        if !self.bios_vendor.is_empty() {
            parts.push(self.bios_vendor.as_str());
        }
        if !self.bios_version.is_empty() {
            parts.push(self.bios_version.as_str());
        }
        let base = parts.join(" ");
        if !self.bios_date.is_empty() {
            if base.is_empty() {
                self.bios_date.clone()
            } else {
                format!("{base} ({})", self.bios_date)
            }
        } else {
            base
        }
    }

    pub fn display_vendor_and_model(&self) -> (String, String) {
        let vendor = pick_meaningful(&self.board_manufacturer, &self.system_manufacturer);
        let model = pick_meaningful(&self.board_product, &self.system_product);
        (vendor, model)
    }
}

fn pick_meaningful(primary: &str, fallback: &str) -> String {
    let is_placeholder = |s: &str| {
        let low = s.trim().to_ascii_lowercase();
        low.is_empty()
            || low.contains("to be filled")
            || low.contains("default string")
            || low == "system manufacturer"
            || low == "system product name"
            || low == "none"
    };
    if !is_placeholder(primary) {
        primary.trim().to_string()
    } else if !is_placeholder(fallback) {
        fallback.trim().to_string()
    } else if !primary.trim().is_empty() {
        primary.trim().to_string()
    } else {
        fallback.trim().to_string()
    }
}

/// Queries raw SMBIOS firmware table via `GetSystemFirmwareTable('RSMB', 0, ...)` without WMI/COM.
pub fn query_smbios_info() -> SmbiosInfo {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{
            FIRMWARE_TABLE_PROVIDER, GetSystemFirmwareTable,
        };
        const RSMB: FIRMWARE_TABLE_PROVIDER = FIRMWARE_TABLE_PROVIDER(0x5253_4D42);

        unsafe {
            let needed = GetSystemFirmwareTable(RSMB, 0, None);
            if needed <= 8 {
                return SmbiosInfo::default();
            }
            let mut buf = vec![0u8; needed as usize];
            let written = GetSystemFirmwareTable(RSMB, 0, Some(&mut buf));
            if written <= 8 || (written as usize) > buf.len() {
                return SmbiosInfo::default();
            }
            // RawSMBIOSData header is 8 bytes: Used20CallingMethod(1), Major(1), Minor(1), DmiRevision(1), Length(4)
            let table_len = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
            let start = 8usize;
            let end = (start + table_len).min(written as usize);
            parse_smbios_tables(&buf[start..end])
        }
    }
    #[cfg(not(windows))]
    {
        SmbiosInfo::default()
    }
}

/// Parses concatenated SMBIOS structures from raw table bytes. Bounds-safe on malformed tables.
pub fn parse_smbios_tables(data: &[u8]) -> SmbiosInfo {
    let mut info = SmbiosInfo::default();
    let mut pos = 0usize;

    while pos + 4 <= data.len() {
        let rec_type = data[pos];
        let rec_len = data[pos + 1] as usize;
        if rec_len < 4 || pos + rec_len > data.len() {
            break;
        }
        let formatted = &data[pos..pos + rec_len];

        // Locate string-set terminator (double NUL: 0x00 0x00)
        let mut strings: Vec<&str> = Vec::new();
        let mut cursor = pos + rec_len;
        if cursor + 2 <= data.len() && data[cursor] == 0 && data[cursor + 1] == 0 {
            cursor += 2;
        } else {
            while cursor < data.len() {
                let start = cursor;
                while cursor < data.len() && data[cursor] != 0 {
                    cursor += 1;
                }
                if cursor > start {
                    if let Ok(s) = std::str::from_utf8(&data[start..cursor]) {
                        strings.push(s.trim());
                    } else {
                        strings.push("");
                    }
                }
                // Consume terminating NUL of this string
                if cursor < data.len() {
                    cursor += 1;
                }
                // Check for second NUL ending the string section
                if cursor < data.len() && data[cursor] == 0 {
                    cursor += 1;
                    break;
                }
            }
        }

        let get_str = |offset: usize| -> String {
            formatted
                .get(offset)
                .copied()
                .and_then(|idx| {
                    if idx == 0 {
                        None
                    } else {
                        strings.get((idx - 1) as usize).copied()
                    }
                })
                .unwrap_or("")
                .to_string()
        };

        match rec_type {
            0 => {
                // Type 0: BIOS Information
                if info.bios_vendor.is_empty() {
                    info.bios_vendor = get_str(4);
                    info.bios_version = get_str(5);
                    info.bios_date = get_str(8);
                }
            }
            1 => {
                // Type 1: System Information
                if info.system_manufacturer.is_empty() {
                    info.system_manufacturer = get_str(4);
                    info.system_product = get_str(5);
                }
            }
            2 => {
                // Type 2: Baseboard Information
                if info.board_manufacturer.is_empty() {
                    info.board_manufacturer = get_str(4);
                    info.board_product = get_str(5);
                }
            }
            127 => break, // End-of-table
            _ => {}
        }

        if cursor <= pos {
            break;
        }
        pos = cursor;
    }

    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_type0_type1_type2_smbios_structures() {
        let mut raw = Vec::new();
        // Type 0 (BIOS), len=9: vendor=1, version=2, release_date=3
        raw.extend_from_slice(&[0, 9, 0, 0, 1, 2, 0, 0, 3]);
        raw.extend_from_slice(b"American Megatrends\0F20\x0008/15/2026\0\0");
        // Type 1 (System), len=6: manufacturer=1, product=2
        raw.extend_from_slice(&[1, 6, 1, 0, 1, 2]);
        raw.extend_from_slice(b"Default string\0Default string\0\0");
        // Type 2 (Baseboard), len=6: manufacturer=1, product=2
        raw.extend_from_slice(&[2, 6, 2, 0, 1, 2]);
        raw.extend_from_slice(b"ASUSTeK COMPUTER INC.\0ROG STRIX X870E-E\0\0");
        // Type 127 (End)
        raw.extend_from_slice(&[127, 4, 3, 0, 0, 0]);

        let parsed = parse_smbios_tables(&raw);
        assert_eq!(parsed.display_bios(), "American Megatrends F20 (08/15/2026)");
        assert_eq!(
            parsed.display_vendor_and_model(),
            ("ASUSTeK COMPUTER INC.".into(), "ROG STRIX X870E-E".into())
        );
    }

    #[test]
    fn handles_truncated_smbios_safely() {
        let parsed = parse_smbios_tables(&[0, 20, 1, 2]);
        assert_eq!(parsed, SmbiosInfo::default());
    }
}
