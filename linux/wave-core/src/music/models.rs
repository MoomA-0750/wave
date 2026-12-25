//! 画面に依らない曲・棚などの表現（Windows の Wave.Core.Music.Models と同じ形）。

use serde::{Deserialize, Serialize};

/// 曲。ダウンロードの目録にも書く（JSON の名前は Windows と同じ）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Song {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub album: Option<AlbumRef>,
    pub duration_seconds: Option<u32>,
    pub thumbnail_url: Option<String>,
    /// 曲の種類（musicVideoType。MUSIC_VIDEO_TYPE_ATV は音源、_OMV は公式の MV、_UGC は投稿者の動画）。
    #[serde(default)]
    pub kind: Option<String>,
    /// ライブ配信（長さもシークも無い）。
    #[serde(default)]
    pub is_live: bool,
}

impl Song {
    pub fn artists_text(&self) -> String {
        self.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
    }

    /// 「アーティスト • アルバム」の1行。
    pub fn subtitle(&self) -> String {
        [Some(self.artists_text()), self.album.as_ref().map(|a| a.title.clone())]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" • ")
    }
}

/// 再生バーに出す曲の長さ（ミリ秒）。流れの実際の長さ（stream_ms）は YouTube の長さ（一覧・キューに出す listed_seconds）より
/// 1秒ほど短いことが多く、秒で切り捨てると「3:06」の曲が「3:05」と出て食い違う。差が2秒以内なら YouTube の長さに合わせる。
/// 大きく違う（別の版の音源など）ときと、YouTube の長さが無いときは流れの長さ。
pub fn shown_length_ms(stream_ms: Option<u64>, listed_seconds: Option<u32>) -> Option<u64> {
    let listed = listed_seconds.filter(|s| *s > 0).map(|s| u64::from(s) * 1000);
    match (stream_ms, listed) {
        (Some(stream), Some(listed)) if stream.abs_diff(listed) <= 2000 => Some(listed),
        (Some(stream), _) => Some(stream),
        (None, listed) => listed,
    }
}

#[cfg(test)]
mod length_tests {
    use super::shown_length_ms;

