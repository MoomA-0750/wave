//! 新作の見張り（Windows の ReleaseWatchState・Android と同じ）と、ホームの新作の棚の決まり（HomeShelves）。
//! アーティストごとに前に見たアルバム・動画の ID を覚え、増えたアルバム・シングルのうち今年のものを新作とする。
//! 初めて見るアーティストは知らせず、今年の作品だけを「最近の新作」として覚える。

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::models::{AlbumSummary, ArtistPage, HomeItem, HomeShelf};

const MAX_IDS_PER_ARTIST: usize = 300;
const MAX_RECENT: usize = 60;
pub const RECENT_MAX_AGE_MS: i64 = 45 * 24 * 60 * 60 * 1000;
/// ホームの YouTube Music の新作の棚の件数。
pub const NEW_RELEASES_COUNT: usize = 20;

static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(19|20)\d\d\b").expect("valid regex"));

/// 登録したアーティストの新作（アルバム・シングル）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewRelease {
    pub artist_id: String,
    pub artist_name: String,
    pub title: String,
    pub album_browse_id: Option<String>,
    pub video_id: Option<String>,
    pub thumbnail_url: Option<String>,
    #[serde(default)]
    pub found_at_epoch_ms: i64,
    /// 初めて見たときに、今年の作品として覚えたもの（知らせていない）。
    #[serde(default)]
    pub seeded: bool,
    /// 出元が怪しい点（suspicion の NAME など。空なら確かめて何も無い、None ならまだ確かめていない）。印を付けて残す。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspect: Option<Vec<String>>,
}

