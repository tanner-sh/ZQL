use crate::error::{ZqlError, ZqlResult};
use crate::i18n::messages;
use chrono::{DateTime, Datelike, Duration, TimeZone, Timelike, Utc};
use chrono_tz::Tz;

#[derive(Clone, Debug, PartialEq, Eq)]
enum CalendarRule {
    LastDay(u32),
    LastWorkday,
    NearestWorkday(u32),
    LastWeekday(u32),
    NthWeekday(u32, u32),
}

impl CalendarRule {
    fn matches(&self, date: chrono::NaiveDate) -> bool {
        use chrono::Weekday::{Sat, Sun};
        let day = date.day();
        let dow = date.weekday().num_days_from_sunday();
        let last = || {
            date.with_day(1)
                .unwrap()
                .checked_add_months(chrono::Months::new(1))
                .and_then(|next| next.pred_opt())
        };
        match *self {
            Self::LastDay(offset) => last().is_some_and(|end| day + offset == end.day()),
            Self::LastWorkday => last().is_some_and(|end| {
                day == end.day()
                    - match end.weekday() {
                        Sat => 1,
                        Sun => 2,
                        _ => 0,
                    }
            }),
            Self::NearestWorkday(n) => date.with_day(n).is_some_and(|target| {
                day == match target.weekday() {
                    Sat if n == 1 => 3,
                    Sat => n - 1,
                    Sun if last().is_some_and(|end| n == end.day()) => n.saturating_sub(2),
                    Sun => n + 1,
                    _ => n,
                }
            }),
            Self::LastWeekday(n) => dow == n && last().is_some_and(|end| day + 7 > end.day()),
            Self::NthWeekday(n, occurrence) => dow == n && (day - 1) / 7 + 1 == occurrence,
        }
    }
}

fn parse_days(raw: &str, dow: bool, spring: bool) -> ZqlResult<(Vec<u32>, Vec<CalendarRule>)> {
    let mut values = vec![];
    let mut rules = vec![];
    for part in raw.to_ascii_uppercase().split(',') {
        let invalid = || ZqlError::bad_request(messages::format_cron_invalid_date(part));
        let positive = |s: &str, max| {
            s.parse::<u32>()
                .ok()
                .filter(|n| (1..=max).contains(n))
                .ok_or_else(invalid)
        };
        let weekday = |s: &str| {
            parse_atom(s, true)
                .ok()
                .filter(|&n| n <= 7)
                .map(|n| n % 7)
                .ok_or_else(invalid)
        };
        if spring && dow {
            if let Some(day) = part.strip_suffix('L') {
                rules.push(CalendarRule::LastWeekday(weekday(day)?));
                continue;
            }
            if let Some((day, n)) = part.split_once('#') {
                rules.push(CalendarRule::NthWeekday(weekday(day)?, positive(n, 5)?));
                continue;
            }
        }
        if spring && !dow {
            if part == "L" {
                rules.push(CalendarRule::LastDay(0));
                continue;
            }
            if part == "LW" {
                rules.push(CalendarRule::LastWorkday);
                continue;
            }
            if let Some(n) = part.strip_prefix("L-") {
                rules.push(CalendarRule::LastDay(positive(n, 30)?));
                continue;
            }
            if let Some(n) = part.strip_suffix('W') {
                rules.push(CalendarRule::NearestWorkday(positive(n, 31)?));
                continue;
            }
        }
        if part.contains('?') && raw != "?" {
            return Err(invalid());
        }
        let field = if part == "?" { "*" } else { part };
        values.extend(if dow {
            parse_field(field, 0, 7, true, spring)?
        } else {
            parse_field(field, 1, 31, false, spring)?
        });
    }
    values.sort_unstable();
    values.dedup();
    Ok((values, rules))
}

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
    month_rules: Vec<CalendarRule>,
    week_rules: Vec<CalendarRule>,
    dom_wildcard: bool,
    dow_wildcard: bool,
    spring: bool,
}

