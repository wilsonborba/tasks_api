//! Shared helper functions used across layers.

/// Normalize escaped slashes sometimes present in environment configuration strings.
pub fn normalize_url(raw: &str) -> String {
    raw.trim().replace("\\/", "/")
}

/// Validate that a timestamp string is RFC 3339 with an explicit ICT (`+07:00`) offset.
pub fn is_ict_rfc3339(ts: &str) -> bool {
    ts.ends_with("+07:00") && chrono::DateTime::parse_from_rfc3339(ts).is_ok()
}

/// Return true if text contains common Unicode emoji blocks prohibited by Rule 30.
pub fn contains_emoji(text: &str) -> bool {
    text.chars().any(|c| {
        let cp = c as u32;
        (0x1F300..=0x1FAFF).contains(&cp) || (0x2600..=0x27BF).contains(&cp) || cp == 0xFE0F
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ict_timestamps_and_emoji_guard() {
        assert!(is_ict_rfc3339("2026-12-26T14:45:00+07:00"));
        assert!(!is_ict_rfc3339("2026-12-26T07:45:00Z"));
        assert!(!is_ict_rfc3339("not-a-timestamp"));
        assert!(!contains_emoji("Tasks backend version retrieved."));
        assert!(contains_emoji("ok \u{1F680}"));
    }
}