impl NewRelease {
    pub fn key(&self) -> &str {
        self.album_browse_id.as_deref().or(self.video_id.as_deref()).unwrap_or(&self.title)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseWatchState {
    pub seen: HashMap<String, HashSet<String>>,
    pub recent: Vec<NewRelease>,
}

impl ReleaseWatchState {
    /// アーティストのページを見た。新しく見つけた新作と、次の状態。
    pub fn observe(&self, artist_id: &str, page: &ArtistPage, now_epoch_ms: i64, year: Option<i32>) -> (Vec<NewRelease>, ReleaseWatchState) {
        let mut albums: Vec<&AlbumSummary> = Vec::new();
        for album in page.album_shelves.iter().flat_map(|s| &s.albums) {
            if !albums.iter().any(|a| a.browse_id == album.browse_id) {
                albums.push(album);
            }
        }
        let ids: Vec<String> = albums.iter().map(|a| format!("a:{}", a.browse_id)).chain(page.videos.iter().map(|v| format!("v:{}", v.video_id))).collect();
        // 棚が読めなかった（空）ときは覚えている分を消さない
        if ids.is_empty() {
            return (Vec::new(), self.clone());
        }
        let before = self.seen.get(artist_id);
        let merged: HashSet<String> = ids.iter().cloned().chain(before.into_iter().flatten().filter(|i| !ids.contains(i)).cloned()).take(MAX_IDS_PER_ARTIST).collect();
        let mut next = self.clone();
        next.seen.insert(artist_id.to_string(), merged);
        next.recent = listed(&self.recent, artist_id, page, year, before);
        let release = |a: &AlbumSummary, seeded: bool| NewRelease {
            artist_id: artist_id.to_string(),
            artist_name: page.name.clone(),
            title: a.title.clone(),
            album_browse_id: Some(a.browse_id.clone()),
            video_id: None,
            thumbnail_url: a.thumbnail_url.clone(),
            found_at_epoch_ms: now_epoch_ms,
            seeded,
            suspect: None,
        };
        let this_year = year.map(|y| y.to_string());
        let of_this_year = |a: &AlbumSummary| this_year.as_ref().is_none_or(|y| a.subtitle.as_deref().is_some_and(|s| s.contains(y.as_str())));
        let Some(before) = before else {
            if year.is_none() {
                return (Vec::new(), next);
            }
            let seeds = albums.iter().filter(|a| of_this_year(a)).map(|a| release(a, true)).collect();
            return (Vec::new(), next.with_recent(seeds));
        };
        // 新作は初めて見た今年の作品に限る（棚の中身は入れ替わるので、古い作品が入り直しただけで知らせない）。動画は覚えるだけ
        let fresh: Vec<NewRelease> = albums.iter().filter(|a| !before.contains(&format!("a:{}", a.browse_id)) && of_this_year(a)).map(|a| release(a, false)).collect();
        let next = next.with_recent(fresh.clone());
        (fresh, next)
    }

    fn with_recent(mut self, added: Vec<NewRelease>) -> Self {
        if added.is_empty() {
            return self;
        }
        let mut all: Vec<NewRelease> = Vec::new();
        for r in added.into_iter().chain(self.recent.drain(..)) {
            if !all.iter().any(|x| x.key() == r.key()) {
                all.push(r);
            }
        }
        let (fresh, seeded): (Vec<_>, Vec<_>) = all.into_iter().partition(|r| !r.seeded);
        self.recent = fresh.into_iter().chain(seeded).take(MAX_RECENT).collect();
        self
    }

    /// 登録をやめたアーティストの記録を捨てる。
    pub fn retain(&self, artist_ids: &HashSet<String>) -> Self {
        Self {
            seen: self.seen.iter().filter(|(k, _)| artist_ids.contains(*k)).map(|(k, v)| (k.clone(), v.clone())).collect(),
            recent: self.recent.iter().filter(|r| artist_ids.contains(&r.artist_id)).cloned().collect(),
        }
    }

    /// 出元をまだ確かめていない新作（アルバム・シングルだけ。新しい順）。
    pub fn unchecked(&self) -> Vec<NewRelease> {
        self.recent.iter().filter(|r| r.suspect.is_none() && r.album_browse_id.is_some()).cloned().collect()
    }

    /// 確かめた結果を覚える。
    pub fn with_suspicion(&self, album_browse_id: &str, reasons: Vec<String>) -> Self {
        let mut next = self.clone();
        for r in next.recent.iter_mut().filter(|r| r.album_browse_id.as_deref() == Some(album_browse_id)) {
            r.suspect = Some(reasons.clone());
        }
        next
    }

    /// 古い新作（と、前に覚えた動画）を外す。
    pub fn expire(&self, now_epoch_ms: i64) -> Self {
        Self { seen: self.seen.clone(), recent: self.recent.iter().filter(|r| now_epoch_ms - r.found_at_epoch_ms <= RECENT_MAX_AGE_MS && r.video_id.is_none()).cloned().collect() }
    }
}

/// アーティストのページから消えた新作を外す（同じ名前の別人の作品が後で外されることがある）。
/// 棚は新しい順に並ぶので、その新作より古い作品がどの棚にも残っているのに無いものだけ外す。
/// 古い作品は、今年より前の作品か、その新作より前に見つけた新作か、前から見ていた作品（seen。`a:` を付けた ID）で新作として覚えていないもの。
pub fn listed(releases: &[NewRelease], artist_id: &str, page: &ArtistPage, year: Option<i32>, seen: Option<&HashSet<String>>) -> Vec<NewRelease> {
    let shelves: Vec<_> = page.album_shelves.iter().filter(|s| !s.albums.is_empty()).collect();
    if shelves.is_empty() {
        return releases.to_vec();
    }
    let ids: HashSet<&str> = shelves.iter().flat_map(|s| &s.albums).map(|a| a.browse_id.as_str()).collect();
    let mut found_at: HashMap<&str, i64> = HashMap::new();
    for r in releases.iter().filter(|r| r.artist_id == artist_id) {
        if let Some(id) = r.album_browse_id.as_deref() {
            found_at.entry(id).or_insert(r.found_at_epoch_ms);
        }
    }
    let older = |a: &AlbumSummary, r: &NewRelease| {
        if year.is_some_and(|year| year_of(a.subtitle.as_deref()).is_some_and(|y| y < year)) {
            return true;
        }
        // 見つけた新作は、その新作より前に見つけたものだけが古い（同じ時に見つけたものは前後が分からない）
        if let Some(found) = found_at.get(a.browse_id.as_str()) {
            return *found < r.found_at_epoch_ms;
        }
        seen.is_some_and(|seen| seen.contains(&format!("a:{}", a.browse_id)))
    };
    releases
        .iter()
        .filter(|r| r.artist_id != artist_id || r.album_browse_id.as_deref().is_none_or(|id| ids.contains(id)) || !shelves.iter().all(|s| s.albums.iter().any(|a| older(a, r))))
        .cloned()
        .collect()
}

/// 補足（「Single • 2023」など）の年。
fn year_of(subtitle: Option<&str>) -> Option<i32> {
    YEAR.find_iter(subtitle?).last().and_then(|m| m.as_str().parse().ok())
}

/// 棚に出す並び: アーティストごとに per_artist 件まで、アーティストが交互になるように（見つけた新作を先に）。
pub fn diversified(releases: &[NewRelease], per_artist: usize) -> Vec<NewRelease> {
    fn round_robin(items: Vec<&NewRelease>, per: usize) -> Vec<NewRelease> {
        let mut groups: Vec<(String, Vec<&NewRelease>)> = Vec::new();
        for r in items {
            match groups.iter_mut().find(|(id, _)| *id == r.artist_id) {
                Some((_, g)) => g.push(r),
                None => groups.push((r.artist_id.clone(), vec![r])),
            }
        }
        (0..per).flat_map(|round| groups.iter().filter_map(move |(_, g)| g.get(round).map(|r| (*r).clone()))).collect()
    }
    let mut out = round_robin(releases.iter().filter(|r| !r.seeded).collect(), per_artist);
    out.extend(round_robin(releases.iter().filter(|r| r.seeded).collect(), per_artist));
    out
}

/// 見つけてから NEW の印を付けておく間（7日。Android・Mac と同じ）。
pub const FRESH_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// 新作をカードにする（アルバムは開く、動画は曲として流す）。見つけて7日は補足の先頭に「NEW • 」、
/// 出元が怪しいものは外さずに「⚠︎ 〈suspect_label〉 • 」を付ける（Mac の HomeModel.releaseItem と同じ）。ホームとアーティストのページで使う。
/// suspect_label は画面の文言（「出元が怪しい」）なのでアプリが渡す。
pub fn release_item(r: &NewRelease, now_epoch_ms: i64, suspect_label: &str) -> Option<HomeItem> {
    let fresh = !r.seeded && now_epoch_ms - r.found_at_epoch_ms < FRESH_MS;
    let suspect = r.suspect.as_ref().is_some_and(|s| !s.is_empty());
    let mark = if suspect { format!("⚠︎ {suspect_label} • ") } else if fresh { "NEW • ".to_string() } else { String::new() };
    let subtitle = format!("{mark}{}", r.artist_name);
    if let Some(album) = &r.album_browse_id {
        return Some(HomeItem::Album(AlbumSummary { browse_id: album.clone(), title: r.title.clone(), subtitle: Some(subtitle), thumbnail_url: r.thumbnail_url.clone() }));
    }
    let video_id = r.video_id.clone().filter(|v| !v.is_empty())?;
    Some(HomeItem::Song(super::models::Song {
        video_id,
        title: r.title.clone(),
        artists: vec![super::models::ArtistRef { name: r.artist_name.clone(), browse_id: Some(r.artist_id.clone()) }],
        album: None,
        duration_seconds: None,
        thumbnail_url: r.thumbnail_url.clone(),
        kind: None,
        is_live: false,
    }))
}

/// ホームの棚が前に読んだ棚と同じか見分ける印（見出しと先頭の3枚。続きのページで同じ棚が来ても重ねない。Mac と同じ）。
pub fn shelf_key(shelf: &HomeShelf) -> String {
    let keys: Vec<String> = shelf
        .items
        .iter()
        .take(3)
        .map(|i| match i {
            HomeItem::Song(s) => format!("s:{}", s.video_id),
            HomeItem::Album(a) => format!("a:{}", a.browse_id),
            HomeItem::Playlist(p) => format!("p:{}", p.playlist_id),
            HomeItem::Artist(a) => format!("r:{}", a.browse_id),
            HomeItem::Podcast(p) => format!("o:{}", p.browse_id),
        })
        .collect();
    format!("{}|{}", shelf.title, keys.join(","))
}

/// YouTube Music の新作の棚が、ホームに来ている新作の棚と重なるか（アルバムが3枚以上同じ棚にある）。重なるなら出さない。
pub fn duplicates_new_releases(releases: &[AlbumSummary], shelves: &[HomeShelf]) -> bool {
    let ids: HashSet<&str> = releases.iter().take(NEW_RELEASES_COUNT).map(|a| a.browse_id.as_str()).collect();
    !ids.is_empty() && shelves.iter().any(|s| s.items.iter().filter(|i| matches!(i, HomeItem::Album(a) if ids.contains(a.browse_id.as_str()))).count() >= 3)
}

/// ポッドキャストの棚か（番組の札か回を含む）。音楽のホームからは外し、Podcast のホームの「おすすめ」に使う（モードで分ける）。
pub fn is_podcast_shelf(shelf: &HomeShelf) -> bool {
    shelf.items.iter().any(|i| match i {
        HomeItem::Podcast(_) => true,
        HomeItem::Song(song) => song.kind.as_deref() == Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE"),
        _ => false,
    })
}

/// YouTube Music の新作の棚。新作が無ければ None。
pub fn new_releases_shelf(title: &str, releases: Vec<AlbumSummary>) -> Option<HomeShelf> {
    (!releases.is_empty()).then(|| HomeShelf { title: title.into(), strapline: None, items: releases.into_iter().take(NEW_RELEASES_COUNT).map(HomeItem::Album).collect() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(album: Option<&str>, video: Option<&str>, found: i64, seeded: bool, suspect: Option<Vec<String>>) -> NewRelease {
        NewRelease { artist_id: "UC1".into(), artist_name: "A".into(), title: "T".into(), album_browse_id: album.map(String::from), video_id: video.map(String::from), thumbnail_url: None, found_at_epoch_ms: found, seeded, suspect }
    }

    #[test]
    fn podcast_shelves_are_told_apart_from_music_shelves() {
        let shelf = |items: Vec<HomeItem>| HomeShelf { title: "t".into(), strapline: None, items };
        let show = HomeItem::Podcast(crate::music::podcast::PodcastSummary { browse_id: "MPSP1".into(), title: "番組".into(), author: None, thumbnail_url: None });
        let mut song = crate::music::models::Song { video_id: "v".into(), title: "t".into(), artists: vec![], album: None, duration_seconds: None, thumbnail_url: None, kind: None, is_live: false };
        assert!(is_podcast_shelf(&shelf(vec![show])));
        assert!(!is_podcast_shelf(&shelf(vec![HomeItem::Song(song.clone())])));
        song.kind = Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE".into());
        assert!(is_podcast_shelf(&shelf(vec![HomeItem::Song(song)])));
        assert!(!is_podcast_shelf(&shelf(vec![])));
    }

    #[test]
    fn release_items_mark_new_for_seven_days_and_keep_videos_as_songs() {
        let day = 24 * 60 * 60 * 1000;
        let subtitle = |item: Option<HomeItem>| item.and_then(|i| i.subtitle());
        assert_eq!(subtitle(release_item(&release(Some("MPRE1"), None, 0, false, None), 6 * day, "出元が怪しい")).as_deref(), Some("NEW • A"));
        assert_eq!(subtitle(release_item(&release(Some("MPRE1"), None, 0, false, None), 8 * day, "出元が怪しい")).as_deref(), Some("A"));
        assert_eq!(subtitle(release_item(&release(Some("MPRE1"), None, 0, true, None), day, "出元が怪しい")).as_deref(), Some("A"));
        assert_eq!(subtitle(release_item(&release(Some("MPRE1"), None, 0, false, Some(vec!["NAME".into()])), day, "出元が怪しい")).as_deref(), Some("⚠︎ 出元が怪しい • A"));
        assert!(matches!(release_item(&release(None, Some("vid"), 0, false, None), day, "出元が怪しい"), Some(HomeItem::Song(s)) if s.video_id == "vid"));
        assert_eq!(release_item(&release(None, None, 0, false, None), day, "出元が怪しい"), None);
    }
    use crate::music::models::{AlbumShelf, Song};

    fn page(albums: &[&str], videos: &[&str]) -> ArtistPage {
        ArtistPage {
            name: "A".into(),
            thumbnail_url: None,
            top_songs: Vec::new(),
            all_songs_playlist_id: None,
            album_shelves: vec![AlbumShelf {
                title: "Albums".into(),
                albums: albums
                    .iter()
                    .map(|id| AlbumSummary {
                        browse_id: id.to_string(),
                        title: format!("title-{id}"),
                        subtitle: Some(if id.ends_with("new") { "Single • 2026" } else { "Album • 2019" }.into()),
                        thumbnail_url: None,
                    })
                    .collect(),
            }],
            videos: videos
                .iter()
                .map(|v| Song { video_id: v.to_string(), title: format!("video-{v}"), artists: vec![], album: None, duration_seconds: None, thumbnail_url: None, kind: None, is_live: false })
                .collect(),
            channel_id: None,
            subscribed: None,
        }
    }

    fn set(items: &[&str]) -> HashSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_first_look_only_remembers_and_seeds_this_year() {
        let (fresh, state) = ReleaseWatchState::default().observe("UC1", &page(&["MPold", "MPnew"], &["v1"]), 1, Some(2026));
        assert!(fresh.is_empty());
        assert_eq!(state.seen["UC1"], set(&["a:MPold", "a:MPnew", "v:v1"]));
        assert_eq!(state.recent.len(), 1);
        assert!(state.recent[0].seeded);
    }

    #[test]
    fn only_new_albums_of_this_year_are_reported_newest_first() {
        let (_, first) = ReleaseWatchState::default().observe("UC1", &page(&["MPold", "MPnew"], &["v1"]), 1, Some(2026));
        let (fresh, second) = first.observe("UC1", &page(&["MP3new", "MP2", "MPold", "MPnew"], &["v2", "v1"]), 2, Some(2026));
        assert_eq!(fresh.iter().map(|r| r.album_browse_id.clone().unwrap()).collect::<Vec<_>>(), ["MP3new"]);
        assert!(second.seen["UC1"].contains("a:MP2") && second.seen["UC1"].contains("v:v2"));
        assert_eq!(second.recent.iter().map(|r| r.key()).collect::<Vec<_>>(), ["MP3new", "MPnew"]);
        let decoded: ReleaseWatchState = serde_json::from_str(&serde_json::to_string(&second).unwrap()).unwrap();
        assert_eq!(decoded, second);
    }

    #[test]
    fn an_empty_page_does_not_forget() {
        let (_, first) = ReleaseWatchState::default().observe("UC1", &page(&["MP1"], &[]), 1, None);
        let (fresh, second) = first.observe("UC1", &page(&[], &[]), 2, None);
        assert!(fresh.is_empty());
        assert_eq!(first, second);
    }

    #[test]
    fn diversified_takes_two_per_artist_in_turns() {
        let r = |a: &str, t: &str| NewRelease {
            artist_id: a.into(),
            artist_name: a.into(),
            title: t.into(),
            album_browse_id: Some(t.into()),
            video_id: None,
            thumbnail_url: None,
            found_at_epoch_ms: 0,
            seeded: false,
            suspect: None,
        };
        let releases = vec![r("A", "a1"), r("A", "a2"), r("A", "a3"), r("B", "b1")];
        assert_eq!(diversified(&releases, 2).iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), ["a1", "b1", "a2"]);
    }

    #[test]
    fn releases_that_leave_the_artist_page_are_dropped() {
        let (_, first) = ReleaseWatchState::default().observe("UC1", &page(&["MPold"], &[]), 1, Some(2026));
        let (_, second) = first.observe("UC1", &page(&["MPothernew", "MPold"], &[]), 2, Some(2026));
        assert_eq!(second.recent.iter().map(|r| r.key()).collect::<Vec<_>>(), ["MPothernew"]);
        let (_, third) = second.observe("UC1", &page(&["MPold"], &[]), 3, Some(2026));
        assert!(third.recent.is_empty());
        assert_eq!(listed(&second.recent, "UC1", &page(&["MP4new", "MP5new"], &[]), Some(2026), None), second.recent);
        assert_eq!(listed(&second.recent, "UC2", &page(&["MPold"], &[]), Some(2026), None), second.recent);
    }

    #[test]
    fn suspicion_is_remembered_per_release() {
        let r = |album: Option<&str>, video: Option<&str>, suspect: Option<Vec<String>>| NewRelease {
            artist_id: "UC1".into(),
            artist_name: "A".into(),
            title: "t".into(),
            album_browse_id: album.map(str::to_string),
            video_id: video.map(str::to_string),
            thumbnail_url: None,
            found_at_epoch_ms: 0,
            seeded: false,
            suspect,
        };
        let state = ReleaseWatchState { seen: HashMap::new(), recent: vec![r(Some("MP1"), None, None), r(Some("MP2"), None, Some(vec![])), r(None, Some("v1"), None)] };
        assert_eq!(state.unchecked().iter().map(|r| r.key()).collect::<Vec<_>>(), ["MP1"]);
        let next = state.with_suspicion("MP1", vec!["name".into()]);
        assert!(next.unchecked().is_empty());
        assert_eq!(next.recent[0].suspect, Some(vec!["name".to_string()]));
        let decoded: ReleaseWatchState = serde_json::from_str(&serde_json::to_string(&next).unwrap()).unwrap();
        assert_eq!(decoded, next);
    }

    #[test]
    fn releases_missing_before_older_releases_of_this_year_are_dropped() {
        let keys = |s: &ReleaseWatchState| s.recent.iter().map(|r| r.key().to_string()).collect::<Vec<_>>();
        // 今年の作品だけの棚でも、先に見つけた新作が残っているのに後から見つけた新作が無ければ、外されたもの
        let (_, first) = ReleaseWatchState::default().observe("UC1", &page(&["MP1new", "MPold"], &[]), 1, Some(2026));
        let (_, second) = first.observe("UC1", &page(&["MP2new", "MP1new"], &[]), 2, Some(2026));
        let (_, third) = second.observe("UC1", &page(&["MPothernew", "MP2new", "MP1new"], &[]), 3, Some(2026));
        assert_eq!(keys(&third), ["MPothernew", "MP2new", "MP1new"]);
        let (_, fourth) = third.observe("UC1", &page(&["MP2new", "MP1new"], &[]), 4, Some(2026));
        assert_eq!(keys(&fourth), ["MP2new", "MP1new"]);
        // 前から見ていた今年の作品が残っているときも外す（新作として覚えていなくても）
        let other: Vec<_> = third.recent.iter().filter(|r| r.key() == "MPothernew").cloned().collect();
        assert!(listed(&other, "UC1", &page(&["MP2new", "MP1new"], &[]), Some(2026), third.seen.get("UC1")).is_empty());
        assert_eq!(listed(&other, "UC1", &page(&["MP2new", "MP1new"], &[]), Some(2026), None), other);
        // より新しい作品に押し出されただけなら外さない
        let (_, pushed) = third.observe("UC1", &page(&["MP5new", "MP4new"], &[]), 5, Some(2026));
        assert_eq!(keys(&pushed), ["MP5new", "MP4new", "MPothernew", "MP2new", "MP1new"]);
        // 前に見た作品の記録が無い（表示のとき）と、記録に無い今年の作品は古いと数えない
        assert_eq!(listed(&third.recent, "UC1", &page(&["MP9new"], &[]), Some(2026), None), third.recent);
    }
}
