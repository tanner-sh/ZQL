use chrono::{DateTime, Datelike, NaiveDateTime, Timelike, Utc};
use jiff::{Timestamp, civil, tz::TimeZone};
use zql_core::ZqlResult;
use zql_core::cron_eval::{CronTimeZone, unknown_timezone_error};

/// Runtime IANA timezone backed by `jiff` (uses host tzdb on Unix/macOS and
/// platform-bundled tzdb on Windows, keeping `zql-core` free of static tz tables and I/O).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IanaTimeZone {
    inner: TimeZone,
}

impl IanaTimeZone {
    /// UTC timezone helper.
    pub const fn utc() -> Self {
        Self {
            inner: TimeZone::UTC,
        }
    }

    /// Canonical IANA timezone identifier (e.g. `"Asia/Shanghai"`, `"UTC"`).
    pub fn name(&self) -> &str {
        self.inner.iana_name().unwrap_or("UTC")
    }
}

impl CronTimeZone for IanaTimeZone {
    fn offset_seconds_at(&self, utc: DateTime<Utc>) -> i32 {
        let Ok(ts) = Timestamp::from_second(utc.timestamp()) else {
            return 0;
        };
        self.inner.to_offset(ts).seconds()
    }

    fn earliest_local_to_utc(&self, local: NaiveDateTime) -> Option<DateTime<Utc>> {
        let year = i16::try_from(local.year()).ok()?;
        let month = i8::try_from(local.month()).ok()?;
        let day = i8::try_from(local.day()).ok()?;
        let hour = i8::try_from(local.hour()).ok()?;
        let minute = i8::try_from(local.minute()).ok()?;
        let second = i8::try_from(local.second()).ok()?;
        let civil_dt = civil::DateTime::new(year, month, day, hour, minute, second, 0).ok()?;
        let ts = self
            .inner
            .to_ambiguous_timestamp(civil_dt)
            .compatible()
            .ok()?;
        DateTime::from_timestamp(ts.as_second(), 0)
    }
}

/// Strictly validate an IANA timezone ID (e.g. `"Asia/Shanghai"`, `"UTC"`).
/// When `zone` is `None` or blank, resolves the host system timezone (falling back to `UTC`).
pub fn parse_timezone(zone: Option<&str>) -> ZqlResult<IanaTimeZone> {
    match zone.map(str::trim).filter(|s| !s.is_empty()) {
        None => {
            let sys = TimeZone::try_system()
                .ok()
                .filter(|tz| !tz.is_unknown() && tz.iana_name().is_some())
                .unwrap_or(TimeZone::UTC);
            Ok(IanaTimeZone { inner: sys })
        }
        Some(s) => {
            let tz = TimeZone::get(s).map_err(|_| unknown_timezone_error(s))?;
            if tz.is_unknown() || tz.iana_name().is_none() {
                return Err(unknown_timezone_error(s));
            }
            Ok(IanaTimeZone { inner: tz })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone as _, Timelike};
    use zql_core::cron_eval::CronSchedule;

    #[test]
    fn parses_iana_timezones_and_previews_runs() {
        let tz = parse_timezone(Some("Asia/Shanghai")).unwrap();
        assert_eq!(tz.name(), "Asia/Shanghai");

        let sched = CronSchedule::parse("0 2 * * *").unwrap();
        // 2026-01-01 01:30:00+08:00 == 2025-12-31 17:30:00Z
        let from = Utc.with_ymd_and_hms(2025, 12, 31, 17, 30, 0).unwrap();
        let runs = sched.preview_runs(from, &tz, 2);
        assert_eq!(
            runs,
            vec!["2026-01-01T02:00:00+08:00", "2026-01-02T02:00:00+08:00"]
        );

        let sched6 = CronSchedule::parse("30 */15 * * * ?").unwrap();
        let next = sched6.next_after(from, &tz).unwrap();
        let local = tz.to_local(next).unwrap();
        assert_eq!(local.minute(), 30);
        assert_eq!(local.second(), 30);
    }

    #[test]
    fn handles_dst_fall_back_and_spring_forward_in_america_new_york() {
        let zone = parse_timezone(Some("America/New_York")).unwrap();
        assert_eq!(zone.name(), "America/New_York");

        let repeat = CronSchedule::parse("0 30 1 * * ?").unwrap();
        let first = Utc.with_ymd_and_hms(2026, 11, 1, 5, 30, 0).unwrap();
        assert_eq!(
            repeat.next_after(first, &zone),
            Some(first + Duration::hours(1))
        );

        let skip = CronSchedule::parse("0 30 2 * * ?").unwrap();
        let spring = Utc.with_ymd_and_hms(2026, 3, 8, 5, 0, 0).unwrap();
        assert_eq!(
            skip.next_after(spring, &zone),
            Some(Utc.with_ymd_and_hms(2026, 3, 9, 6, 30, 0).unwrap())
        );
    }

    #[test]
    fn handles_utc_system_default_and_rejects_unknown_timezones() {
        let utc = parse_timezone(Some("UTC")).unwrap();
        assert_eq!(utc.name(), "UTC");

        let default_tz = parse_timezone(None).unwrap();
        assert!(!default_tz.name().is_empty());

        let blank_tz = parse_timezone(Some("   ")).unwrap();
        assert_eq!(blank_tz.name(), default_tz.name());

        let invalid = parse_timezone(Some("Mars/Olympus")).unwrap_err();
        assert_eq!(invalid.status, 400);
        assert!(invalid.message.contains("Mars/Olympus"));

        assert!(parse_timezone(Some("Etc/Unknown")).is_err());
    }
}
