//! Timestamps and dates. Storage format: RFC 3339 UTC for instants, YYYY-MM-DD for dates.

use crate::{Error, Result};
use jiff::tz::TimeZone;
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{Date, Duration, OffsetDateTime, UtcOffset};

const DATE: &[time::format_description::FormatItem<'static>] =
    format_description!("[year]-[month]-[day]");
const MINUTE: &[time::format_description::FormatItem<'static>] =
    format_description!("[year]-[month]-[day] [hour]:[minute]");

pub fn now() -> String {
    OffsetDateTime::now_utc()
        .replace_nanosecond(0)
        .expect("zero nanoseconds is valid")
        .format(&Rfc3339)
        .expect("rfc3339 formatting cannot fail")
}

// Calendar dates are the user's: a payment recorded at 17:00 in UTC-8 is
// dated that day, not the UTC day. jiff reads TZ and /etc/localtime without
// the process-wide environment race that makes `time`'s local offset refuse
// to work once the dashboard's upload thread exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone(TimeZone);

// Only fixtures build a default; every binary asks for `Zone::local()`.
impl Default for Zone {
    fn default() -> Self {
        Self(TimeZone::UTC)
    }
}

impl Zone {
    pub fn local() -> Self {
        Self(TimeZone::system())
    }

    pub fn utc() -> Self {
        Self(TimeZone::UTC)
    }

    pub fn fixed_hours(hours: i8) -> Self {
        Self(TimeZone::fixed(jiff::tz::offset(hours)))
    }

    pub fn named(name: &str) -> Result<Self> {
        TimeZone::get(name)
            .map(Self)
            .map_err(|e| Error::InvalidInput(format!("unknown time zone {name:?} ({e})")))
    }

    fn shift(&self, at: OffsetDateTime) -> OffsetDateTime {
        let offset = jiff::Timestamp::from_second(at.unix_timestamp())
            .map(|ts| self.0.to_offset(ts).seconds())
            .unwrap_or(0);
        at.to_offset(UtcOffset::from_whole_seconds(offset).unwrap_or(UtcOffset::UTC))
    }

    pub fn today(&self) -> String {
        self.shift(OffsetDateTime::now_utc())
            .date()
            .format(DATE)
            .expect("date formatting cannot fail")
    }

    /// The calendar day of a date (as is) or of an RFC 3339 instant here.
    pub fn day(&self, stamp: &str) -> Option<String> {
        let stamp = stamp.trim();
        if let Ok(d) = parse_date(stamp) {
            return Some(d.format(DATE).expect("date formatting cannot fail"));
        }
        let at = OffsetDateTime::parse(stamp, &Rfc3339).ok()?;
        Some(
            self.shift(at)
                .date()
                .format(DATE)
                .expect("date formatting cannot fail"),
        )
    }

    /// `YYYY-MM-DD HH:MM` of an RFC 3339 instant here.
    pub fn minute(&self, instant: &str) -> Option<String> {
        let at = OffsetDateTime::parse(instant.trim(), &Rfc3339).ok()?;
        Some(
            self.shift(at)
                .format(MINUTE)
                .expect("minute formatting cannot fail"),
        )
    }

    /// Whole calendar days from the day of `stamp` to `today`.
    pub fn days_since(&self, stamp: &str, today: &str) -> Option<i64> {
        let from = parse_date(&self.day(stamp)?).ok()?;
        let to = parse_date(today).ok()?;
        Some((to - from).whole_days())
    }
}

pub fn today() -> String {
    Zone::local().today()
}

/// A compact UTC stamp for object keys: 20260929T101500Z.
pub fn now_compact() -> String {
    let n = OffsetDateTime::now_utc();
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        n.year(),
        u8::from(n.month()),
        n.day(),
        n.hour(),
        n.minute(),
        n.second()
    )
}

pub fn parse_date(value: &str) -> Result<Date> {
    Date::parse(value.trim(), DATE)
        .map_err(|e| Error::InvalidInput(format!("invalid date {value:?}, want YYYY-MM-DD ({e})")))
}

pub fn parse_rfc3339(value: &str) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(value.trim(), &Rfc3339)
        .map_err(|e| Error::InvalidInput(format!("invalid timestamp {value:?} ({e})")))
}

pub fn date_plus_days(date: &str, days: i64) -> Result<String> {
    let d = parse_date(date)? + Duration::days(days);
    Ok(d.format(DATE).expect("date formatting cannot fail"))
}