impl CronSchedule {
    pub fn parse(expr: &str) -> ZqlResult<Self> {
        let expr = match expr.trim().to_ascii_lowercase().as_str() {
            "@yearly" | "@annually" => "0 0 0 1 1 *",
            "@monthly" => "0 0 0 1 * *",
            "@weekly" => "0 0 0 * * 0",
            "@daily" | "@midnight" => "0 0 0 * * *",
            "@hourly" => "0 0 * * * *",
            _ => expr,
        };
        let parts: Vec<&str> = expr.split_whitespace().collect();
        let (sec_f, min_f, hour_f, dom_f, mon_f, dow_f) = match parts.len() {
            5 => ("0", parts[0], parts[1], parts[2], parts[3], parts[4]),
            6 => (parts[0], parts[1], parts[2], parts[3], parts[4], parts[5]),
            _ => {
                return Err(ZqlError::bad_request(messages::format_cron_invalid_expr(expr)));
            }
        };

        let spring = parts.len() == 6;
        let seconds = parse_field(sec_f, 0, 59, false, spring)?;
        let minutes = parse_field(min_f, 0, 59, false, spring)?;
        let hours = parse_field(hour_f, 0, 23, false, spring)?;
        let dom_wildcard = dom_f == "*" || dom_f == "?";
        let dow_wildcard = dow_f == "*" || dow_f == "?";
        let (days_of_month, month_rules) = parse_days(dom_f, false, spring)?;
        let mut month = mon_f.to_ascii_uppercase();
        for (index, name) in [
            "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
        ]
        .iter()
        .enumerate()
        {
            month = month.replace(name, &(index + 1).to_string());
        }
        let months = parse_field(&month, 1, 12, false, spring)?;
        let (days_of_week, week_rules) = parse_days(dow_f, true, spring)?;

        Ok(Self {
            seconds,
            minutes,
            hours,
            days_of_month,
            months,
            days_of_week,
            dom_wildcard,
            dow_wildcard,
            spring,
            month_rules,
            week_rules,
        })
    }

    /// Compute the next firing instant strictly after `from` in the given IANA timezone.
    pub fn next_after(&self, from: DateTime<Utc>, tz: Tz) -> Option<DateTime<Utc>> {
        let mut cursor = (from.with_nanosecond(0)? + Duration::seconds(1)).with_timezone(&tz);

        // 带星期限制的闰日可能需要跨越多个闰年。
        let limit_year = cursor.year()
            + if self.spring && !self.dow_wildcard {
                40
            } else {
                8
            };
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
            let dom_ok = self.days_of_month.contains(&cursor.day())
                || self
                    .month_rules
                    .iter()
                    .any(|r| r.matches(cursor.date_naive()));
            let dow_ok = self.days_of_week.contains(&dow)
                || self
                    .week_rules
                    .iter()
                    .any(|r| r.matches(cursor.date_naive()));
            let day_matches = match (self.dom_wildcard, self.dow_wildcard) {
                (true, true) => true,
                (false, true) => dom_ok,
                (true, false) => dow_ok,
                (false, false) if self.spring => dom_ok && dow_ok,
                (false, false) => dom_ok || dow_ok,
            };
            if !day_matches {
                let next_day = cursor.date_naive().succ_opt()?;
                cursor = earliest_in_tz(
                    tz,
                    next_day.year(),
                    next_day.month(),
                    next_day.day(),
                    0,
                    0,
                    0,
                )?;
                continue;
            }
            // 按实际经过的时间推进，夏令时回拨时重复出现的分钟也必须单独处理。
            if !self.hours.contains(&cursor.hour()) || !self.minutes.contains(&cursor.minute()) {
                cursor += Duration::seconds(i64::from(60 - cursor.second()));
                continue;
            }
            if !self.seconds.contains(&cursor.second()) {
                let next = self
                    .seconds
                    .iter()
                    .copied()
                    .find(|&n| n > cursor.second())
                    .unwrap_or(60);
                cursor += Duration::seconds(i64::from(next - cursor.second()));
                continue;
            }
            return Some(cursor.with_timezone(&Utc));
        }
        None
    }

    /// Preview the next `count` scheduled runs formatted in ISO-8601 within `tz`.
    pub fn preview_runs(&self, from: DateTime<Utc>, tz: Tz, count: usize) -> Vec<String> {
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
pub fn parse_timezone(zone: Option<&str>) -> ZqlResult<Tz> {
    match zone.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(iana_time_zone::get_timezone()
            .ok()
            .and_then(|z| z.parse().ok())
            .unwrap_or(Tz::UTC)),
        Some(s) => s
            .parse::<Tz>()
            .map_err(|_| ZqlError::bad_request(messages::format_cron_unknown_timezone(s))),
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
            // DST spring-forward gap: advance in small increments until the first valid local instant
            for step in 1..=16 {
                let shifted = naive + Duration::minutes(step * 15);
                if let Some(dt) = tz.from_local_datetime(&shifted).earliest() {
                    return Some(dt);
                }
            }
            None
        }
    }
}

