//! アプリの設定（~/.config/wave/settings.json）。ログインの情報は入れない（キーリングに置く）。

use serde::{Deserialize, Serialize};
use wave_core::download::smart::{DEFAULT_COUNT, DEFAULT_LIMIT_GB, DownloadNetwork};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// スマートダウンロード（既定は切。入れた途端に容量と通信を使うため。ほかの端末と同じ）。
    pub smart_downloads: bool,
    pub smart_download_count: usize,
    /// スマートダウンロードの容量の上限（GB。0 は無制限。手で取った分は数えない）。
    pub smart_download_limit_gb: u32,
    /// ダウンロードに使う通信（既定は従量制でない通信だけ）。
    pub download_network: DownloadNetwork,
    /// 聴いた曲を YouTube Music の再生履歴に載せる（既定は入。ほかの端末と同じ）。
    pub send_history: bool,
    /// YouTube の Podcast のエピソードの聴いた位置を、ほかの端末と合わせる（既定は入。切ると書かず・読まず・送らず・取り込まない。Windows と同じ）。
    pub sync_youtube_positions: bool,
    /// この端末で聴いた記録を端末の中に残す（統計に使う。既定は入。Windows と同じ）。
    pub record_listens: bool,
    /// 聴取ログを、同じグループのほかの端末と中継で合わせる（既定は入。切ると中継へ頼まず・書かない。ADR-0018）。
    pub sync_listens: bool,
    /// 登録したアーティストの新作を確かめて知らせる（既定は入）。
    pub release_notices: bool,
    /// 曲名・アーティスト名・アルバム名を曲の言語のまま出す（既定は切。YouTube に2回問い合わせるため。Android と同じ）。
    pub original_titles: bool,
    /// 検索の履歴（新しい順、最大 30 件。Windows と同じ）。ログアウトで消す。
    pub search_history: Vec<SearchHistoryEntry>,
    /// マイライブラリの並べ方（"recent"・"added"・"alpha"。Windows と同じ）。
    pub library_sort: String,
    /// マイライブラリのソース（"ytm"＝YouTube Music・"rss"＝RSS のポッドキャストだけ。Windows の LibrarySource と同じ）。
    pub library_source: String,
    /// マイライブラリをグリッドで出す。
    pub library_grid: bool,
    /// グリッドのタイルの大きさ（"small"・"medium"・"large"。Windows の LibraryTileSize と同じ）。
    pub library_tile_size: String,
    /// ドラッグで変えた区画の幅（px。この端末だけ。窓が狭いときは縮めて使う）。
    pub library_pane_width: f64,
    pub right_pane_width: f64,
    /// プレイリストごとに選んだ並べ方（"Title:desc" の形。Mac と同じ）。
    pub playlist_orders: std::collections::HashMap<String, String>,
    /// Discord に再生中の曲を出す（既定は切。Windows と同じ）。
    pub discord_presence: bool,
    /// Discord のアプリケーション ID（本人が discord.com/developers で作ったもの）。
    pub discord_client_id: Option<String>,
    /// 端末の連携の中継（wss://ホスト:ポート）。リポジトリには書かない、本人がここで入れる値。ログに出さない。
    pub relay_url: Option<String>,
    /// 右の欄（再生中・キュー）を開いているか（次に開いたときも同じにする。Mac と同じ）。
    pub right_pane_open: bool,
    /// 窓を×で閉じても終了せず、裏で曲を鳴らし続ける（既定は切。Mac・Windows と同じ）。
    pub keep_playing_when_closed: bool,
    /// AI 生成の疑いがある曲に「AI?」の印を出す（自前の手がかり。既定は入。Mac・iPhone と同じ）。
    pub mark_ai_suspected: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { smart_downloads: false, smart_download_count: DEFAULT_COUNT, smart_download_limit_gb: DEFAULT_LIMIT_GB, download_network: DownloadNetwork::Unmetered, relay_url: None, send_history: true, sync_youtube_positions: true, record_listens: true, sync_listens: true, release_notices: true, original_titles: false, search_history: Vec::new(), discord_presence: false, discord_client_id: None, library_sort: "recent".into(), library_source: "ytm".into(), library_grid: false, library_tile_size: "medium".into(), library_pane_width: crate::layout::LIBRARY_DEFAULT, right_pane_width: crate::layout::RIGHT_DEFAULT, playlist_orders: Default::default(), right_pane_open: true, keep_playing_when_closed: false, mark_ai_suspected: true }
    }
}