/// The date part of an RFC 3339 instant.
pub fn date_of(instant: &str) -> Result<String> {
    Ok(parse_rfc3339(instant)?
        .date()
        .format(DATE)
        .expect("date formatting cannot fail"))
}

/// Whole days from `earlier` to `later` (both RFC 3339). Negative when reversed.
pub fn days_between(earlier: &str, later: &str) -> Result<i64> {
    let a = parse_rfc3339(earlier)?;
    let b = parse_rfc3339(later)?;
    Ok((b - a).whole_days())
}

/// Whole days from a date to today.
pub fn days_since_date(date: &str) -> Result<i64> {
    let d = parse_date(date)?;
    Ok((parse_date(&today())? - d).whole_days())
}

/// v1 stored instants as epoch seconds (INTEGER), numeric strings, or RFC 3339 text.
pub fn legacy_to_rfc3339(value: &LegacyStamp) -> Result<String> {
    let dt = match value {
        LegacyStamp::Int(secs) => OffsetDateTime::from_unix_timestamp(*secs)
            .map_err(|e| Error::InvalidInput(format!("invalid epoch {secs} ({e})")))?,
        LegacyStamp::Text(text) => {
            let t = text.trim();
            if let Ok(secs) = t.parse::<i64>() {
                OffsetDateTime::from_unix_timestamp(secs)
                    .map_err(|e| Error::InvalidInput(format!("invalid epoch {t} ({e})")))?
            } else {
                parse_rfc3339(t)?
            }
        }
    };
    Ok(dt
        .replace_nanosecond(0)
        .expect("zero nanoseconds is valid")
        .format(&Rfc3339)
        .expect("rfc3339 formatting cannot fail"))
}

#[derive(Debug, Clone)]
pub enum LegacyStamp {
    Int(i64),
    Text(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_is_rfc3339_without_fraction() {
        let n = now();
        assert!(n.ends_with('Z'));
        assert!(!n.contains('.'));
        parse_rfc3339(&n).unwrap();
    }

    #[test]
    fn date_arithmetic() {
        assert_eq!(date_plus_days("2026-09-28", 15).unwrap(), "2026-10-13");
        assert_eq!(date_plus_days("2026-12-31", 1).unwrap(), "2027-01-01");
        assert!(parse_date("2026/09/28").is_err());
    }

    #[test]
    fn legacy_stamps_convert() {
        assert_eq!(
            legacy_to_rfc3339(&LegacyStamp::Int(1775606400)).unwrap(),
            "2026-04-08T00:00:00Z"
        );
        assert_eq!(
            legacy_to_rfc3339(&LegacyStamp::Text("1775606400".into())).unwrap(),
            "2026-04-08T00:00:00Z"
        );
        assert_eq!(
            legacy_to_rfc3339(&LegacyStamp::Text("2026-08-21T20:53:37.765944868Z".into())).unwrap(),
            "2026-08-21T20:53:37Z"
        );
        assert!(legacy_to_rfc3339(&LegacyStamp::Text("yesterday".into())).is_err());
    }

    #[test]
    fn calendar_dates_follow_the_zone_not_utc() {
        let east = Zone::fixed_hours(14);
        let west = Zone::fixed_hours(-11);
        let late = "2026-12-17T14:54:00Z";
        assert_eq!(east.day(late).unwrap(), "2026-12-18");
        assert_eq!(west.day(late).unwrap(), "2026-12-17");
        assert_eq!(west.day("2026-12-17T02:00:00Z").unwrap(), "2026-12-16");
        assert_eq!(east.day("2026-12-17").unwrap(), "2026-12-17");
        assert_eq!(east.day("bogus"), None);
        assert_eq!(east.minute(late).unwrap(), "2026-12-18 04:54");
        assert_eq!(
            east.days_since("2026-12-16T23:00:00Z", "2026-12-17"),
            Some(0)
        );
        assert_eq!(
            Zone::utc().days_since("2026-12-16T23:00:00Z", "2026-12-17"),
            Some(1)
        );
        let utc_day = Zone::utc().today();
        // At any instant at least one of UTC+14 and UTC-11 is on another day.
        assert!(east.today() != utc_day || west.today() != utc_day);
    }

    #[test]
    fn compact_stamp_shape() {
        let c = now_compact();
        assert_eq!(c.len(), 16);
        assert!(c.ends_with('Z'));
    }
}
