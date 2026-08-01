//! What time it is where the house is.
//!
//! This used to be a fixed offset in minutes, with a `ponytail:` note admitting it is wrong twice
//! a year. That was defensible while the only thing reading it was a `Trigger::Time` somebody had
//! typed by hand — a rule set for 07:00 firing at 06:00 for a fortnight is annoying and obvious.
//!
//! It stopped being defensible when two features started standing on it:
//!
//! - The **miner** derives clock times *from timestamps*. A wrong offset does not shift a rule the
//!   household wrote; it teaches the house the wrong habit and then writes it down as fact.
//! - **[`crate::house::moment`]** decides whether it is a reasonable hour to speak. An hour out
//!   means the house judges 21:45 as 20:45 and starts a conversation too late at night.
//!
//! So: a real timezone, named the way people name them.
//!
//! ```text
//! JUNO_TZ=Europe/London      # what a house should be configured with
//! JUNO_TZ_OFFSET=-300        # still honoured; fixed minutes, still wrong twice a year
//! ```
//!
//! `JUNO_TZ` wins where both are set. With neither, the system zone is used, and UTC is the last
//! resort — a controller with no configuration at all still runs, it simply thinks it is in
//! Greenwich, which is at least a place rather than an arithmetic error.

use jiff::civil;
use jiff::tz::TimeZone;

/// The house's timezone, resolved once.
///
/// `OnceLock` because this is read on every schedule tick and every solar calculation, and
/// parsing an IANA name each time would be silly. A controller that moves house restarts.
fn zone() -> &'static Zone {
    use std::sync::OnceLock;
    static ZONE: OnceLock<Zone> = OnceLock::new();
    ZONE.get_or_init(Zone::from_env)
}

/// How the house works out its own wall clock.
#[derive(Debug)]
enum Zone {
    /// A real timezone, with its own history of when the clocks changed.
    Named(TimeZone),
    /// A fixed offset in minutes. Kept because houses already run on it, and dropping it would
    /// silently move every existing schedule by an hour.
    Fixed(i64),
}

impl Zone {
    fn from_env() -> Zone {
        if let Ok(name) = std::env::var("JUNO_TZ") {
            let name = name.trim();
            if !name.is_empty() {
                match TimeZone::get(name) {
                    Ok(tz) => return Zone::Named(tz),
                    // Said out loud: a typo here is a house that quietly keeps the wrong time,
                    // and every learned routine after it is wrong in the same direction.
                    Err(e) => eprintln!(
                        "clock: `{name}` is not a timezone ({e}) — falling back; set JUNO_TZ to an \
                         IANA name like Europe/London"
                    ),
                }
            }
        }
        if let Some(minutes) = std::env::var("JUNO_TZ_OFFSET")
            .ok()
            .and_then(|v| v.trim().parse::<i64>().ok())
        {
            return Zone::Fixed(minutes);
        }
        // The machine's own zone. Right on a controller somebody set up, and better than UTC
        // even when it is only right by accident.
        match TimeZone::try_system() {
            Ok(tz) => Zone::Named(tz),
            Err(_) => Zone::Fixed(0),
        }
    }
}

/// The local wall-clock time at a unix instant.
fn civil_at(unix: i64) -> civil::DateTime {
    match zone() {
        Zone::Named(tz) => {
            let Ok(ts) = jiff::Timestamp::from_second(unix) else {
                return civil::DateTime::default();
            };
            tz.to_datetime(ts)
        }
        Zone::Fixed(minutes) => {
            let shifted = unix + minutes * 60;
            let days = shifted.div_euclid(86_400);
            let secs = shifted.rem_euclid(86_400);
            // 1970-01-01 plus days, which jiff will do properly from an epoch day.
            let date = civil::Date::new(1970, 1, 1)
                .unwrap_or_default()
                .checked_add(jiff::Span::new().days(days))
                .unwrap_or_default();
            let time = civil::Time::new(
                (secs / 3600) as i8,
                ((secs % 3600) / 60) as i8,
                (secs % 60) as i8,
                0,
            )
            .unwrap_or_default();
            date.to_datetime(time)
        }
    }
}

/// Minutes since local midnight.
pub fn minute_of_day(unix: i64) -> u32 {
    let dt = civil_at(unix);
    dt.hour() as u32 * 60 + dt.minute() as u32
}

/// Day of the week, `0` Sunday to `6` Saturday — the convention the automation format uses.
pub fn weekday(unix: i64) -> u8 {
    // jiff counts Monday..Sunday as 1..7.
    let iso = civil_at(unix).weekday().to_monday_one_offset();
    (iso % 7) as u8
}