fn path() -> std::path::PathBuf {
    glib::user_config_dir().join("wave").join("settings.json")
}

/// 検索の履歴の1件（語・曲・アルバム・アーティスト。画像付きで出す）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchHistoryEntry {
    /// "query"・"song"・"album"・"artist"・"playlist"・"podcast"。
    pub kind: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub thumbnail_url: Option<String>,
    /// アルバム・アーティスト・番組の browseId、プレイリストの ID。
    pub id: Option<String>,
    /// 曲なら、その曲（押すと鳴らす）。
    pub song: Option<wave_core::music::models::Song>,
}

impl Default for SearchHistoryEntry {
    fn default() -> Self {
        Self { kind: "query".into(), title: String::new(), subtitle: None, thumbnail_url: None, id: None, song: None }
    }
}

impl SearchHistoryEntry {
    pub const MAX: usize = 30;

    pub fn key(&self) -> String {
        format!("{}:{}", self.kind, self.id.clone().or_else(|| self.song.as_ref().map(|s| s.video_id.clone())).unwrap_or_else(|| self.title.clone()))
    }

    pub fn query(text: &str) -> Self {
        Self { kind: "query".into(), title: text.into(), ..Default::default() }
    }

    pub fn song(song: &wave_core::music::models::Song) -> Self {
        Self { kind: "song".into(), title: song.title.clone(), subtitle: Some(song.artists_text()), thumbnail_url: song.thumbnail_url.clone(), id: None, song: Some(song.clone()) }
    }

    pub fn album(id: &str, title: &str, subtitle: Option<&str>, thumbnail: Option<&str>) -> Self {
        Self { kind: "album".into(), title: title.into(), subtitle: subtitle.map(String::from), thumbnail_url: thumbnail.map(String::from), id: Some(id.into()), song: None }
    }

    pub fn artist(id: &str, name: &str, thumbnail: Option<&str>) -> Self {
        Self { kind: "artist".into(), title: name.into(), subtitle: Some(crate::s::sort_artist().into()), thumbnail_url: thumbnail.map(String::from), id: Some(id.into()), song: None }
    }

    pub fn playlist(id: &str, title: &str, subtitle: Option<&str>, thumbnail: Option<&str>) -> Self {
        Self { kind: "playlist".into(), title: title.into(), subtitle: subtitle.map(String::from), thumbnail_url: thumbnail.map(String::from), id: Some(id.into()), song: None }
    }

    /// ポッドキャストの番組（YouTube の MPSP… も RSS の rss:… も）。
    pub fn podcast(show: &wave_core::music::podcast::PodcastSummary) -> Self {
        Self {
            kind: "podcast".into(),
            title: show.title.clone(),
            subtitle: Some(show.author.clone().unwrap_or_else(|| crate::s::common_podcast().into())),
            thumbnail_url: show.thumbnail_url.clone(),
            id: Some(show.browse_id.clone()),
            song: None,
        }
    }

    /// カード（曲・アルバム・プレイリスト・アーティスト）から（Mac の SearchHistoryEntry.of と同じ）。
    pub fn of(item: &wave_core::music::models::HomeItem) -> Self {
        use wave_core::music::models::HomeItem;
        match item {
            HomeItem::Song(s) => Self::song(s),
            HomeItem::Album(a) => Self::album(&a.browse_id, &a.title, a.subtitle.as_deref(), a.thumbnail_url.as_deref()),
            HomeItem::Playlist(p) => Self::playlist(&p.playlist_id, &p.title, p.subtitle.as_deref(), p.thumbnail_url.as_deref()),
            HomeItem::Artist(a) => Self::artist(&a.browse_id, &a.name, a.thumbnail_url.as_deref()),
            HomeItem::Podcast(p) => Self::podcast(p),
        }
    }

