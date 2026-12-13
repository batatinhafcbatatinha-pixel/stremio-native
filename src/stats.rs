//! Watching statistics from the library (hours, titles, months, top titles).

use crate::backend::LibEntry;

const HOUR_MS: f64 = 3_600_000.0;

#[derive(Debug, Default, Clone)]
pub struct Month {
    pub year: i32,
    pub month: u32,
    pub titles: u32,
    pub hours: f64,
}

#[derive(Debug, Default)]
pub struct Stats {
    pub titles: usize,
    pub completed: usize,
    pub hours: f64,
    pub this_year: usize,
    /// (type, titles, hours)
    pub by_type: Vec<(String, usize, f64)>,
    pub months: Vec<Month>,
    pub top: Vec<LibEntry>,
}

/// (year, month 1-12) of a timestamp, in UTC.
fn year_month(secs: i64) -> (i32, u32) {
    let days = secs.div_euclid(86_400);
    // Civil from days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = (yoe + era * 400 + if m <= 2 { 1 } else { 0 }) as i32;
    (y, m)
}

pub fn compute(items: &[LibEntry], now_secs: i64) -> Stats {
    let watched: Vec<&LibEntry> = items.iter().filter(|i| i.watched_ms > 0 || i.finished).collect();
    let mut by_type: Vec<(String, usize, f64)> = Vec::new();
    for item in &watched {
        let kind = if ["movie", "series", "tv"].contains(&item.kind.as_str()) { item.kind.clone() } else { "other".into() };
        let hours = item.watched_ms as f64 / HOUR_MS;
        match by_type.iter_mut().find(|(k, _, _)| *k == kind) {
            Some(entry) => {
                entry.1 += 1;
                entry.2 += hours;
            }
            None => by_type.push((kind, 1, hours)),
        }
    }
    by_type.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    let (year, month) = year_month(now_secs);
    let mut months: Vec<Month> = (0..12)
        .map(|i| {
            let back = 11 - i;
            let total = year * 12 + month as i32 - 1 - back;
            Month { year: total.div_euclid(12), month: (total.rem_euclid(12) + 1) as u32, titles: 0, hours: 0.0 }
        })
        .collect();
    let mut this_year = 0;
    for item in watched.iter().filter(|i| i.last_watched > 0) {
        let (y, m) = year_month(item.last_watched);
        if y == year {
            this_year += 1;
        }
        if let Some(entry) = months.iter_mut().find(|e| e.year == y && e.month == m) {
            entry.titles += 1;
            entry.hours += item.watched_ms as f64 / HOUR_MS;
        }
    }
    let mut top: Vec<LibEntry> = watched.iter().filter(|i| i.watched_ms > 0).map(|i| (*i).clone()).collect();
    top.sort_by(|a, b| b.watched_ms.cmp(&a.watched_ms));
    top.truncate(10);
    Stats {
        titles: watched.len(),
        completed: watched.iter().filter(|i| i.finished).count(),
        hours: watched.iter().map(|i| i.watched_ms as f64).sum::<f64>() / HOUR_MS,
        this_year,
        by_type,
        months,
        top,
    }
}

pub fn format_hours(hours: f64) -> String {
    if hours >= 10.0 {
        format!("{} h", hours.round())
    } else if hours >= 1.0 {
        format!("{hours:.1} h")
    } else {
        format!("{} min", (hours * 60.0).round())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_and_totals() {
        // 2026-12-13 and 2026-11-02 (UTC).
        let now = 1_797_120_000;
        let nov = 1_793_577_600;
        assert_eq!(year_month(now), (2026, 12));
        assert_eq!(year_month(nov), (2026, 11));
        let items = vec![
            LibEntry { id: "a".into(), kind: "movie".into(), watched_ms: 7_200_000, finished: true, last_watched: nov, ..Default::default() },
            LibEntry { id: "b".into(), kind: "series".into(), watched_ms: 0, finished: false, ..Default::default() },
        ];
        let stats = compute(&items, now);
        assert_eq!(stats.titles, 1);
        assert_eq!(stats.completed, 1);
        assert_eq!(stats.months.len(), 12);
        assert_eq!(stats.months[10].titles, 1);
        assert_eq!(stats.months[11].month, 12);
        assert_eq!(format_hours(2.0), "2.0 h");
    }
}