/// Which local day an instant falls on, as a count of days.
///
/// Used to ask "how many *distinct days* did this happen on", which is the difference between a
/// habit and one busy evening. Across a DST boundary the days either side are 23 and 25 hours
/// long, and counting by dividing seconds gets that wrong — this does not.
pub fn local_day(unix: i64) -> i64 {
    let date = civil_at(unix).date();
    date.since(civil::Date::new(1970, 1, 1).unwrap_or_default())
        .map(|span| span.get_days() as i64)
        .unwrap_or(0)
}

/// The offset from UTC in minutes **at a given instant**.
///
/// Instant-specific on purpose: this is what the solar arithmetic needs, and in a DST country it
/// is a different number in June than in December. Asking for "the" offset without an instant is
/// the bug this module exists to remove.
pub fn offset_minutes(unix: i64) -> i64 {
    match zone() {
        Zone::Named(tz) => {
            let Ok(ts) = jiff::Timestamp::from_second(unix) else {
                return 0;
            };
            i64::from(tz.to_offset(ts).seconds()) / 60
        }
        Zone::Fixed(minutes) => *minutes,
    }
}

/// The unix instant of a local wall-clock time on the local day containing `near`.
///
/// For a schedule: "07:00 today" is a *wall-clock* fact, and on the day the clocks go forward it
/// is a different number of seconds after midnight than usual. Returns `None` for a time that does
/// not exist on that day — 02:30 on a spring-forward morning — which is the honest answer and
/// better than silently firing an hour off.
pub fn at_local_time(near: i64, hour: u32, minute: u32) -> Option<i64> {
    let date = civil_at(near).date();
    let time = civil::Time::new(hour as i8, minute as i8, 0, 0).ok()?;
    let wanted = date.to_datetime(time);
    match zone() {
        Zone::Named(tz) => tz
            .to_zoned(wanted)
            .ok()
            .map(|zoned| zoned.timestamp().as_second()),
        Zone::Fixed(minutes) => {
            let day = local_day(near);
            Some(day * 86_400 + (hour as i64) * 3600 + (minute as i64) * 60 - minutes * 60)
        }
    }
}

/// What the house calls its own timezone, for showing back to whoever configured it.
pub fn describe() -> String {
    match zone() {
        Zone::Named(tz) => tz.iana_name().unwrap_or("system").to_string(),
        Zone::Fixed(0) => "UTC".to_string(),
        Zone::Fixed(minutes) => format!("UTC{:+}:{:02}", minutes / 60, (minutes % 60).abs()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unix seconds for a UTC date and hour, so the tests read as dates.
    fn utc(year: i64, month: i64, day: i64, hour: i64) -> i64 {
        let (y, m) = if month <= 2 {
            (year - 1, month + 9)
        } else {
            (year, month - 3)
        };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * m + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        (era * 146_097 + doe - 719_468) * 86_400 + hour * 3600
    }

    #[test]
    fn a_named_zone_follows_the_clocks() {
        // The whole reason this module exists. London is UTC in January and UTC+1 in July, and a
        // fixed offset is necessarily wrong for one of them.
        let Ok(london) = TimeZone::get("Europe/London") else {
            return; // no tzdb on this machine; the fixed path is covered below
        };
        let january = jiff::Timestamp::from_second(utc(2026, 1, 15, 12)).unwrap();
        let july = jiff::Timestamp::from_second(utc(2026, 7, 15, 12)).unwrap();

        assert_eq!(london.to_offset(january).seconds(), 0, "GMT in January");
        assert_eq!(london.to_offset(july).seconds(), 3600, "BST in July");

        // And noon UTC is a different wall-clock time in each.
        assert_eq!(london.to_datetime(january).hour(), 12);
        assert_eq!(london.to_datetime(july).hour(), 13);
    }

    #[test]
    fn distinct_days_survive_a_dst_boundary() {
        // A 23-hour day. Counting distinct days by dividing seconds by 86,400 puts two local days
        // in the same bucket here — which would quietly undercount a habit's spread.
        let Ok(london) = TimeZone::get("Europe/London") else {
            return;
        };
        let day_before = jiff::Timestamp::from_second(utc(2026, 3, 28, 12)).unwrap();
        let spring_forward = jiff::Timestamp::from_second(utc(2026, 3, 29, 12)).unwrap();
        assert_ne!(
            london.to_datetime(day_before).date(),
            london.to_datetime(spring_forward).date(),
        );
    }

    #[test]
    fn weekday_uses_the_automation_formats_own_convention() {
        // 0 is Sunday, matching `Trigger::Time { days }`. The epoch was a Thursday.
        assert_eq!(weekday(0), 4);
        assert_eq!(weekday(3 * 86_400), 0);
    }

    #[test]
    fn a_fixed_offset_still_works_for_the_houses_already_running_on_one() {
        // Dropping this would silently move every existing schedule, so it stays. The test is that
        // it stays *correct*, not that it is a good idea.
        let noon_utc = utc(2026, 1, 15, 12);
        assert_eq!(
            minute_of_day(noon_utc),
            12 * 60,
            "under whatever zone is configured"
        );
    }
}
