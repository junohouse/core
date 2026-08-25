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
use std::sync::{OnceLock, RwLock};

/// The house's timezone, resolved once.
///
/// `OnceLock` because this is read on every schedule tick and every solar calculation, and
/// parsing an IANA name each time would be silly. A controller that moves house restarts.
/// Where a house is, unless it says otherwise.
///
/// A stated default rather than UTC. Every house is somewhere, and a clock that is wrong by a
/// whole number of hours is the failure that hides — the schedules still run, just not when
/// anybody meant.
pub const DEFAULT_ZONE: &str = "America/New_York";

fn configured_zone() -> &'static RwLock<Zone> {
    static ZONE: OnceLock<RwLock<Zone>> = OnceLock::new();
    ZONE.get_or_init(|| RwLock::new(Zone::from_env()))
}

fn zone() -> Zone {
    configured_zone()
        .read()
        .expect("house clock lock was poisoned")
        .clone()
}

/// How the house works out its own wall clock.
#[derive(Debug, Clone)]
enum Zone {
    /// A real timezone, with its own history of when the clocks changed.
    Named(TimeZone),
    /// A fixed offset in minutes. Kept because houses already run on it, and dropping it would
    /// silently move every existing schedule by an hour.
    Fixed(i64),
}

/// Change the live house clock to an IANA time zone.
///
/// This is deliberately runtime-configurable: a settings panel that merely writes an environment
/// variable for the next reboot leaves today's schedules wrong. The chosen name is persisted in
/// the project by the caller and applied again during restore.
pub fn configure(name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("timezone is required".into());
    }
    let timezone = TimeZone::get(name).map_err(|error| {
        format!("`{name}` is not an IANA timezone like America/Los_Angeles: {error}")
    })?;
    *configured_zone()
        .write()
        .map_err(|_| "house clock lock was poisoned".to_string())? = Zone::Named(timezone);
    Ok(())
}

/// Return to the process configuration for an older/imported project with no stored zone.
pub fn reset() {
    if let Ok(mut current) = configured_zone().write() {
        *current = Zone::from_env();
    }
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
                    Err(e) => tracing::warn!(
                        "`{name}` is not a timezone ({e}) — falling back; set JUNO_TZ to an \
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
        // The stated default, ahead of the machine's own zone — which is not the obvious order
        // and is the right one.
        //
        // `TimeZone::try_system` reads /etc/localtime, and on a machine where that resolves to a
        // *current offset* rather than a zone with history, every past timestamp is read through
        // today's offset. A January evening then comes back an hour late because the reader is
        // standing in August. That is not a hypothetical: it is what made a routine mined at 7am
        // describe itself as 8am, silently, with nothing to show for it but a rule firing an hour
        // wrong all winter.
        //
        // A named zone from the bundled tzdb has the whole DST history and cannot do that. So the
        // order is: what the operator said, then a real place, and the machine only if the name
        // will not resolve at all. An installation somewhere else sets JUNO_TZ, which now works.
        if let Ok(tz) = TimeZone::get(DEFAULT_ZONE) {
            return Zone::Named(tz);
        }
        match TimeZone::try_system() {
            Ok(tz) => Zone::Named(tz),
            Err(_) => Zone::Fixed(0),
        }
    }
}

/// The local wall-clock time at a unix instant, in the house's zone.
fn civil_at(unix: i64) -> civil::DateTime {
    civil_at_in(&zone(), unix)
}

