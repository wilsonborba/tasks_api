//! Shared helper functions used across layers.

use uuid::Uuid;

/// Normalize escaped slashes sometimes present in environment configuration strings.
pub fn normalize_url(raw: &str) -> String {
    raw.trim().replace("\\/", "/")
}

/// Normalize a UUID string into its canonical hyphenated lowercase representation.
/// Non-UUID legacy identifiers are returned trimmed and lowercased.
pub fn normalize_uuid_canonical(raw: &str) -> String {
    let trimmed = raw.trim();
    match Uuid::parse_str(trimmed) {
        Ok(parsed) => parsed.hyphenated().to_string(),
        Err(_) => trimmed.to_ascii_lowercase(),
    }
}

/// Compare two user/owner UUID strings ignoring hyphens and ASCII case.
pub fn uuids_match(left: &str, right: &str) -> bool {
    let l = left.trim();
    let r = right.trim();
    if let (Ok(lu), Ok(ru)) = (Uuid::parse_str(l), Uuid::parse_str(r)) {
        return lu == ru;
    }
    let l_stripped: String = l.chars().filter(|c| *c != '-').collect();
    let r_stripped: String = r.chars().filter(|c| *c != '-').collect();
    l_stripped.eq_ignore_ascii_case(&r_stripped)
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

    #[test]
    fn normalizes_and_matches_hyphenated_and_unhyphenated_uuids() {
        let unhyphenated = "11111111111141118111111111111111";
        let uppercase = "11111111-1111-4111-8111-111111111111".to_uppercase();
        let canonical = "11111111-1111-4111-8111-111111111111";
        assert_eq!(normalize_uuid_canonical(unhyphenated), canonical);
        assert_eq!(normalize_uuid_canonical(&uppercase), canonical);
        assert!(uuids_match(unhyphenated, canonical));
        assert!(uuids_match(&uppercase, unhyphenated));
        assert!(!uuids_match(
            unhyphenated,
            "22222222-2222-4222-8222-222222222222"
        ));
    }
}
