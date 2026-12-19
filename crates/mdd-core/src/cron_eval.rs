use crate::error::{MddError, MddResult};
use chrono::{DateTime, Datelike, Duration, TimeZone, Timelike, Utc};
use chrono_tz::Tz;

/// Parsed cron schedule supporting both standard 5-field (`min hour dom month dow`)
/// and Spring 6-field (`sec min hour dom month dow`) expressions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronSchedule {
    seconds: Vec<u32>,
    minutes: Vec<u32>,
    hours: Vec<u32>,
    days_of_month: Vec<u32>,
    months: Vec<u32>,
    days_of_week: Vec<u32>, // 0 = Sunday .. 6 = Saturday
    dom_wildcard: bool,
    dow_wildcard: bool,
}

impl CronSchedule {
    pub fn parse(expr: &str) -> MddResult<Self> {
        let parts: Vec<&str> = expr.split_whitespace().collect();
        let (sec_f, min_f, hour_f, dom_f, mon_f, dow_f) = match parts.len() {
            5 => ("0", parts[0], parts[1], parts[2], parts[3], parts[4]),
            6 => (parts[0], parts[1], parts[2], parts[3], parts[4], parts[5]),
            _ => {
                return Err(MddError::bad_request(format!(
                    "cron 表达式不合法（需 5 或 6 个字段）：{expr}"
                )));
            }
        };

        let seconds = parse_field(sec_f, 0, 59, false)?;
        let minutes = parse_field(min_f, 0, 59, false)?;
        let hours = parse_field(hour_f, 0, 23, false)?;
        let dom_wildcard = dom_f == "*" || dom_f == "?";
        let dow_wildcard = dow_f == "*" || dow_f == "?";
        let days_of_month = parse_field(dom_f, 1, 31, false)?;
        let months = parse_field(mon_f, 1, 12, false)?;
        let days_of_week = parse_field(dow_f, 0, 7, true)?;

        Ok(Self {
            seconds,
            minutes,
            hours,
            days_of_month,
            months,
            days_of_week,
            dom_wildcard,
            dow_wildcard,
        })
    }

    /// Compute the next firing instant strictly after `from` in the given IANA timezone.
    pub fn next_after(&self, from: DateTime<Utc>, tz: Tz) -> Option<DateTime<Utc>> {
        let start_local = from.with_timezone(&tz) + Duration::seconds(1);
        let mut cursor = start_local
            .with_nanosecond(0)
            .unwrap_or(start_local);

        // Search up to 4 years forward (handles leap years like Feb 29)
        let limit_year = cursor.year() + 4;
        while cursor.year() <= limit_year {
            // 1. Month match
            if !self.months.contains(&cursor.month()) {
                let next_month = self.months.iter().copied().find(|&m| m > cursor.month());
                let (ny, nm) = match next_month {
                    Some(m) => (cursor.year(), m),
                    None => (cursor.year() + 1, self.months[0]),
                };
                cursor = earliest_in_tz(tz, ny, nm, 1, 0, 0, 0)?;
                continue;
            }
            // 2. Day match (DOM/DOW standard semantics)
            let dow = cursor.weekday().num_days_from_sunday(); // 0..=6
            let dom_ok = self.days_of_month.contains(&cursor.day());
            let dow_ok = self.days_of_week.contains(&dow);
            let day_matches = match (self.dom_wildcard, self.dow_wildcard) {
                (true, true) => true,
                (false, true) => dom_ok,
                (true, false) => dow_ok,
                (false, false) => dom_ok || dow_ok,
            };
            if !day_matches {
                let next_day = (cursor + Duration::days(1)).date_naive();
                cursor = earliest_in_tz(tz, next_day.year(), next_day.month(), next_day.day(), 0, 0, 0)?;
                continue;
            }
            // 3. Hour match
            if !self.hours.contains(&cursor.hour()) {
                if let Some(nh) = self.hours.iter().copied().find(|&h| h > cursor.hour()) {
                    cursor = earliest_in_tz(
                        tz,
                        cursor.year(),
                        cursor.month(),
                        cursor.day(),
                        nh,
                        self.minutes[0],
                        self.seconds[0],
                    )?;
                } else {
                    let next_day = (cursor + Duration::days(1)).date_naive();
                    cursor = earliest_in_tz(tz, next_day.year(), next_day.month(), next_day.day(), 0, 0, 0)?;
                }
                continue;
            }
            // 4. Minute match
            if !self.minutes.contains(&cursor.minute()) {
                if let Some(nm) = self.minutes.iter().copied().find(|&m| m > cursor.minute()) {
                    cursor = earliest_in_tz(
                        tz,
                        cursor.year(),
                        cursor.month(),
                        cursor.day(),
                        cursor.hour(),
                        nm,
                        self.seconds[0],
                    )?;
                } else {
                    cursor = cursor + Duration::hours(1);
                    cursor = cursor.with_minute(0).and_then(|d| d.with_second(0)).unwrap_or(cursor);
                }
                continue;
            }
            // 5. Second match
            if !self.seconds.contains(&cursor.second()) {
                if let Some(ns) = self.seconds.iter().copied().find(|&s| s > cursor.second()) {
                    cursor = cursor.with_second(ns).unwrap_or(cursor);
                } else {
                    cursor = cursor + Duration::minutes(1);
                    cursor = cursor.with_second(0).unwrap_or(cursor);
                }
                continue;
            }
            return Some(cursor.with_timezone(&Utc));
        }
        None
    }

    /// Preview the next `count` scheduled runs formatted in ISO-8601 within `tz`.
    pub fn preview_runs(
        &self,
        from: DateTime<Utc>,
        tz: Tz,
        count: usize,
    ) -> Vec<String> {
        let mut out = Vec::with_capacity(count);
        let mut cursor = from;
        for _ in 0..count {
            let Some(next) = self.next_after(cursor, tz) else {
                break;
            };
            out.push(next.with_timezone(&tz).to_rfc3339());
            cursor = next;
        }
        out
    }

