//! Timestamps: milliseconds since the Unix epoch, with RFC 3339 rendering.

use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(pub i64);

pub fn now() -> Timestamp {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    Timestamp(d.as_millis() as i64)
}

/// Days since 1970-01-01 -> (year, month, day). Howard Hinnant's algorithm.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

impl Timestamp {
    pub fn from_millis(ms: i64) -> Timestamp {
        Timestamp(ms)
    }

    pub fn millis(&self) -> i64 {
        self.0
    }

    pub fn to_rfc3339(&self) -> String {
        let secs = self.0.div_euclid(1000);
        let ms = self.0.rem_euclid(1000);
        let days = secs.div_euclid(86400);
        let rem = secs.rem_euclid(86400);
        let (y, m, d) = civil_from_days(days);
        let hh = rem / 3600;
        let mm = (rem % 3600) / 60;
        let ss = rem % 60;
        if ms == 0 {
            format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, m, d, hh, mm, ss)
        } else {
            format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
                y, m, d, hh, mm, ss, ms
            )
        }
    }

    pub fn from_rfc3339(s: &str) -> Result<Timestamp> {
        let s = s.trim();
        let bytes = s.as_bytes();
        if bytes.len() < 19 {
            return Err(Error::Invalid(format!("bad timestamp: {}", s)));
        }
        let y: i64 = s[0..4]
            .parse()
            .map_err(|_| Error::Invalid(format!("bad year: {}", s)))?;
        let m: u32 = s[5..7]
            .parse()
            .map_err(|_| Error::Invalid(format!("bad month: {}", s)))?;
        let d: u32 = s[8..10]
            .parse()
            .map_err(|_| Error::Invalid(format!("bad day: {}", s)))?;
        let hh: i64 = s[11..13]
            .parse()
            .map_err(|_| Error::Invalid(format!("bad hour: {}", s)))?;
        let mm: i64 = s[14..16]
            .parse()
            .map_err(|_| Error::Invalid(format!("bad minute: {}", s)))?;
        let ss: i64 = s[17..19]
            .parse()
            .map_err(|_| Error::Invalid(format!("bad second: {}", s)))?;
        let mut ms: i64 = 0;
        if bytes.len() > 20 && bytes[19] == b'.' {
            let mut end = 20;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            let frac = &s[20..end];
            let mut f = frac.to_string();
            while f.len() < 3 {
                f.push('0');
            }
            ms = f[..3]
                .parse()
                .map_err(|_| Error::Invalid(format!("bad millis: {}", s)))?;
        }
        let days = days_from_civil(y, m, d);
        let secs = days * 86400 + hh * 3600 + mm * 60 + ss;
        Ok(Timestamp(secs * 1000 + ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_roundtrip() {
        let t = Timestamp::from_millis(0);
        assert_eq!(t.to_rfc3339(), "1970-01-01T00:00:00Z");
        assert_eq!(Timestamp::from_rfc3339("1970-01-01T00:00:00Z").unwrap(), t);
    }

    #[test]
    fn known_date() {
        let t = Timestamp::from_rfc3339("2026-12-27T18:35:00Z").unwrap();
        assert_eq!(t.to_rfc3339(), "2026-12-27T18:35:00Z");
        assert_eq!(t.millis(), 1_798_396_500_000);
    }

    #[test]
    fn fractional_seconds() {
        let t = Timestamp::from_rfc3339("2026-01-02T03:04:05.123Z").unwrap();
        assert_eq!(t.millis() % 1000, 123);
        assert_eq!(t.to_rfc3339(), "2026-01-02T03:04:05.123Z");
    }

    #[test]
    fn ordering() {
        assert!(Timestamp::from_millis(2) > Timestamp::from_millis(1));
    }
}
