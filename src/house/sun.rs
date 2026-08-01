//! Where the sun is, for rules that care.
//!
//! "At sunset" is what people actually mean when they say a light goes on in the evening, and
//! it is a better rule than the clock time it happens to be today: 19:42 in August is the
//! middle of the afternoon in December. The suggestion miner leans on this hard — given a
//! habit whose timestamps drift through the year, a sunset-relative rule fits it and a fixed
//! time does not.
//!
//! Pure arithmetic, no dependency and no data file. The NOAA sunrise equation is accurate to
//! about a minute, which is far inside the tolerance of "turn the porch light on at dusk".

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

/// Degrees below the horizon at which the sun counts as risen or set: the standard 0.833°,
/// which is the sun's own radius plus atmospheric refraction. This is why sunset is a couple of
/// minutes after the geometric one, and why using 0 here would be visibly early.
const HORIZON: f64 = -0.833;

/// Earth's axial tilt.
const OBLIQUITY: f64 = 23.4397;

/// Sunrise and sunset for the day containing `utc_secs`, in minutes since local midnight.
///
/// `tz_minutes` is the same fixed offset the rest of the automation engine runs on, so the
/// answer is directly comparable with a `HH:MM` a person typed.
pub fn times(latitude: f64, longitude: f64, utc_secs: i64, tz_minutes: i64) -> SunDay {
    // Work from local noon rather than local midnight: the day's declination is what we want,
    // and asking at midnight straddles two of them.
    let local_day = (utc_secs + tz_minutes * 60).div_euclid(86_400);
    let noon_utc = local_day * 86_400 + 43_200 - tz_minutes * 60;

    // Julian day. The unix epoch is JD 2440587.5.
    let jd = noon_utc as f64 / 86_400.0 + 2_440_587.5;

    // Whole days since J2000, with the leap-second fudge the algorithm carries.
    //
    // The rounding is not cosmetic. This has to be a *day count*, because every term below is a
    // function of the day and `j_star` is then treated as an absolute Julian date again at the
    // end. Leaving the fraction in — the eleven-hundred hours that `noon_utc` is — carried
    // straight through to the answer and put every sunrise an hour early, which reads exactly
    // like a timezone bug and is not one.
    let n = (jd - 2_451_545.0 + 0.0008).round();
    // Mean solar time at this longitude. Subtracted with `longitude` east-positive, which is
    // the convention the rest of this signature uses.
    let j_star = n - longitude / 360.0;

    let mean_anomaly = (357.5291 + 0.98560028 * j_star).rem_euclid(360.0);
    let m = mean_anomaly.to_radians();
    // Equation of the centre: the Earth's orbit is an ellipse, so the sun runs early in
    // January and late in July. Leaving this out is a fifteen-minute error at the solstices.
    let centre = 1.9148 * m.sin() + 0.0200 * (2.0 * m).sin() + 0.0003 * (3.0 * m).sin();
    let ecliptic_longitude = (mean_anomaly + centre + 180.0 + 102.9372).rem_euclid(360.0);
    let lambda = ecliptic_longitude.to_radians();

    let solar_noon = 2_451_545.0 + j_star + 0.0053 * m.sin() - 0.0069 * (2.0 * lambda).sin();
    let declination = (lambda.sin() * OBLIQUITY.to_radians().sin()).asin();

    let phi = latitude.to_radians();
    let numerator = HORIZON.to_radians().sin() - phi.sin() * declination.sin();
    let denominator = phi.cos() * declination.cos();
    let cos_hour_angle = numerator / denominator;

    // The sun neither rises nor sets: polar summer or polar winter. Which one is decided by
    // the sign, and reporting the wrong one would put a "turn on at sunset" rule at noon.
    if !(-1.0..=1.0).contains(&cos_hour_angle) {
        return SunDay {
            sunrise: None,
            sunset: None,
        };
    }

    let hour_angle = cos_hour_angle.acos().to_degrees();
    let to_local_minutes = |julian: f64| -> Option<u32> {
        let secs = ((julian - 2_440_587.5) * 86_400.0).round() as i64 + tz_minutes * 60;
        // Clamp into the local day the caller asked about. A sunrise that lands on the
        // neighbouring day at extreme longitudes should read as its own clock time, not wrap
        // to something in the small hours.
        Some((secs.rem_euclid(86_400) / 60) as u32)
    };

    SunDay {
        sunrise: to_local_minutes(solar_noon - hour_angle / 360.0),
        sunset: to_local_minutes(solar_noon + hour_angle / 360.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unix seconds for a date at 00:00 UTC, so the tests read as dates.
    fn utc(year: i64, month: i64, day: i64) -> i64 {
        // Days from the epoch to a civil date. Howard Hinnant's algorithm, which is short
        // enough to inline and avoids a date dependency in a test.
        let (y, m) = if month <= 2 {
            (year - 1, month + 9)
        } else {
            (year, month - 3)
        };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * m + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        (era * 146_097 + doe - 719_468) * 86_400
    }

    fn hhmm(minutes: Option<u32>) -> String {
        match minutes {
            Some(m) => format!("{:02}:{:02}", m / 60, m % 60),
            None => "—".into(),
        }
    }

    /// Within a minute of a published time. Almanacs round differently and assume a slightly
    /// different refraction, so demanding an exact string would be testing their arithmetic
    /// rather than ours — but an hour out is a bug, and this catches that.
    fn close(got: Option<u32>, want: &str, label: &str) {
        let minutes = got.unwrap_or_else(|| panic!("{label}: the sun did neither"));
        let (h, m) = want.split_once(':').expect("HH:MM");
        let expected: u32 = h.parse::<u32>().unwrap() * 60 + m.parse::<u32>().unwrap();
        let off = (minutes as i64 - expected as i64).abs();
        assert!(off <= 1, "{label}: got {} want {want}", hhmm(got));
    }

    #[test]
    fn four_cities_at_the_solstices() {
        // Both hemispheres and both ends of the year, because the terms that are easy to get
        // wrong — the declination's sign, the longitude's sign, the day count — each fail on
        // only some of these. Published local times for 2026.
        let june = utc(2026, 6, 21);
        let december = utc(2026, 12, 21);

        let london_june = times(51.5074, -0.1278, june, 60);
        close(london_june.sunrise, "04:43", "London, June");
        close(london_june.sunset, "21:21", "London, June");

        let london_december = times(51.5074, -0.1278, december, 0);
        close(london_december.sunrise, "08:04", "London, December");
        close(london_december.sunset, "15:53", "London, December");

        // A big western longitude: gets the sign of the longitude term wrong by fourteen hours
        // if it is the wrong way round.
        let new_york = times(40.7128, -74.0060, june, -240);
        close(new_york.sunrise, "05:25", "New York, June");
        close(new_york.sunset, "20:31", "New York, June");

        // Southern hemisphere, far east: June is midwinter here, so a sign error in the
        // declination shows up as a long day instead of a short one.
        let sydney = times(-33.8688, 151.2093, june, 600);
        close(sydney.sunrise, "07:00", "Sydney, June");
        close(sydney.sunset, "16:54", "Sydney, June");
    }

    #[test]
    fn the_equator_is_boring_all_year() {
        // Six-ish in the morning and six-ish at night, whatever the month — which is the
        // sanity check that the declination term has the right sign.
        for month in [1, 4, 7, 10] {
            let day = times(0.0, 0.0, utc(2026, month, 15), 0);
            let sunrise = day.sunrise.expect("the sun rises on the equator");
            let sunset = day.sunset.expect("and sets");
            assert!(
                (5 * 60..7 * 60).contains(&sunrise),
                "month {month}: {sunrise}"
            );
            assert!(
                (17 * 60..19 * 60).contains(&sunset),
                "month {month}: {sunset}"
            );
        }
    }

    #[test]
    fn the_arctic_summer_has_no_sunset() {
        // Tromsø in June. A rule that waits for sunset here must wait forever rather than
        // firing at whatever hour the arithmetic happened to produce.
        let midnight_sun = times(69.65, 18.96, utc(2026, 6, 21), 120);
        assert_eq!(midnight_sun.sunset, None);
        assert_eq!(midnight_sun.sunrise, None);

        // And the same place in September behaves normally again.
        let autumn = times(69.65, 18.96, utc(2026, 9, 21), 120);
        assert!(autumn.sunset.is_some());
    }

    #[test]
    fn sunset_moves_through_the_year_which_is_the_whole_point() {
        let at = |month| {
            times(51.5074, -0.1278, utc(2026, month, 15), 0)
                .sunset
                .unwrap()
        };
        // Nearly five hours between the December and June sunsets in London. A habit fitted to
        // a fixed clock time is wrong by that much half the year.
        assert!(at(6) - at(12) > 4 * 60, "{} vs {}", at(6), at(12));
    }
}