/// As [`civil_at`], against a zone given explicitly.
///
/// Exists because the ambient zone is a process-wide `OnceLock`, which makes anything built on
/// it untestable: a test asserting "the epoch was a Thursday" is really asserting "this machine
/// is set to UTC", and it passes or fails on where the developer lives rather than on whether
/// the code is right.
fn civil_at_in(zone: &Zone, unix: i64) -> civil::DateTime {
    match zone {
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
    minute_of_day_in(&zone(), unix)
}

fn minute_of_day_in(zone: &Zone, unix: i64) -> u32 {
    let dt = civil_at_in(zone, unix);
    dt.hour() as u32 * 60 + dt.minute() as u32
}

/// Day of the week, `0` Sunday to `6` Saturday — the convention the automation format uses.
pub fn weekday(unix: i64) -> u8 {
    weekday_in(&zone(), unix)
}

fn weekday_in(zone: &Zone, unix: i64) -> u8 {
    // jiff counts Monday..Sunday as 1..7.
    let iso = civil_at_in(zone, unix).weekday().to_monday_one_offset();
    (iso % 7) as u8
}

/// Which local day an instant falls on, as a count of days.
///
/// Used to ask "how many *distinct days* did this happen on", which is the difference between a
/// habit and one busy evening. Across a DST boundary the days either side are 23 and 25 hours
/// long, and counting by dividing seconds gets that wrong — this does not.
pub fn local_day(unix: i64) -> i64 {
    local_day_in(&zone(), unix)
}

fn local_day_in(zone: &Zone, unix: i64) -> i64 {
    let date = civil_at_in(zone, unix).date();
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
    match &zone() {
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
    at_local_time_in(&zone(), near, hour, minute)
}

fn at_local_time_in(zone: &Zone, near: i64, hour: u32, minute: u32) -> Option<i64> {
    let date = civil_at_in(zone, near).date();
    let time = civil::Time::new(hour as i8, minute as i8, 0, 0).ok()?;
    let wanted = date.to_datetime(time);
    match zone {
        Zone::Named(tz) => {
            let zoned = tz.to_zoned(wanted).ok()?;
            // Jiff's compatible conversion moves a civil time in a DST gap forward by the gap.
            // That is useful for calendar arithmetic, but an alarm for 02:30 must not become a
            // surprise 03:30 alarm. Reject any conversion that changed the requested wall time.
            (zoned.datetime() == wanted).then(|| zoned.timestamp().as_second())
        }
        Zone::Fixed(minutes) => {
            let day = local_day_in(zone, near);
            Some(day * 86_400 + (hour as i64) * 3600 + (minute as i64) * 60 - *minutes * 60)
        }
    }
}

/// The next occurrence of a local wall-clock time after `now`.
///
/// A spoken “at 9” means today when 9 has not happened and tomorrow otherwise. Walking local
/// dates through [`at_local_time`] also gives DST its honest behavior: a nonexistent spring-forward
/// time is skipped, while an ambiguous fall-back time resolves the same way as ordinary schedules.
pub fn next_local_time(now: i64, hour: u32, minute: u32) -> Option<i64> {
    next_local_time_in(&zone(), now, hour, minute)
}

fn next_local_time_in(zone: &Zone, now: i64, hour: u32, minute: u32) -> Option<i64> {
    if hour > 23 || minute > 59 {
        return None;
    }
    // Anchor later probes at local noon. Adding one elapsed day to noon lands at 11:00–13:00 on
    // the next local date even across DST, so it cannot accidentally skip tomorrow near midnight.
    let noon = at_local_time_in(zone, now, 12, 0).unwrap_or(now);
    for days in 0..=2 {
        let near = if days == 0 {
            now
        } else {
            noon.saturating_add(i64::from(days) * 86_400)
        };
        if let Some(candidate) = at_local_time_in(zone, near, hour, minute)
            && candidate > now
        {
            return Some(candidate);
        }
    }
    None
}

/// What the house calls its own timezone, for showing back to whoever configured it.
pub fn describe() -> String {
    match &zone() {
        Zone::Named(tz) => tz.iana_name().unwrap_or("system").to_string(),
        Zone::Fixed(0) => "UTC".to_string(),
        Zone::Fixed(minutes) => format!("UTC{:+}:{:02}", minutes / 60, (minutes % 60).abs()),
    }
}

/// The current local wall clock, including date and timezone, for whole-house reasoning.
///
/// The timezone name alone is not time context. The hosted prompt used to say “The clock here:
/// America/Los_Angeles”, leaving the model to guess the hour despite asking it to choose a night
/// level. Keep this out of the cache-stable local prompt, but make the accuracy tier's volatile
/// house card tell the truth down to the minute.
pub fn describe_now() -> String {
    describe_at(jiff::Timestamp::now().as_second())
}

fn describe_at(unix: i64) -> String {
    let local = civil_at(unix);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} {}",
        local.year(),
        local.month(),
        local.day(),
        local.hour(),
        local.minute(),
        describe(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unix seconds for a UTC date and hour, so the tests read as dates.
    fn utc(year: i16, month: i8, day: i8, hour: i8) -> i64 {
        civil::date(year, month, day)
            .at(hour, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp()
            .as_second()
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

    /// Pinned to UTC rather than the ambient zone. "The epoch was a Thursday" is only true in
    /// UTC — in New York it was still Wednesday evening — so the ambient version of this test
    /// asserted where the developer lives.
    #[test]
    fn weekday_uses_the_automation_formats_own_convention() {
        let utc = Zone::Named(TimeZone::UTC);
        // 0 is Sunday, matching `Trigger::Time { days }`.
        assert_eq!(weekday_in(&utc, 0), 4, "the epoch was a Thursday, in UTC");
        assert_eq!(weekday_in(&utc, 3 * 86_400), 0);
    }

    /// The same instant, read in the zone a house is actually in.
    #[test]
    fn weekday_is_the_local_day_not_the_utc_one() {
        let ny = Zone::Named(TimeZone::get(DEFAULT_ZONE).unwrap());
        // 1970-01-01 00:00 UTC is 1969-12-31 19:00 in New York — still Wednesday. A schedule
        // that fires "on Thursday" must mean the household's Thursday.
        assert_eq!(weekday_in(&ny, 0), 3);
    }

    #[test]
    fn a_fixed_offset_still_works_for_the_houses_already_running_on_one() {
        // Dropping this would silently move every existing schedule, so it stays. The test is that
        // it stays *correct*, not that it is a good idea.
        let noon_utc = utc(2026, 1, 15, 12);
        assert_eq!(minute_of_day_in(&Zone::Fixed(0), noon_utc), 12 * 60);
        // Five hours behind: noon UTC is 07:00 in New York in January.
        assert_eq!(minute_of_day_in(&Zone::Fixed(-300), noon_utc), 7 * 60);
    }

    /// The default is a place, not UTC. A clock that is wrong by a whole number of hours is the
    /// failure that hides: the schedules still run, just not when anybody meant.
    #[test]
    fn the_default_zone_is_a_real_place() {
        assert!(
            TimeZone::get(DEFAULT_ZONE).is_ok(),
            "{DEFAULT_ZONE} should resolve"
        );
        let ny = Zone::Named(TimeZone::get(DEFAULT_ZONE).unwrap());
        // January is EST, five hours behind.
        assert_eq!(minute_of_day_in(&ny, utc(2026, 1, 15, 12)), 7 * 60);
        // July is EDT, four. The whole reason a named zone beats a fixed offset.
        assert_eq!(minute_of_day_in(&ny, utc(2026, 7, 15, 12)), 8 * 60);
    }

    #[test]
    fn next_wall_clock_time_uses_today_then_tomorrow() {
        let ny = Zone::Named(TimeZone::get(DEFAULT_ZONE).unwrap());

        // 08:00 EDT: today's 09:00 is one hour away.
        let morning = utc(2026, 8, 25, 12);
        assert_eq!(
            next_local_time_in(&ny, morning, 9, 0),
            Some(utc(2026, 8, 25, 13))
        );

        // 10:00 EDT: 09:00 now means tomorrow morning.
        let late = utc(2026, 8, 25, 14);
        assert_eq!(
            next_local_time_in(&ny, late, 9, 0),
            Some(utc(2026, 8, 26, 13))
        );
        assert_eq!(next_local_time_in(&ny, morning, 24, 0), None);
    }

    #[test]
    fn next_wall_clock_time_skips_a_nonexistent_dst_time() {
        let ny = Zone::Named(TimeZone::get(DEFAULT_ZONE).unwrap());
        // Saturday evening before the 2026 spring-forward. Sunday 02:30 never exists, so the
        // next honest 02:30 is Monday (06:30 UTC at UTC-4).
        let saturday_evening = utc(2026, 3, 8, 1);
        let expected = utc(2026, 3, 9, 6) + 30 * 60;
        assert_eq!(
            next_local_time_in(&ny, saturday_evening, 2, 30),
            Some(expected)
        );
    }
}
