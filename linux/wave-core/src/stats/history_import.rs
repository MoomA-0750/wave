//! YouTube Music の再生履歴（全端末ぶん）を聴取ログに取り込む。履歴の区切りは「今日」「昨日」「今週」のように大まかなので、
//! 日付は区切りから決める（今日・昨日・曜日は正確、今週・先週・月・年は区切りの真ん中あたり）。聴いた秒数は曲の長さ（分からなければ 180 秒）。
//! この端末が自分で記録した同じ曲の同じ日は、二重に数えないよう取り込まない。

use std::collections::{HashMap, HashSet};

use regex::Regex;

use super::date::{Day, Zone, days_in_month};
use super::{ListenEntry, SOURCE_YOUTUBE_MUSIC};
use crate::music::models::Song;

pub const DEVICE_ID: &str = "youtube-history";
const UNKNOWN_SECONDS: u32 = 180;

const WEEKDAYS: [&str; 7] = ["日曜日", "月曜日", "火曜日", "水曜日", "木曜日", "金曜日", "土曜日"];
const WEEKDAYS_EN: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// 区切りの題から日付を決める。決められなければ None。
pub fn day_of(title: Option<&str>, today: Day) -> Option<Day> {
    let t = title?.trim();
    if t.is_empty() {
        return None;
    }
    match t {
        "今日" | "Today" => return Some(today),
        "昨日" | "Yesterday" => return Some(today.add(-1)),
        "今週" | "This week" => return Some(today.add(-3)),
        "先週" | "Last week" => return Some(today.add(-10)),
        "今月" | "This month" => return Some(today.add(-14)),
        "先月" | "Last month" => return Some(today.add(-45)),
        _ => {}
    }
    for i in 0..7 {
        if t == WEEKDAYS[i] || t.eq_ignore_ascii_case(WEEKDAYS_EN[i]) {
            let back = (today.weekday() - i as i64 + 7) % 7;
            return Some(today.add(-(if back == 0 { 7 } else { back })));
        }
    }
    let month_day = Regex::new(r"^([0-9]{1,2})月([0-9]{1,2})日$").expect("valid regex");
    if let Some(m) = month_day.captures(t) {
        return nearest(today, m[1].parse().ok()?, m[2].parse().ok()?);
    }
    let month_only = Regex::new(r"^([0-9]{1,2})月$").expect("valid regex");
    if let Some(m) = month_only.captures(t) {
        return nearest(today, m[1].parse().ok()?, 15);
    }
    let year_only = Regex::new(r"^([0-9]{4})年?$").expect("valid regex");
    if let Some(m) = year_only.captures(t) {
        let y: i64 = m[1].parse().ok()?;
        if (2005..=2100).contains(&y) {
            let (ty, tm, _) = today.ymd();
            return Some(Day::from_ymd(y.min(ty), if y == ty { tm.min(6) } else { 6 }, 15));
        }
    }
    None
}

fn nearest(today: Day, month: i64, day: i64) -> Option<Day> {
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(2024, month) {
        return None;
    }
    let year = today.year();
    let d = Day::from_ymd(year, month, day.min(days_in_month(year, month)));
    Some(if d > today { Day::from_ymd(year - 1, month, day.min(days_in_month(year - 1, month))) } else { d })
}

/// 区切りごとの曲（`MusicRepository::history_sections` の形）を聴取ログの形にする。
pub fn to_entries(sections: &[(Option<String>, Vec<Song>)], now_ms: i64, zone: &dyn Zone, existing: &[ListenEntry]) -> Vec<ListenEntry> {
    let today = zone.day_of(now_ms);
    let own: HashSet<(&str, Day)> = existing.iter().filter(|e| e.device_id != DEVICE_ID).map(|e| (e.video_id.as_str(), zone.day_of(e.played_at_ms))).collect();
    let mut result = Vec::new();
    let mut seen: HashMap<String, u32> = HashMap::new();
    for (title, songs) in sections {
        let Some(day) = day_of(title.as_deref(), today) else { continue };
        let key = day.key();
        for song in songs {
            if crate::music::feed::is_external(&song.video_id) || song.is_live || own.contains(&(song.video_id.as_str(), day)) {
                continue;
            }
            let n = seen.entry(format!("{}:{key}", song.video_id)).and_modify(|n| *n += 1).or_insert(1);
            result.push(ListenEntry {
                id: format!("yth:{}:{key}:{n}", song.video_id),
                device_id: DEVICE_ID.into(),
                video_id: song.video_id.clone(),
                title: song.title.clone(),
                artist: song.artists_text(),
                album: song.album.as_ref().map(|a| a.title.clone()),
                duration_seconds: song.duration_seconds,
                played_at_ms: zone.at(day, 12),
                listened_seconds: song.duration_seconds.unwrap_or(UNKNOWN_SECONDS),
                source: SOURCE_YOUTUBE_MUSIC.into(),
            });
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::models::ArtistRef;
    use crate::stats::date::Utc;

    #[test]
    fn history_days_are_resolved_from_section_titles() {
        let today = Day::from_ymd(2026, 11, 29); // 日曜日
        assert_eq!(day_of(Some("今日"), today), Some(today));
        assert_eq!(day_of(Some("昨日"), today), Some(today.add(-1)));
        assert_eq!(day_of(Some("金曜日"), today), Some(Day::from_ymd(2026, 11, 27)));
        assert_eq!(day_of(Some("日曜日"), today), Some(Day::from_ymd(2026, 11, 22)));
        assert_eq!(day_of(Some("10月"), today), Some(Day::from_ymd(2026, 10, 15)));
        assert_eq!(day_of(Some("12月"), today), Some(Day::from_ymd(2025, 12, 15)));
        assert_eq!(day_of(Some("おすすめ"), today), None);
        assert_eq!(day_of(None, today), None);
    }

    fn song(id: &str) -> Song {
        Song { video_id: id.into(), title: format!("曲{id}"), artists: vec![ArtistRef { name: "X".into(), browse_id: None }], album: None, duration_seconds: Some(200), thumbnail_url: None, kind: None, is_live: false }
    }

    #[test]
    fn history_import_skips_what_this_device_already_recorded_the_same_day() {
        let now = Day::from_ymd(2026, 11, 29).0 * 86_400_000 + 12 * 3_600_000;
        let sections = vec![(Some("今日".to_string()), vec![song("a"), song("b"), song("b")])];
        let existing = vec![ListenEntry {
            id: "1".into(),
            device_id: "d1".into(),
            video_id: "a".into(),
            title: "曲a".into(),
            artist: "X".into(),
            album: None,
            duration_seconds: Some(200),
            played_at_ms: now,
            listened_seconds: 200,
            source: SOURCE_YOUTUBE_MUSIC.into(),
        }];
        let entries = to_entries(&sections, now, &Utc, &existing);
        assert_eq!(entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["yth:b:20261129:1", "yth:b:20261129:2"]);
    }
}
