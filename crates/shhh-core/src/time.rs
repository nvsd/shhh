use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Compact age label for the sidebar and message stamps: `now`, `5m`, `3h`, `2d`, `6w`.
pub fn relative_label(at: u64, now: u64) -> String {
    let secs = now.saturating_sub(at);
    match secs {
        0..60 => "now".into(),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        86_400..604_800 => format!("{}d", secs / 86_400),
        _ => format!("{}w", secs / 604_800),
    }
}

#[cfg(test)]
mod tests {
    use super::relative_label;

    #[test]
    fn labels() {
        assert_eq!(relative_label(100, 100), "now");
        assert_eq!(relative_label(0, 300), "5m");
        assert_eq!(relative_label(0, 3 * 3_600), "3h");
        assert_eq!(relative_label(0, 2 * 86_400), "2d");
        assert_eq!(relative_label(0, 15 * 86_400), "2w");
        assert_eq!(relative_label(500, 100), "now");
    }
}
