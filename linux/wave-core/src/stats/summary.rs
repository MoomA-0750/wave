//! 統計の集計（Windows の ListenStats と同じ規則）。

use std::collections::{HashMap, HashSet};

use super::date::{Day, Zone};
use super::ListenEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatsPeriod {
    Week,
    Month,
    Year,
    All,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ranked {
    pub name: String,
    pub sub: Option<String>,
    pub plays: u32,
    pub seconds: i64,
    pub key: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StatsSummary {
    pub plays: u32,
    pub seconds: i64,
    pub distinct_songs: u32,
    pub current_streak: u32,
    pub longest_streak: u32,
    pub longest_start: Option<Day>,
    pub longest_end: Option<Day>,
    pub top_songs: Vec<Ranked>,
    pub top_artists: Vec<Ranked>,
    pub by_device: Vec<Ranked>,
    pub by_source: Vec<Ranked>,
}

const DAY_MS: i64 = 86_400_000;

/// 期間（直近 7 日・30 日・365 日・すべて）の集計。
pub fn summarize(all: &[ListenEntry], period: StatsPeriod, now_ms: i64, zone: &dyn Zone, top: usize) -> StatsSummary {
    let (since, until) = period_range(period, now_ms);
    summarize_between(all, since, until, now_ms, zone, top)
}

/// 期間の (始まり, 終わり) のミリ秒。
pub fn period_range(period: StatsPeriod, now_ms: i64) -> (i64, i64) {
    let since = match period {
        StatsPeriod::Week => now_ms - 7 * DAY_MS,
        StatsPeriod::Month => now_ms - 30 * DAY_MS,
        StatsPeriod::Year => now_ms - 365 * DAY_MS,
        StatsPeriod::All => i64::MIN,
    };
    (since, now_ms)
}

/// from の日の始まりから to の日の終わりまで（どちらも端末の時間帯の日付。両端を含む。逆順なら入れ替える）。
pub fn summarize_range(all: &[ListenEntry], from: Day, to: Day, now_ms: i64, zone: &dyn Zone, top: usize) -> StatsSummary {
    let (since, until) = range_ms(from, to, zone);
    summarize_between(all, since, until, now_ms, zone, top)
}

pub fn range_ms(from: Day, to: Day, zone: &dyn Zone) -> (i64, i64) {
    let (from, to) = if to < from { (to, from) } else { (from, to) };
    (zone.at(from, 0), zone.at(to.add(1), 0) - 1)
}

fn summarize_between(all: &[ListenEntry], since: i64, until: i64, now_ms: i64, zone: &dyn Zone, top: usize) -> StatsSummary {
    let in_range: Vec<&ListenEntry> = all.iter().filter(|e| e.played_at_ms >= since && e.played_at_ms <= until).collect();
    let (current, longest, start, end) = streaks(all, now_ms, zone);
    StatsSummary {
        plays: in_range.len() as u32,
        seconds: in_range.iter().map(|e| e.listened_seconds as i64).sum(),
        distinct_songs: in_range.iter().map(|e| e.video_id.as_str()).collect::<HashSet<_>>().len() as u32,
        current_streak: current,
        longest_streak: longest,
        longest_start: start,
        longest_end: end,
        top_songs: rank(&in_range, |e| e.video_id.clone(), |e| e.title.clone(), |e| Some(e.artist.clone()), top),
        top_artists: rank(&in_range, |e| e.artist.clone(), |e| e.artist.clone(), |_| None, top),
        by_device: rank(&in_range, |e| e.device_id.clone(), |e| e.device_id.clone(), |_| None, top),
        by_source: rank(&in_range, |e| e.source.clone(), |e| e.source.clone(), |_| None, top),
    }
}

fn rank(
    entries: &[&ListenEntry],
    key: impl Fn(&ListenEntry) -> String,
    name: impl Fn(&ListenEntry) -> String,
    sub: impl Fn(&ListenEntry) -> Option<String>,
    top: usize,
) -> Vec<Ranked> {
    let mut groups: HashMap<String, Ranked> = HashMap::new();
    for e in entries {
        let k = key(e);
        let r = groups.entry(k.clone()).or_insert_with(|| Ranked { name: name(e), sub: sub(e), plays: 0, seconds: 0, key: k });
        r.plays += 1;
        r.seconds += e.listened_seconds as i64;
    }
    let mut list: Vec<Ranked> = groups.into_values().collect();
    list.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.seconds.cmp(&a.seconds)).then_with(|| a.name.cmp(&b.name)).then_with(|| a.key.cmp(&b.key)));
    list.truncate(top);
    list
}