    /// True if a scheduled run was due between `last_triggered` (or `now - 60s`) and `now`.
    pub fn is_due(
        &self,
        tz: Tz,
        last_triggered: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> bool {
        let baseline = last_triggered.unwrap_or_else(|| now - Duration::seconds(60));
        self.next_after(baseline, tz)
            .map(|next| next <= now)
            .unwrap_or(false)
    }
}

/// Strictly validate an IANA timezone ID (e.g. `"Asia/Shanghai"`, `"UTC"`).
pub fn parse_timezone(zone: Option<&str>) -> MddResult<Tz> {
    match zone.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(Tz::UTC),
        Some(s) => s
            .parse::<Tz>()
            .map_err(|_| MddError::bad_request(format!("无法识别的时区：{s}"))),
    }
}

fn earliest_in_tz(
    tz: Tz,
    y: i32,
    m: u32,
    d: u32,
    h: u32,
    min: u32,
    sec: u32,
) -> Option<DateTime<Tz>> {
    let naive = chrono::NaiveDate::from_ymd_opt(y, m, d)?.and_hms_opt(h, min, sec)?;
    match tz.from_local_datetime(&naive) {
        chrono::LocalResult::Single(dt) => Some(dt),
        chrono::LocalResult::Ambiguous(earliest, _) => Some(earliest),
        chrono::LocalResult::None => {
            // DST spring-forward gap: advance 1 hour to the first valid local time
            let shifted = naive + Duration::hours(1);
            tz.from_local_datetime(&shifted).earliest()
        }
    }
}

fn parse_field(field: &str, min: u32, max: u32, is_dow: bool) -> MddResult<Vec<u32>> {
    let mut values = Vec::new();
    for segment in field.split(',') {
        let seg = segment.trim();
        if seg.is_empty() {
            return Err(MddError::bad_request(format!("无效的 cron 字段：{field}")));
        }
        let (range_part, step) = match seg.split_once('/') {
            Some((r, s)) => {
                let st = s
                    .parse::<u32>()
                    .ok()
                    .filter(|&v| v > 0)
                    .ok_or_else(|| MddError::bad_request(format!("无效的 cron 步长：{seg}")))?;
                (r, st)
            }
            None => (seg, 1),
        };
        let (start, end) = if range_part == "*" || range_part == "?" {
            (min, if is_dow { 6 } else { max })
        } else if let Some((a, b)) = range_part.split_once('-') {
            let sa = parse_atom(a, is_dow)?;
            let sb = parse_atom(b, is_dow)?;
            if sa > sb || sa < min || sb > max {
                return Err(MddError::bad_request(format!("无效的 cron 范围：{seg}")));
            }
            (sa, sb)
        } else {
            let v = parse_atom(range_part, is_dow)?;
            if v < min || v > max {
                return Err(MddError::bad_request(format!("cron 字段越界：{seg}")));
            }
            if seg.contains('/') {
                (v, if is_dow { 6 } else { max })
            } else {
                (v, v)
            }
        };

        let mut v = start;
        while v <= end {
            let normalized = if is_dow && v == 7 { 0 } else { v };
            values.push(normalized);
            v += step;
        }
    }
    values.sort_unstable();
    values.dedup();
    if values.is_empty() {
        return Err(MddError::bad_request(format!("空的 cron 字段：{field}")));
    }
    Ok(values)
}

fn parse_atom(raw: &str, is_dow: bool) -> MddResult<u32> {
    if is_dow {
        match raw.to_ascii_uppercase().as_str() {
            "SUN" => return Ok(0),
            "MON" => return Ok(1),
            "TUE" => return Ok(2),
            "WED" => return Ok(3),
            "THU" => return Ok(4),
            "FRI" => return Ok(5),
            "SAT" => return Ok(6),
            _ => {}
        }
    }
    raw.parse::<u32>()
        .map_err(|_| MddError::bad_request(format!("无效的 cron 数值：{raw}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_5_and_6_field_cron_with_iana_timezone() {
        let tz = parse_timezone(Some("Asia/Shanghai")).unwrap();
        let sched = CronSchedule::parse("0 2 * * *").unwrap();
        // 2026-01-01 01:30:00+08:00 == 2025-12-31 17:30:00Z
        let from = Utc.with_ymd_and_hms(2025, 12, 31, 17, 30, 0).unwrap();
        let runs = sched.preview_runs(from, tz, 2);
        assert_eq!(
            runs,
            vec![
                "2026-01-01T02:00:00+08:00",
                "2026-01-02T02:00:00+08:00"
            ]
        );

        let sched6 = CronSchedule::parse("30 */15 * * * ?").unwrap();
        let next = sched6.next_after(from, tz).unwrap();
        assert_eq!(next.with_timezone(&tz).minute(), 30);
        assert_eq!(next.with_timezone(&tz).second(), 30);
    }

    #[test]
    fn rejects_invalid_cron_and_timezone() {
        assert!(CronSchedule::parse("invalid").is_err());
        assert!(CronSchedule::parse("99 * * * *").is_err());
        assert!(parse_timezone(Some("Mars/Olympus")).is_err());
    }

    #[test]
    fn is_due_respects_last_triggered() {
        let sched = CronSchedule::parse("0 * * * *").unwrap();
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 5).unwrap();
        let last_old = Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap();
        let last_fresh = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
        assert!(sched.is_due(Tz::UTC, Some(last_old), now));
        assert!(!sched.is_due(Tz::UTC, Some(last_fresh), now));
    }
}
