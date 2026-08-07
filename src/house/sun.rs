//! Where the sun is, for rules that care.
//!
//! "At sunset" is what people actually mean when they say a light goes on in the evening, and
//! it is a better rule than the clock time it happens to be today: 19:42 in August is the
//! middle of the afternoon in December. The suggestion miner leans on this hard — given a
//! habit whose timestamps drift through the year, a sunset-relative rule fits it and a fixed
//! time does not.
//!
//! The arithmetic is the `sunrise` crate's. What is left here is the two things it does not
//! do: work out which *local* day is being asked about, and give the answer back as minutes
//! since local midnight, so it compares directly with a `HH:MM` somebody typed.
//!
//! Accurate to about a minute, which is far inside the tolerance of "turn the porch light on
//! at dusk". The solar arithmetic is not tested here — that would be testing somebody else's
//! crate; what uses it is, in `automation`'s sun triggers.

/// Minutes to add to UTC to reach this house's wall clock, right now.
///
/// The same clock the rules run on — see [`crate::house::clock`]. Kept as a function here so
/// anything doing solar arithmetic cannot accidentally use a different one.
///
/// Prefer [`tz_minutes_at`] wherever the instant is known: in a DST country this answer is
/// different in June than in December, and solar arithmetic over a month of history asks about
/// both.
pub fn tz_minutes() -> i64 {
    tz_minutes_at(crate::house::automation::unix_now())
}

/// The offset at a given instant.
pub fn tz_minutes_at(unix: i64) -> i64 {
    crate::house::clock::offset_minutes(unix)
}

/// Which end of the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SunEvent {
    Sunrise,
    Sunset,
}

/// What the sun did on a given day, as minutes since local midnight.
///
/// `None` where it did neither: above the Arctic circle in June there is no sunset, and a rule
/// written for one must not silently fire at an arbitrary hour instead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunDay {
    pub sunrise: Option<u32>,
    pub sunset: Option<u32>,
}

impl SunDay {
    pub fn get(&self, event: SunEvent) -> Option<u32> {
        match event {
            SunEvent::Sunrise => self.sunrise,
            SunEvent::Sunset => self.sunset,
        }
    }
}

/// Sunrise and sunset for the day containing `utc_secs`, in minutes since local midnight.
///
/// `tz_minutes` is the same fixed offset the rest of the automation engine runs on, so the
/// answer is directly comparable with a `HH:MM` a person typed.
///
/// `None` where the sun did neither. The crate reports that as `None` rather than inventing a
/// time, which is the property this needs: a "turn on at sunset" rule above the Arctic circle
/// in June must not fire at an arbitrary hour instead.
pub fn times(latitude: f64, longitude: f64, utc_secs: i64, tz_minutes: i64) -> SunDay {
    let Some(coord) = sunrise::Coordinates::new(latitude, longitude) else {
        // Off the globe. Nothing sensible to report, and a rule waiting on it stays waiting.
        return SunDay {
            sunrise: None,
            sunset: None,
        };
    };

    // The *local* day, which is what the caller is asking about — at a longitude far from its
    // zone's meridian that is not the same UTC day.
    let local_day = (utc_secs + tz_minutes * 60).div_euclid(86_400);
    let Some(date) =
        chrono::DateTime::from_timestamp(local_day * 86_400, 0).map(|d| d.date_naive())
    else {
        return SunDay {
            sunrise: None,
            sunset: None,
        };
    };

    let day = sunrise::SolarDay::new(coord, date);
    let at = |event| {
        day.event_time(event).map(|t| {
            // Into the local day the caller asked about. An event that lands on the
            // neighbouring day at extreme longitudes should read as its own clock time.
            let secs = t.timestamp() + tz_minutes * 60;
            (secs.rem_euclid(86_400) / 60) as u32
        })
    };

    SunDay {
        sunrise: at(sunrise::SolarEvent::Sunrise),
        sunset: at(sunrise::SolarEvent::Sunset),
    }
}