/// 連続して聴いた日数。今の連続は、今日（まだ聴いていなければ昨日）から遡って数える。
pub fn streaks(all: &[ListenEntry], now_ms: i64, zone: &dyn Zone) -> (u32, u32, Option<Day>, Option<Day>) {
    let set: HashSet<Day> = all.iter().map(|e| zone.day_of(e.played_at_ms)).collect();
    let mut days: Vec<Day> = set.iter().copied().collect();
    days.sort();
    if days.is_empty() {
        return (0, 0, None, None);
    }
    let (mut longest, mut run) = (1u32, 1u32);
    let (mut run_start, mut best_start, mut best_end) = (days[0], days[0], days[0]);
    for i in 1..days.len() {
        if days[i].0 - days[i - 1].0 == 1 {
            run += 1;
        } else {
            run = 1;
            run_start = days[i];
        }
        if run > longest {
            longest = run;
            best_start = run_start;
            best_end = days[i];
        }
    }
    let today = zone.day_of(now_ms);
    let mut cursor = if set.contains(&today) { today } else { today.add(-1) };
    let mut current = 0;
    while set.contains(&cursor) {
        current += 1;
        cursor = cursor.add(-1);
    }
    (current, longest, Some(best_start), Some(best_end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::date::Utc;
    use crate::stats::{SOURCE_RSS, SOURCE_YOUTUBE_MUSIC, source_of};

    /// 2026-11-29 12:00 UTC
    fn now() -> i64 {
        Day::from_ymd(2026, 11, 29).0 * DAY_MS + 12 * 3_600_000
    }

    fn e(id: &str, video: &str, artist: &str, days_ago: i64, seconds: u32, device: &str) -> ListenEntry {
        ListenEntry {
            id: id.into(),
            device_id: device.into(),
            video_id: video.into(),
            title: format!("曲{video}"),
            artist: artist.into(),
            album: None,
            duration_seconds: Some(200),
            played_at_ms: now() - days_ago * DAY_MS,
            listened_seconds: seconds,
            source: SOURCE_YOUTUBE_MUSIC.into(),
        }
    }

    #[test]
    fn counts_plays_time_and_ranks_by_plays() {
        let all = vec![e("1", "a", "X", 0, 200, "d1"), e("2", "a", "X", 1, 200, "d1"), e("3", "b", "Y", 1, 100, "d1"), e("4", "c", "Y", 40, 200, "d1")];
        let week = summarize(&all, StatsPeriod::Week, now(), &Utc, 10);
        assert_eq!(week.plays, 3);
        assert_eq!(week.seconds, 500);
        assert_eq!(week.distinct_songs, 2);
        assert_eq!(week.top_songs[0].name, "曲a");
        assert_eq!(week.top_artists[0].name, "X");
        assert_eq!(summarize(&all, StatsPeriod::All, now(), &Utc, 10).plays, 4);
    }

    #[test]
    fn custom_range_includes_both_end_days() {
        let all = vec![e("1", "a", "X", 0, 200, "d1"), e("2", "b", "X", 2, 200, "d1"), e("3", "c", "X", 3, 200, "d1"), e("4", "d", "X", 5, 200, "d1")];
        let from = Utc.day_of(now() - 3 * DAY_MS);
        let to = Utc.day_of(now() - 2 * DAY_MS);
        let range = summarize_range(&all, from, to, now(), &Utc, 10);
        assert_eq!(range.plays, 2);
        assert_eq!(range.plays, summarize_range(&all, to, from, now(), &Utc, 10).plays);
    }

    #[test]
    fn streak_counts_back_from_today_or_yesterday() {
        let all: Vec<_> = [0, 1, 2, 5, 6, 7, 8].iter().map(|d| e(&d.to_string(), "a", "X", *d, 200, "d1")).collect();
        let (c0, l0, _, _) = streaks(&all, now(), &Utc);
        assert_eq!((c0, l0), (3, 4));
        let (c1, l1, ls1, le1) = streaks(&all[1..], now(), &Utc);
        assert_eq!((c1, l1), (2, 4));
        assert_eq!(l1 as i64, le1.unwrap().0 - ls1.unwrap().0 + 1);
        let (c2, l2, _, _) = streaks(&[], now(), &Utc);
        assert_eq!((c2, l2), (0, 0));
    }

    #[test]
    fn splits_by_device_and_source() {
        let all = vec![e("1", "a", "X", 0, 200, "d1"), e("2", "a", "X", 0, 200, "d2"), e("3", "a", "X", 0, 200, "d2")];
        let s = summarize(&all, StatsPeriod::Week, now(), &Utc, 10);
        assert_eq!((s.by_device[0].name.as_str(), s.by_device[0].plays), ("d2", 2));
        assert_eq!(source_of("ext:https://x"), SOURCE_RSS);
    }
}
