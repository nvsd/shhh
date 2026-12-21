//! Times as the design writes them: `now`, `3m`, `2h`, `1d`, then a date in the list; a clock
//! time on messages; "Today", "Yesterday" or a full date on day dividers.

use chrono::{DateTime, Datelike, Local, TimeZone};

fn local(at: u64) -> DateTime<Local> {
    Local.timestamp_opt(at as i64, 0).single().unwrap_or_else(Local::now)
}

/// The list's age label. Same format everywhere: now, 3m, 2h, 1d up to a week, then "Dec 11".
pub fn age(at: u64, now: u64) -> String {
    let secs = now.saturating_sub(at);
    match secs {
        0..60 => "now".into(),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        86_400..604_800 => format!("{}d", secs / 86_400),
        _ => local(at).format("%b %-d").to_string(),
    }
}

/// "2:14 PM".
pub fn clock(at: u64) -> String {
    local(at).format("%-I:%M %p").to_string()
}

/// "Mon" within the week, else "Dec 11": the collapsed email line's stamp.
pub fn short_day(at: u64, now: u64) -> String {
    if now.saturating_sub(at) < 86_400 && local(at).day() == local(now).day() {
        clock(at)
    } else if now.saturating_sub(at) < 6 * 86_400 {
        local(at).format("%a").to_string()
    } else {
        local(at).format("%b %-d").to_string()
    }
}

/// The calendar day of a timestamp, for grouping messages under day dividers.
pub fn day_key(at: u64) -> i32 {
    local(at).num_days_from_ce()
}

/// "Today", "Yesterday", "Tuesday", or "Tuesday, December 15".
pub fn day_label(at: u64, now: u64) -> String {
    let (d, n) = (day_key(at), day_key(now));
    match n - d {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => local(at).format("%A").to_string(),
        _ => local(at).format("%A, %B %-d").to_string(),
    }
}

/// A time to put something off until.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Later {
    pub label: &'static str,
    /// In Unix seconds.
    pub until: u64,
}

/// The times Later offers, soonest first: in an hour, this evening while that is still ahead,
/// tomorrow morning, and Monday morning unless that is tomorrow.
pub fn later_choices(now: u64) -> Vec<Later> {
    let today = local(now).date_naive();
    let at = |days: u64, hour: u32| {
        let day = today.checked_add_days(chrono::Days::new(days))?;
        let when = Local.from_local_datetime(&day.and_hms_opt(hour, 0, 0)?).earliest()?;
        Some(when.timestamp() as u64)
    };
    let hour = now + 3_600;
    let to_monday = 7 - u64::from(today.weekday().num_days_from_monday());
    let mut out = vec![Later { label: "1 hour", until: hour }];
    out.extend(at(0, 18).filter(|t| *t > hour).map(|until| Later { label: "This evening", until }));
    out.extend(at(1, 8).map(|until| Later { label: "Tomorrow", until }));
    if to_monday > 1 {
        out.extend(at(to_monday, 8).map(|until| Later { label: "Monday", until }));
    }
    out
}

/// "212 KB", "1.8 MB".
pub fn size(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    } else {
        format!("{} KB", (bytes / 1_000).max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages() {
        assert_eq!(age(100, 100), "now");
        assert_eq!(age(0, 180), "3m");
        assert_eq!(age(0, 2 * 3_600), "2h");
        assert_eq!(age(0, 86_400), "1d");
        assert_eq!(size(212_000), "212 KB");
        assert_eq!(size(1_800_000), "1.8 MB");
    }
}