    /// 押したときに開くもの（語なら None）。
    pub fn item(&self) -> Option<wave_core::music::models::HomeItem> {
        use wave_core::music::models::{AlbumSummary, ArtistSummary, HomeItem, PlaylistSummary};
        let id = self.id.clone();
        match self.kind.as_str() {
            "song" => self.song.clone().map(HomeItem::Song),
            "album" => Some(HomeItem::Album(AlbumSummary { browse_id: id?, title: self.title.clone(), subtitle: self.subtitle.clone(), thumbnail_url: self.thumbnail_url.clone() })),
            "artist" => Some(HomeItem::Artist(ArtistSummary { browse_id: id?, name: self.title.clone(), subtitle: None, thumbnail_url: self.thumbnail_url.clone() })),
            "playlist" => Some(HomeItem::Playlist(PlaylistSummary { playlist_id: id?, title: self.title.clone(), subtitle: self.subtitle.clone(), thumbnail_url: self.thumbnail_url.clone(), editable: false })),
            _ => None,
        }
    }
}

impl Settings {
    /// 検索の履歴に足す（同じものは先頭へ動かす）。
    pub fn add_search(&mut self, entry: SearchHistoryEntry) {
        let key = entry.key();
        self.search_history.retain(|e| e.key() != key);
        self.search_history.insert(0, entry);
        self.search_history.truncate(SearchHistoryEntry::MAX);
    }

    pub fn load() -> Self {
        std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let path = path();
        let written = std::fs::create_dir_all(path.parent().unwrap()).and_then(|_| std::fs::write(&path, serde_json::to_string_pretty(self).expect("plain data")));
        if let Err(e) = written {
            eprintln!("settings save failed: {}", e.kind());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 前の版が置いた画面の言語（ui_language）は読み飛ばし、ほかの設定は残る（読めずに既定へ戻らない）。
    #[test]
    fn old_ui_language_is_ignored() {
        let s: Settings = serde_json::from_str(r#"{"ui_language": "ja", "original_titles": true}"#).unwrap();
        assert!(s.original_titles);
    }

    #[test]
    fn keep_playing_when_closed_is_off_by_default_and_survives_a_round_trip() {
        assert!(!Settings::default().keep_playing_when_closed);
        // 前の版のファイル（この項目が無い）も読める
        let old: Settings = serde_json::from_str("{\"send_history\":false}").unwrap();
        assert!(!old.keep_playing_when_closed);
        let on = Settings { keep_playing_when_closed: true, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.keep_playing_when_closed);
    }

    #[test]
    fn search_history_moves_repeats_to_the_front_and_keeps_30() {
        let mut settings = Settings::default();
        for i in 0..35 {
            settings.add_search(SearchHistoryEntry::query(&format!("q{i}")));
        }
        assert_eq!(settings.search_history.len(), 30);
        settings.add_search(SearchHistoryEntry::query("q20"));
        assert_eq!(settings.search_history[0].title, "q20");
        assert_eq!(settings.search_history.iter().filter(|e| e.title == "q20").count(), 1);
    }

    #[test]
    fn search_history_entries_open_what_was_remembered() {
        use wave_core::music::models::{HomeItem, PlaylistSummary};
        let playlist = HomeItem::Playlist(PlaylistSummary { playlist_id: "PL1".into(), title: "P".into(), subtitle: None, thumbnail_url: None, editable: false });
        let entry = SearchHistoryEntry::of(&playlist);
        assert_eq!(entry.key(), "playlist:PL1");
        assert!(matches!(entry.item(), Some(HomeItem::Playlist(p)) if p.playlist_id == "PL1"));
        assert_eq!(SearchHistoryEntry::query("q").item(), None);
        let show = wave_core::music::podcast::PodcastSummary { browse_id: "rss:https://example.com/f".into(), title: "S".into(), author: None, thumbnail_url: None };
        let entry = SearchHistoryEntry::podcast(&show);
        assert_eq!((entry.kind.as_str(), entry.id.as_deref(), entry.item()), ("podcast", Some("rss:https://example.com/f"), None));
    }
}
