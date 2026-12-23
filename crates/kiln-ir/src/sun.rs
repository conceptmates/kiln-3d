//! Where the sun stands: from a place on Earth and a moment, after the solar calculator of the U.S. National Oceanic and
//! Atmospheric Administration (public domain; Jean Meeus, Astronomical Algorithms). Good to about 0.01 degrees from 1901 to 2099.
//!
//! Degrees everywhere; north and east are positive; directions go from north (0) over east (90). Moments are seconds since
//! 1970-01-01 00:00 UTC, days are days since then.

const DAY: f64 = 86400.0;

/// The day of a date in the Gregorian calendar; `None` when there is no such day.
///
/// ```
/// use kiln_ir::sun::{date, day};
/// assert_eq!(day(1970, 1, 2), Some(1));
/// assert_eq!(day(2027, 2, 29), None);
/// assert_eq!(date(day(2028, 2, 29).unwrap()), (2028, 2, 29));
/// ```
pub fn day(y: i32, m: u32, d: u32) -> Option<i64> {
    if !(1..=12).contains(&m) || d == 0 {
        return None;
    }
    // years from March on, so that the leap day is the last one
    let (yy, mm) = if m > 2 { (i64::from(y), i64::from(m) - 3) } else { (i64::from(y) - 1, i64::from(m) + 9) };
    let n = 365 * yy + yy.div_euclid(4) - yy.div_euclid(100) + yy.div_euclid(400) + (153 * mm + 2) / 5 + i64::from(d) - 1 - 719_468;
    (date(n) == (y, m, d)).then_some(n)
}

/// Year, month and day of a day.
pub fn date(day: i64) -> (i32, u32, u32) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    ((yoe + era * 400 + i64::from(m <= 2)) as i32, m as u32, (doy - (153 * mp + 2) / 5 + 1) as u32)
}

fn sin(d: f64) -> f64 {
    d.to_radians().sin()
}
fn cos(d: f64) -> f64 {
    d.to_radians().cos()
}

/// The sun's declination and the equation of time in minutes.
fn orbit(t: f64) -> (f64, f64) {
    let c = (t / DAY + 2_440_587.5 - 2_451_545.0) / 36_525.0;
    let mean = (280.46646 + c * (36_000.76983 + c * 0.0003032)).rem_euclid(360.0);
    let anomaly = 357.52911 + c * (35_999.05029 - 0.0001537 * c);
    let ecc = 0.016708634 - c * (0.000042037 + 0.0000001267 * c);
    let center = sin(anomaly) * (1.914602 - c * (0.004817 + 0.000014 * c)) + sin(2.0 * anomaly) * (0.019993 - 0.000101 * c) + sin(3.0 * anomaly) * 0.000289;
    let node = 125.04 - 1934.136 * c;
    let long = mean + center - 0.00569 - 0.00478 * sin(node);
    let tilt = 23.0 + (26.0 + (21.448 - c * (46.815 + c * (0.00059 - c * 0.001813))) / 60.0) / 60.0 + 0.00256 * cos(node);
    let y = (0.5 * tilt).to_radians().tan().powi(2);
    let time = y * sin(2.0 * mean) - 2.0 * ecc * sin(anomaly) + 4.0 * ecc * y * sin(anomaly) * cos(2.0 * mean)
        - 0.5 * y * y * sin(4.0 * mean)
        - 1.25 * ecc * ecc * sin(2.0 * anomaly);
    ((sin(tilt) * sin(long)).asin().to_degrees(), 4.0 * time.to_degrees())
}

/// Height and direction of the sun's middle, as if there were no air.
///
/// ```
/// use kiln_ir::sun::{at, day};
/// let t = day(2027, 3, 21).unwrap() as f64 * 86400.0 + 17.5 * 3600.0;
/// let (height, direction) = at(51.51, -0.13, t);
/// assert!((height - 6.118).abs() < 0.01 && (direction - 262.815).abs() < 0.01);
/// ```
pub fn at(lat: f64, lon: f64, t: f64) -> (f64, f64) {
    let (decl, eq) = orbit(t);
    let minutes = t.rem_euclid(DAY) / 60.0 + eq + 4.0 * lon;
    let hour = minutes / 4.0 - 180.0;
    let up = sin(lat) * sin(decl) + cos(lat) * cos(decl) * cos(hour);
    let north = cos(lat) * sin(decl) - sin(lat) * cos(decl) * cos(hour);
    let east = -cos(decl) * sin(hour);
    (up.clamp(-1.0, 1.0).asin().to_degrees(), east.atan2(north).to_degrees().rem_euclid(360.0))
}

/// The height at which the sun is seen: the air bends its light, by half a degree at the horizon.
///
/// ```
/// use kiln_ir::sun::seen;
/// assert!((seen(-0.575) - 0.0).abs() < 0.03 && (seen(10.0) - 10.09).abs() < 0.01 && seen(90.0) == 90.0);
/// ```
pub fn seen(height: f64) -> f64 {
    let h = height;
    let tan = h.to_radians().tan();
    let seconds = if h > 85.0 {
        0.0
    } else if h > 5.0 {
        58.1 / tan - 0.07 / tan.powi(3) + 0.000086 / tan.powi(5)
    } else if h > -0.575 {
        1735.0 + h * (-518.2 + h * (103.4 + h * (-12.79 + h * 0.711)))
    } else {
        -20.772 / tan
    };
    h + seconds / 3600.0
}