    #[test]
    fn shown_length_follows_the_listed_length_when_close() {
        // 実際は 185.8 秒、YouTube は 3:06
        assert_eq!(shown_length_ms(Some(185_800), Some(186)), Some(186_000));
        assert_eq!(shown_length_ms(Some(187_500), Some(186)), Some(186_000));
        // 大きく違えば流れの長さ
        assert_eq!(shown_length_ms(Some(200_000), Some(186)), Some(200_000));
        assert_eq!(shown_length_ms(Some(185_800), None), Some(185_800));
        assert_eq!(shown_length_ms(None, Some(186)), Some(186_000));
        assert_eq!(shown_length_ms(None, None), None);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ArtistRef {
    pub name: String,
    pub browse_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AlbumRef {
    pub title: String,
    pub browse_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SongPage {
    pub songs: Vec<Song>,
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistSummary {
    pub playlist_id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub thumbnail_url: Option<String>,
    pub editable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlbumSummary {
    pub browse_id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub thumbnail_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArtistSummary {
    pub browse_id: String,
    pub name: String,
    pub subtitle: Option<String>,
    pub thumbnail_url: Option<String>,
}

/// ホームの棚の1枚。曲・アルバム・プレイリスト・アーティスト・ポッドキャストの番組が混ざる。
#[derive(Debug, Clone, PartialEq)]
pub enum HomeItem {
    Song(Song),
    Album(AlbumSummary),
    Playlist(PlaylistSummary),
    Artist(ArtistSummary),
    /// ポッドキャストの番組（`MPSP…`）。押すと番組の画面を開く。右クリックの「再生」は出さない。
    Podcast(super::podcast::PodcastSummary),
}

impl HomeItem {
    pub fn title(&self) -> &str {
        match self {
            HomeItem::Song(s) => &s.title,
            HomeItem::Album(a) => &a.title,
            HomeItem::Playlist(p) => &p.title,
            HomeItem::Artist(a) => &a.name,
            HomeItem::Podcast(p) => &p.title,
        }
    }

    pub fn subtitle(&self) -> Option<String> {
        match self {
            HomeItem::Song(s) => Some(s.subtitle()),
            HomeItem::Album(a) => a.subtitle.clone(),
            HomeItem::Playlist(p) => p.subtitle.clone(),
            HomeItem::Artist(a) => a.subtitle.clone(),
            HomeItem::Podcast(p) => p.author.clone(),
        }
    }

    pub fn thumbnail_url(&self) -> Option<&str> {
        match self {
            HomeItem::Song(s) => s.thumbnail_url.as_deref(),
            HomeItem::Album(a) => a.thumbnail_url.as_deref(),
            HomeItem::Playlist(p) => p.thumbnail_url.as_deref(),
            HomeItem::Artist(a) => a.thumbnail_url.as_deref(),
            HomeItem::Podcast(p) => p.thumbnail_url.as_deref(),
        }
    }

    /// 高く評価した曲（LM）のプレイリストか。YouTube Music の題（「Liked Music」）と親指の絵で来るので、
    /// 画面ではライブラリと同じくアプリの題と絵で出す。
    pub fn is_liked_songs(&self) -> bool {
        matches!(self, HomeItem::Playlist(p) if super::repository::is_liked_songs(&p.playlist_id))
    }
}

#[cfg(test)]
mod home_item_tests {
    use super::*;

    fn playlist(id: &str) -> HomeItem {
        HomeItem::Playlist(PlaylistSummary { playlist_id: id.into(), title: "Liked Music".into(), subtitle: None, thumbnail_url: None, editable: false })
    }

    #[test]
    fn liked_songs_playlist_is_told() {
        assert!(playlist("LM").is_liked_songs());
        assert!(playlist("VLLM").is_liked_songs());
        assert!(!playlist("PLx").is_liked_songs());
        assert!(!playlist("LMx").is_liked_songs());
        assert!(!HomeItem::Artist(ArtistSummary { browse_id: "LM".into(), name: "LM".into(), subtitle: None, thumbnail_url: None }).is_liked_songs());
    }
}

/// ホームの棚。見出しは応答の表示のまま（言語に依るので判定に使わない）。
#[derive(Debug, Clone, PartialEq)]
pub struct HomeShelf {
    pub title: String,
    pub strapline: Option<String>,
    pub items: Vec<HomeItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HomeChip {
    pub title: String,
    pub params: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HomePage {
    pub shelves: Vec<HomeShelf>,
    pub continuation: Option<String>,
    pub chips: Vec<HomeChip>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistPage {
    pub title: Option<String>,
    pub songs: Vec<Song>,
    /// 曲ごとのプレイリストの中の項目の ID（外すのに使う。取れなければ None）。
    pub set_video_ids: Vec<Option<String>>,
    /// 自分で編集できるプレイリスト（曲を外せる）。
    pub editable: bool,
    /// 最後のページだと確かめられた（続きのトークンも、続きらしい印も無い）。
    pub end_confirmed: bool,
    pub continuation: Option<String>,
    pub subtitle: Option<String>,
    pub thumbnail_url: Option<String>,
    /// YouTube Music に並べ替えてもらえる（追加した日・リリース日の並べ替えのメニューがある。Mac と同じく sortFilterSubMenuRenderer で見る）。
    pub sortable: bool,
    /// 最初のページの sectionList の続きのトークン。自分のプレイリスト（editable）なら候補（おすすめの曲）の棚が来る。
    pub suggestions_continuation: Option<String>,
}

/// 自分のプレイリストの候補（おすすめの曲）。reload は「更新」で別の候補を読むトークン。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlaylistSuggestions {
    pub songs: Vec<Song>,
    pub reload: Option<String>,
}

/// 次に流れる曲（ラジオ）。
#[derive(Debug, Clone, PartialEq)]
pub struct UpNextPage {
    pub songs: Vec<Song>,
    pub continuation: Option<String>,
    pub playlist_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlbumPage {
    pub browse_id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub artists: Vec<ArtistRef>,
    pub thumbnail_url: Option<String>,
    pub playlist_id: Option<String>,
    pub songs: Vec<Song>,
    /// ライブラリに保存しているか。ログインしていない・保存のボタンが無ければ None。
    pub saved: Option<bool>,
    /// 保存・外すときに送るプレイリスト（OLAK5uy_…）。保存のボタンの行き先、無ければ playlist_id。
    pub save_playlist_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlbumShelf {
    pub title: String,
    pub albums: Vec<AlbumSummary>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArtistPage {
    pub name: String,
    pub thumbnail_url: Option<String>,
    pub top_songs: Vec<Song>,
    /// 「すべての曲」のプレイリスト。
    pub all_songs_playlist_id: Option<String>,
    pub album_shelves: Vec<AlbumShelf>,
    /// 動画の棚（MV・YouTube の動画）。
    pub videos: Vec<Song>,
    /// 登録（サブスクライブ）に使うチャンネル。
    pub channel_id: Option<String>,
    /// 登録しているか（分からなければ None）。
    pub subscribed: Option<bool>,
}

/// アーティストの YouTube のチャンネルの投稿（本人のお知らせ）。published_text は「2 日前」など応答の表示のまま。
#[derive(Debug, Clone, PartialEq)]
pub struct ArtistPost {
    pub post_id: String,
    pub text: String,
    pub published_text: Option<String>,
    pub image_url: Option<String>,
}

impl ArtistPost {
    pub fn url(&self) -> String {
        format!("https://www.youtube.com/post/{}", self.post_id)
    }
}

/// ログイン中のアカウント（名前と写真）。
#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub name: Option<String>,
    pub photo_url: Option<String>,
}

/// 曲の評価。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LikeStatus {
    Like,
    Dislike,
    Indifferent,
}

/// プレイリストへの追加の結果（Android 版の決定 G-1: 先に全ページを読んで重複を確かめる）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddToPlaylistResult {
    Added,
    AlreadyInPlaylist,
    /// 全ページを読めず、重複を確かめられなかったので足さなかった。
    NotChecked,
    Failed,
}

/// 音源と MV の時刻の対応の1区間（MV には前奏や間奏が足されていて、同じ時刻にはならない）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeSegment {
    pub primary_start_ms: u64,
    pub counterpart_start_ms: u64,
    pub duration_ms: u64,
}

/// 曲に見せる映像（Windows・Android の MusicVideo と同じ）。segments が空なら曲そのものが映像（時刻は同じ）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicVideo {
    pub video_id: String,
    pub segments: Vec<TimeSegment>,
}

impl MusicVideo {
    /// 曲の position_ms に当たる映像の時刻。対応する区間の外（MV に無い部分）なら None。
    pub fn video_position_of(&self, position_ms: u64) -> Option<u64> {
        if self.segments.is_empty() {
            return Some(position_ms);
        }
        self.segments
            .iter()
            .find(|s| position_ms >= s.primary_start_ms && position_ms < s.primary_start_ms + s.duration_ms)
            .map(|s| s.counterpart_start_ms + (position_ms - s.primary_start_ms))
    }
}

/// 確かめたログインのアカウント（端末の連携の照合に使う）。id は DATASYNC_ID なので、外へ送らない・ログに出さない。
#[derive(Clone, PartialEq, Eq)]
pub struct VerifiedAccount {
    pub generation: u64,
    pub id: String,
}

impl std::fmt::Debug for VerifiedAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "VerifiedAccount(generation={})", self.generation)
    }
}

/// 検索の結果の1ページ（続きのトークンつき）。
#[derive(Debug, Clone, PartialEq)]
pub struct SearchPage<T> {
    pub items: Vec<T>,
    pub continuation: Option<String>,
}

/// 打ち込み中の候補（語の候補と、曲・アルバム・アーティストの行）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchSuggestions {
    pub queries: Vec<String>,
    pub songs: Vec<Song>,
    pub albums: Vec<AlbumSummary>,
    pub artists: Vec<ArtistSummary>,
}

/// 気分・ジャンルのタイル（押すとその棚のページ）。color はタイルの左の帯の色（ARGB）。
#[derive(Debug, Clone, PartialEq)]
pub struct MoodCategory {
    pub title: String,
    pub params: String,
    pub color: Option<u32>,
}

/// 気分・ジャンルのページの1区切り（「気分」「ジャンル」など）。
#[derive(Debug, Clone, PartialEq)]
pub struct MoodSection {
    pub title: String,
    pub categories: Vec<MoodCategory>,
}
