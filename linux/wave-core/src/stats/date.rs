//! 日付と時間帯（chrono を使わずに、日付の計算だけを持つ）。

/// 1970-01-01 からの日数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day(pub i64);

impl Day {
    pub fn from_ymd(year: i64, month: i64, day: i64) -> Day {
        // Howard Hinnant の days_from_civil
        let y = if month <= 2 { year - 1 } else { year };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (month + 9) % 12;
        let doy = (153 * mp + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Day(era * 146097 + doe - 719468)
    }

    pub fn ymd(self) -> (i64, i64, i64) {
        let z = self.0 + 719468;
        let era = z.div_euclid(146097);
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        (if m <= 2 { y + 1 } else { y }, m, d)
    }

    /// 曜日（0 = 日曜）。
    pub fn weekday(self) -> i64 {
        (self.0 + 4).rem_euclid(7)
    }

    pub fn add(self, days: i64) -> Day {
        Day(self.0 + days)
    }

    pub fn year(self) -> i64 {
        self.ymd().0
    }

    pub fn month(self) -> i64 {
        self.ymd().1
    }

    /// "yyyyMMdd"
    pub fn key(self) -> String {
        let (y, m, d) = self.ymd();
        format!("{y:04}{m:02}{d:02}")
    }
}

pub fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// 端末の時間帯。ある時刻（UTC のミリ秒）の UTC からのずれ（秒）を返す。
pub trait Zone {
    fn offset_secs(&self, utc_ms: i64) -> i64;

    /// その日の日付（時間帯の暦）。
    fn day_of(&self, utc_ms: i64) -> Day {
        Day((utc_ms + self.offset_secs(utc_ms) * 1000).div_euclid(86_400_000))
    }

    /// その日の指定の時刻（時間帯の暦で hour 時）の UTC ミリ秒。
    fn at(&self, day: Day, hour: i64) -> i64 {
        let naive = day.0 * 86_400_000 + hour * 3_600_000;
        let guess = naive - self.offset_secs(naive) * 1000;
        naive - self.offset_secs(guess) * 1000
    }
}

pub struct Utc;

impl Zone for Utc {
    fn offset_secs(&self, _: i64) -> i64 {
        0
    }
}

/// 一定のずれ（秒）。
pub struct Fixed(pub i64);

impl Zone for Fixed {
    fn offset_secs(&self, _: i64) -> i64 {
        self.0
    }
}

/// ISO 8601（"2025-03-01T10:00:00.000Z"・"2024-05-01T10:00:00+09:00"）と、Spotify の通常版の "2025-11-23 08:12"（UTC とみなす）を UTC のミリ秒にする。
pub fn parse_time(text: &str) -> Option<i64> {
    let t = text.trim();
    let b = t.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |s: &str| s.parse::<i64>().ok();
    let (year, month, day) = (num(t.get(0..4)?)?, num(t.get(5..7)?)?, num(t.get(8..10)?)?);
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let mut rest = &t[10..];
    let (mut hour, mut minute, mut second, mut millis) = (0, 0, 0, 0);
    if let Some(r) = rest.strip_prefix(['T', ' ']) {
        let r = r.trim_start();
        let rb = r.as_bytes();
        if rb.len() < 5 || rb[2] != b':' {
            return None;
        }
        hour = num(r.get(0..2)?)?;
        minute = num(r.get(3..5)?)?;
        rest = &r[5..];
        if let Some(r) = rest.strip_prefix(':') {
            second = num(r.get(0..2)?)?;
            rest = &r[2..];
            if let Some(r) = rest.strip_prefix('.') {
                let digits: String = r.chars().take_while(char::is_ascii_digit).collect();
                let padded = format!("{digits:0<3}");
                millis = num(&padded[..3])?;
                rest = &r[digits.len()..];
            }
        }
    } else if !rest.is_empty() {
        return None;
    }
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let rest = rest.trim();
    let offset = match rest {
        "" | "Z" | "z" => 0,
        _ => {
            let sign = match rest.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let digits: String = rest[1..].chars().filter(char::is_ascii_digit).collect();
            if digits.len() < 2 {
                return None;
            }
            let h = num(&digits[..2])?;
            let m = if digits.len() >= 4 { num(&digits[2..4])? } else { 0 };
            sign * (h * 3600 + m * 60)
        }
    };
    Some(((Day::from_ymd(year, month, day).0 * 86_400 + hour * 3600 + minute * 60 + second) - offset) * 1000 + millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_round_trip() {
        let d = Day::from_ymd(2026, 11, 29);
        assert_eq!(d.ymd(), (2026, 11, 29));
        assert_eq!(d.weekday(), 0); // 日曜日
        assert_eq!(Day::from_ymd(1970, 1, 1), Day(0));
        assert_eq!(Day::from_ymd(2024, 2, 29).add(1).ymd(), (2024, 3, 1));
    }

    #[test]
    fn parses_iso_and_spotify_times() {
        assert_eq!(parse_time("2025-03-01T10:00:00.000Z"), Some(1_740_823_200_000));
        assert_eq!(parse_time("2025-03-01T19:00:00+09:00"), Some(1_740_823_200_000));
        assert_eq!(parse_time("2025-03-01 10:00"), Some(1_740_823_200_000));
        assert_eq!(parse_time("nope"), None);
    }

    #[test]
    fn local_midnight_uses_the_zone() {
        let jst = Fixed(9 * 3600);
        let day = Day::from_ymd(2026, 11, 29);
        assert_eq!(jst.at(day, 0), day.0 * 86_400_000 - 9 * 3_600_000);
        assert_eq!(jst.day_of(jst.at(day, 0)), day);
        assert_eq!(jst.day_of(jst.at(day, 0) - 1), day.add(-1));
    }
}