/// The moment the sun stands highest on a local day.
///
/// ```
/// use kiln_ir::sun::{at, day, noon};
/// let d = day(2026, 12, 21).unwrap();
/// let t = noon(-33.87, 151.21, d);
/// assert!((at(-33.87, 151.21, t).0 - 79.6).abs() < 0.1);
/// // 12:53 by the clocks of Sydney, 11 hours ahead
/// assert!(((t - d as f64 * 86400.0) / 3600.0 + 11.0 - 12.88).abs() < 0.02);
/// ```
pub fn noon(lat: f64, lon: f64, day: i64) -> f64 {
    let mid = |t: f64| day as f64 * DAY + (720.0 - 4.0 * lon - orbit(t).1) * 60.0;
    let t = mid(mid(day as f64 * DAY + 0.5 * DAY));
    // the declination moves too: near the poles the highest moment is a little off
    let (mut a, mut b) = (t - 3600.0, t + 3600.0);
    for _ in 0..40 {
        let (l, r) = (a + (b - a) / 3.0, b - (b - a) / 3.0);
        if at(lat, lon, l).0 < at(lat, lon, r).0 { a = l } else { b = r }
    }
    0.5 * (a + b)
}

/// When the sun passes `height` (without air) on a local day, before noon or after it; else the highest or lowest it gets, and when.
///
/// ```
/// use kiln_ir::sun::{day, passes, RISE};
/// let clock = |t: f64, zone: f64| (((t / 3600.0 + zone).rem_euclid(24.0)) * 60.0).round() as i32;
/// let d = day(2026, 7, 4).unwrap();
/// let up = passes(40.71, -74.01, d, RISE, true).unwrap();
/// let down = passes(40.71, -74.01, d, RISE, false).unwrap();
/// // 05:30 and 20:30 by the clocks of New York
/// assert!((clock(up, -4.0) - 330).abs() <= 1 && (clock(down, -4.0) - 1230).abs() <= 1);
/// // the polar night
/// let (highest, _) = passes(69.65, 18.96, day(2026, 12, 21).unwrap(), RISE, true).unwrap_err();
/// assert!((highest + 3.1).abs() < 0.1);
/// ```
pub fn passes(lat: f64, lon: f64, day: i64, height: f64, before: bool) -> Result<f64, (f64, f64)> {
    let top = noon(lat, lon, day);
    let low = top + if before { -0.5 } else { 0.5 } * DAY;
    let h = |t: f64| at(lat, lon, t).0;
    if h(top) < height {
        return Err((h(top), top));
    }
    if h(low) > height {
        return Err((h(low), low));
    }
    let (mut a, mut b) = (low, top);
    for _ in 0..50 {
        let m = 0.5 * (a + b);
        if h(m) < height { a = m } else { b = m }
    }
    Ok(0.5 * (a + b))
}

/// Where the sun's middle stands without air when its upper edge is seen on the horizon: sunrise and sunset.
pub const RISE: f64 = -0.833;

#[cfg(test)]
mod tests {
    use super::*;

    /// Against JPL Horizons and the U.S. Naval Observatory.
    #[test]
    fn three_places() {
        for (lat, lon, d, utc, want, zone, rise) in [
            (51.51, -0.13, (2027, 3, 21), 17.5, (6.118, 262.815), 0.0, ("06:02", "18:15")),
            (-33.87, 151.21, (2026, 12, 21), 8.0, (11.469, 249.355), 11.0, ("05:41", "20:05")),
            (40.71, -74.01, (2026, 7, 4), 13.25, (39.793, 92.880), -4.0, ("05:30", "20:30")),
        ] {
            let d = day(d.0, d.1, d.2).unwrap();
            let (h, a) = at(lat, lon, d as f64 * DAY + utc * 3600.0);
            assert!((h - want.0).abs() < 0.01 && (a - want.1).abs() < 0.01, "{lat}: {h} {a}, not {want:?}");
            for (before, want) in [(true, rise.0), (false, rise.1)] {
                let t = passes(lat, lon, d, RISE, before).unwrap() + zone * 3600.0;
                let m = (t.rem_euclid(DAY) / 60.0).round() as i32;
                let w: Vec<i32> = want.split(':').map(|x| x.parse().unwrap()).collect();
                assert!((m - w[0] * 60 - w[1]).abs() <= 1, "{lat}: {}:{:02}, not {want}", m / 60, m % 60);
            }
        }
    }

    #[test]
    fn every_day_is_its_date() {
        let (mut y, mut n) = (1901, day(1901, 1, 1).unwrap());
        while y < 2100 {
            let (a, m, d) = date(n);
            assert_eq!(day(a, m, d), Some(n));
            (y, n) = (a, n + 1);
        }
        assert_eq!(day(2100, 2, 29), None);
        assert_eq!(day(2000, 2, 29).map(date), Some((2000, 2, 29)));
    }
}