fn parse_field(field: &str, min: u32, max: u32, is_dow: bool, spring: bool) -> ZqlResult<Vec<u32>> {
    let mut values = Vec::new();
    for segment in field.split(',') {
        let seg = segment.trim();
        if seg.is_empty() {
            return Err(ZqlError::bad_request(messages::format_cron_invalid_field(field)));
        }
        let (range_part, step) = match seg.split_once('/') {
            Some((r, s)) => {
                let st = s
                    .parse::<u32>()
                    .ok()
                    .filter(|&v| v > 0)
                    .ok_or_else(|| ZqlError::bad_request(messages::format_cron_invalid_step(seg)))?;
                (r, st)
            }
            None => (seg, 1),
        };
        let atom = |s: &str| {
            if spring && is_dow && s.eq_ignore_ascii_case("SUN") {
                Ok(7)
            } else {
                parse_atom(s, is_dow)
            }
        };
        let upper = if is_dow && !spring { 6 } else { max };
        let (start, end) = if range_part == "*" {
            (if is_dow && spring { 1 } else { min }, upper)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let sa = atom(a)?;
            let sa = if is_dow && spring && sa == 7 { 0 } else { sa };
            let sb = atom(b)?;
            if sa > sb || sa < min || sb > max {
                return Err(ZqlError::bad_request(messages::format_cron_invalid_range(seg)));
            }
            (sa, sb)
        } else {
            let v = atom(range_part)?;
            if v < min || v > max {
                return Err(ZqlError::bad_request(messages::format_cron_out_of_range(seg)));
            }
            if seg.contains('/') {
                (v, upper)
            } else {
                (v, v)
            }
        };

        let mut v = start;
        while v <= end {
            let normalized = if is_dow && v == 7 { 0 } else { v };
            values.push(normalized);
            let Some(next) = v.checked_add(step) else {
                break;
            };
            v = next;
        }
    }
    values.sort_unstable();
    values.dedup();
    if values.is_empty() {
        return Err(ZqlError::bad_request(messages::format_cron_empty_field(field)));
    }
    Ok(values)
}

fn parse_atom(raw: &str, is_dow: bool) -> ZqlResult<u32> {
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
        .map_err(|_| ZqlError::bad_request(messages::format_cron_invalid_number(raw)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_calendar_rules_match_reference_runs() {
        // 由标准 Cron 规则计算出的 UTC 日期序列。
        let start = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        for (expr, expected) in [
            ("0 0 0 L * ?", [131, 228, 331]),
            ("0 0 0 L-2 * ?", [129, 226, 329]),
            ("0 0 0 LW * ?", [130, 227, 331]),
            ("0 0 0 1W * ?", [202, 302, 401]),
            ("0 0 0 31W * ?", [130, 331, 529]),
            ("0 0 0 ? * THUL", [129, 226, 326]),
            ("0 0 0 ? * MON#2", [112, 209, 309]),
            ("0 0 0 ? * MON#5", [330, 629, 831]),
            ("0 0 0 ? * FRI-SUN", [102, 103, 104]),
            ("0 0 0 ? * SUN-TUE", [104, 105, 106]),
            ("0 0 0 ? * */2", [102, 104, 105]),
            ("0 0 0 1,L * ?", [131, 201, 228]),
            ("@weekly", [104, 111, 118]),
            ("@midnight", [102, 103, 104]),
        ] {
            let schedule = CronSchedule::parse(expr).unwrap();
            let mut cursor = start;
            for date in expected {
                cursor = schedule.next_after(cursor, Tz::UTC).unwrap();
                assert_eq!(cursor.month() * 100 + cursor.day(), date, "{expr}");
            }
        }
        for expr in [
            "0 0 0 ? * L",
            "0 0 0 0W * ?",
            "0 0 0 L-0 * ?",
            "0 0 0 ? * MON#0",
            "? 0 0 * * *",
            "0 0 0 ? * 8L",
        ] {
            assert!(CronSchedule::parse(expr).is_err(), "{expr}");
        }
    }

    #[test]
    fn spring_day_fields_and_dst_transitions() {
        let june = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap();
        let first_monday = CronSchedule::parse("0 0 0 1 JUN MON").unwrap();
        let next = first_monday.next_after(june, Tz::UTC).unwrap();
        assert_eq!(
            (next.month(), next.day(), next.weekday()),
            (6, 1, chrono::Weekday::Mon)
        );
        let zone = chrono_tz::America::New_York;
        let repeat = CronSchedule::parse("0 30 1 * * ?").unwrap();
        let first = Utc.with_ymd_and_hms(2026, 11, 1, 5, 30, 0).unwrap();
        assert_eq!(
            repeat.next_after(first, zone),
            Some(first + Duration::hours(1))
        );
        let skip = CronSchedule::parse("0 30 2 * * ?").unwrap();
        let spring = Utc.with_ymd_and_hms(2026, 3, 8, 5, 0, 0).unwrap();
        assert_eq!(
            skip.next_after(spring, zone),
            Some(Utc.with_ymd_and_hms(2026, 3, 9, 6, 30, 0).unwrap())
        );
    }

    #[test]
    fn parses_5_and_6_field_cron_with_iana_timezone() {
        let tz = parse_timezone(Some("Asia/Shanghai")).unwrap();
        let sched = CronSchedule::parse("0 2 * * *").unwrap();
        // 2026-01-01 01:30:00+08:00 == 2025-12-31 17:30:00Z
        let from = Utc.with_ymd_and_hms(2025, 12, 31, 17, 30, 0).unwrap();
        let runs = sched.preview_runs(from, tz, 2);
        assert_eq!(
            runs,
            vec!["2026-01-01T02:00:00+08:00", "2026-01-02T02:00:00+08:00"]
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

    #[test]
    fn p1_12_nearest_workday_falls_back_to_friday_on_month_end_sunday() {
        // 2026-05-31 is Sunday -> 31W must fire on Friday 2026-05-29 (never skip May)
        let sched31 = CronSchedule::parse("0 0 0 31W * ?").unwrap();
        let after_mar = Utc.with_ymd_and_hms(2026, 3, 31, 0, 0, 0).unwrap();
        let may_run = sched31.next_after(after_mar, Tz::UTC).unwrap();
        assert_eq!((may_run.year(), may_run.month(), may_run.day()), (2026, 5, 29));
        let jul_run = sched31.next_after(may_run, Tz::UTC).unwrap();
        assert_eq!((jul_run.year(), jul_run.month(), jul_run.day()), (2026, 7, 31));

        // 2027-02-28 is Sunday (last day of Feb) -> 28W must fire on Friday 2027-02-26
        let sched28 = CronSchedule::parse("0 0 0 28W * ?").unwrap();
        let feb_start = Utc.with_ymd_and_hms(2027, 2, 1, 0, 0, 0).unwrap();
        let feb_run = sched28.next_after(feb_start, Tz::UTC).unwrap();
        assert_eq!((feb_run.year(), feb_run.month(), feb_run.day()), (2027, 2, 26));

        // 2025-11-30 is Sunday (last day of Nov) -> 30W must fire on Friday 2025-11-28
        let sched30 = CronSchedule::parse("0 0 0 30W * ?").unwrap();
        let nov_start = Utc.with_ymd_and_hms(2025, 11, 1, 0, 0, 0).unwrap();
        let nov_run = sched30.next_after(nov_start, Tz::UTC).unwrap();
        assert_eq!((nov_run.year(), nov_run.month(), nov_run.day()), (2025, 11, 28));
    }
}
