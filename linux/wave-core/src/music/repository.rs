//! 曲・棚の取得（Windows・Android の MusicRepository と同じ呼び方）。

use serde_json::json;

use super::models::{Account, AddToPlaylistResult, AlbumPage, LikeStatus, MusicVideo, ArtistPage, HomePage, PlaylistPage, PlaylistSummary, SongPage, UpNextPage, VerifiedAccount, AlbumSummary, ArtistSummary, SearchPage, SearchSuggestions, MoodSection, HomeItem};
use super::models::{ArtistPost, ArtistRef, PlaylistSuggestions};
use super::parsers;
use super::podcast::{self, PodcastEpisode, PodcastPage, PodcastSummary};
use crate::innertube::{ApiResult, Failure, InnerTube};

/// プレイリストの並べ方: 追加した日。
pub const ORDER_ADDED: u8 = 3;
/// プレイリストの並べ方: 動画の公開日（リリース順の代わり）。
pub const ORDER_PUBLISHED: u8 = 1;

/// プレイリストの並べ方の params（Windows の PlaylistOrder と同じバイト列の base64）。
pub fn order_params(key: u8, descending: bool) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = [0xda, 0x08, 0x04, 0x08, if descending { 2 } else { 1 }, 0x10, key];
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub const SONGS_FILTER: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D";
pub const ALBUMS_FILTER: &str = "EgWKAQIYAWoKEAkQBRAKEAMQBA%3D%3D";
pub const ARTISTS_FILTER: &str = "EgWKAQIgAWoKEAkQBRAKEAMQBA%3D%3D";
pub const FEATURED_PLAYLISTS_FILTER: &str = "EgeKAQQoADgBahIQBRAEEAkQAxAKEBUQDhAREBA%3D";
pub const COMMUNITY_PLAYLISTS_FILTER: &str = "EgeKAQQoAEABahIQBRAEEAkQAxAKEBUQDhAREBA%3D";
pub const VIDEOS_FILTER: &str = "EgWKAQIQAWoSEAUQBBAJEAMQChAVEA4QERAQ";
pub const PODCASTS_FILTER: &str = "EgWKAQJQAWoKEAkQBRAKEAMQBA%3D%3D";
pub const EPISODES_FILTER: &str = "EgWKAQJIAWoKEAkQBRAKEAMQBA%3D%3D";
/// ライブラリのポッドキャスト（保存した番組）。
pub const LIBRARY_PODCASTS: &str = "FEmusic_library_non_music_audio_list";
/// 「新しいエピソード」のプレイリスト（再生の出どころ）と、その browseId。
pub const NEW_EPISODES: &str = "RDPN";
pub const NEW_EPISODES_BROWSE: &str = "VLRDPN";
pub const HOME: &str = "FEmusic_home";
pub const LIBRARY_PLAYLISTS: &str = "FEmusic_liked_playlists";
/// 高く評価した曲のプレイリスト。
pub const LIKED_SONGS: &str = "LM";

/// 高く評価した曲のプレイリストか（一覧によっては browse の形の VLLM で来る）。
pub fn is_liked_songs(playlist_id: &str) -> bool {
    playlist_id == LIKED_SONGS || playlist_id.strip_prefix("VL") == Some(LIKED_SONGS)
}
const MAX_LIBRARY_PAGES: usize = 20;
const MAX_PLAYLIST_PAGES: usize = 50;
/// チャンネルの「投稿」タブを開く params。
const POSTS_PARAMS: &str = "EgVwb3N0c_IGBAoCSgA=";

#[derive(Clone)]
pub struct MusicRepository {
    client: InnerTube,
    /// ライブ配信の検索と HLS の解決（www.youtube.com へ。認証情報を送らない）。
    live: crate::stream::live::LiveClient,
    /// この起動で作ったプレイリスト（作った時刻と一緒に。新しい順）。作った直後は YouTube のライブラリの一覧・最近の項目に
    /// しばらく出てこないので、出てくるまで（長くて CREATED_GRACE の間）一覧の先頭に足して出す。
    created: std::sync::Arc<std::sync::Mutex<Vec<(std::time::Instant, PlaylistSummary)>>>,
}

/// 作ったプレイリストを、YouTube の一覧に出てこなくても足して出す長さ。
const CREATED_GRACE: std::time::Duration = std::time::Duration::from_secs(2 * 60);

impl MusicRepository {
    pub fn new(client: InnerTube) -> Self {
        let (hl, gl) = client.locale();
        let live = crate::stream::live::LiveClient::new(hl, gl);
        Self { client, live, created: Default::default() }
    }

    /// 作ったプレイリストを覚える（一覧に先に出すため）。
    /// subtitle は一覧に出す補足（曲数など。画面の文言なのでアプリが作る）。
    fn remember_created(&self, playlist_id: &str, title: &str, subtitle: Option<String>) {
        let summary = PlaylistSummary { playlist_id: playlist_id.to_string(), title: title.to_string(), subtitle, thumbnail_url: None, editable: true };
        if let Ok(mut created) = self.created.lock() {
            created.insert(0, (std::time::Instant::now(), summary));
        }
    }

    /// この起動で作ったプレイリスト（新しい順。CREATED_GRACE を過ぎたものは除く）。作った直後に、読み直しを待たず一覧へ足すのに使う。
    pub fn recently_created(&self) -> Vec<PlaylistSummary> {
        self.pending_created(|_| false)
    }

    /// まだ一覧に出ていない作ったプレイリスト（新しい順）。古いものは忘れる。
    fn pending_created(&self, present: impl Fn(&str) -> bool) -> Vec<PlaylistSummary> {
        let Ok(mut created) = self.created.lock() else { return Vec::new() };
        created.retain(|(at, _)| at.elapsed() < CREATED_GRACE);
        created.iter().map(|(_, p)| p).filter(|p| !present(&p.playlist_id)).cloned().collect()
    }

    pub fn live(&self) -> &crate::stream::live::LiveClient {
        &self.live
    }

    pub fn client(&self) -> &InnerTube {
        &self.client
    }

    /// 曲だけに絞った検索。continuation があれば続きのページ。
    /// 絞った検索（filter は *_FILTER）の生の応答。続きなら filter は使わない。
    async fn search_raw(&self, query: &str, filter: &str, continuation: Option<&str>) -> ApiResult<serde_json::Value> {
        match continuation {
            None => self.client.post("search", json!({ "query": query, "params": filter }), true, &[]).await,
            Some(token) => self.client.post("search", json!({}), true, &[("continuation", token), ("ctoken", token)]).await,
        }
    }

    pub async fn search_albums(&self, query: &str, continuation: Option<&str>) -> ApiResult<SearchPage<AlbumSummary>> {
        Ok(parsers::search_albums(&self.search_raw(query, ALBUMS_FILTER, continuation).await?))
    }

    pub async fn search_artists(&self, query: &str, continuation: Option<&str>) -> ApiResult<SearchPage<ArtistSummary>> {
        Ok(parsers::search_artists(&self.search_raw(query, ARTISTS_FILTER, continuation).await?))
    }

    /// ライブ配信（Windows と同じく、YouTube Music の動画の検索のうちライブの印のあるものと、YouTube のライブの検索を合わせる）。
    /// 続きは YouTube のライブの検索の続き。
    pub async fn search_live(&self, query: &str, continuation: Option<&str>) -> ApiResult<SongPage> {
        if let Some(token) = continuation {
            let (songs, continuation) = self.live.search(query, Some(token)).await.ok_or(Failure::Network)?;
            return Ok(SongPage { songs, continuation });
        }
        let (music, web) = tokio::join!(self.search_raw(query, VIDEOS_FILTER, None), self.live.search(query, None));
        let music_live: Option<Vec<_>> = music.as_ref().ok().map(|root| parsers::search_songs(root).songs.into_iter().filter(|s| s.is_live).collect());
        if music_live.is_none() && web.is_none() {
            return Err(music.err().unwrap_or(Failure::Network));
        }
        let mut songs = music_live.unwrap_or_default();
        let continuation = web.as_ref().and_then(|(_, c)| c.clone());
        for song in web.map(|(s, _)| s).unwrap_or_default() {
            if !songs.iter().any(|s| s.video_id == song.video_id) {
                songs.push(song);
            }
        }
        Ok(SongPage { songs, continuation })
    }

    /// 気分・ジャンルのタイル（ジャンルの区切りの先頭に、アプリで足した Lo-Fi を入れる。Windows と同じ）。
    pub async fn moods(&self) -> ApiResult<Vec<MoodSection>> {
        let root = self.client.post("browse", json!({ "browseId": "FEmusic_moods_and_genres" }), true, &[]).await?;
        Ok(super::lofi::add_to(parsers::moods(&root)))
    }

    /// 気分・ジャンルのタイルのページ（棚の並び）。Lo-Fi はアプリで組んだページで、棚の見出しは lofi_titles。
    pub async fn mood_category(&self, params: &str, lofi_titles: &super::lofi::Titles) -> ApiResult<HomePage> {
        if params == super::lofi::PARAMS {
            return self.lofi_page(lofi_titles).await;
        }
        let root = self.client.post("browse", json!({ "browseId": "FEmusic_moods_and_genres_category", "params": params }), true, &[]).await?;
        Ok(parsers::home_page(&root))
    }

    /// Lo-Fi のページ: ライブ配信・YouTube Music のプレイリスト・みんなのプレイリストの棚。
    async fn lofi_page(&self, titles: &super::lofi::Titles) -> ApiResult<HomePage> {
        use super::lofi;
        let (lives, featured, community) = tokio::join!(
            self.search_live(lofi::LIVE_QUERY, None),
            self.search_raw(lofi::PLAYLIST_QUERY, FEATURED_PLAYLISTS_FILTER, None),
            self.search_raw(lofi::PLAYLIST_QUERY, COMMUNITY_PLAYLISTS_FILTER, None),
        );
        let mut shelves = Vec::new();
        if let Ok(page) = &lives {
            lofi::push_shelf(&mut shelves, &titles.live, page.songs.iter().take(lofi::MAX_ITEMS).cloned().map(HomeItem::Song).collect());
        }
        if let Ok(root) = &featured {
            lofi::push_shelf(&mut shelves, &titles.featured, lofi::featured(parsers::search_playlists(root).items).into_iter().map(HomeItem::Playlist).collect());
        }
        if let Ok(root) = &community {
            lofi::push_shelf(&mut shelves, &titles.community, parsers::search_playlists(root).items.into_iter().take(lofi::MAX_ITEMS).map(HomeItem::Playlist).collect());
        }
        if shelves.is_empty() {
            return Err(lives.err().unwrap_or(Failure::Network));
        }
        Ok(HomePage { shelves, continuation: None, chips: Vec::new() })
    }

    /// 打ち込み中の候補（ログインの情報は付けない）。
    pub async fn suggestions(&self, input: &str) -> ApiResult<SearchSuggestions> {
        Ok(parsers::search_suggestions(&self.client.post("music/get_search_suggestions", json!({ "input": input }), false, &[]).await?))
    }

    /// 絞り込まない検索の上位の曲（歌詞から探すのに使う）。
    pub async fn search_top_songs(&self, query: &str) -> ApiResult<Vec<super::models::Song>> {
        Ok(parsers::search_top_songs(&self.client.post("search", json!({ "query": query }), true, &[]).await?))
    }

    pub async fn search_songs(&self, query: &str, continuation: Option<&str>) -> ApiResult<SongPage> {
        let root = match continuation {
            None => self.client.post("search", json!({ "query": query, "params": SONGS_FILTER }), true, &[]).await?,
            Some(token) => self.client.post("search", json!({}), true, &[("continuation", token), ("ctoken", token)]).await?,
        };
        Ok(parsers::search_songs(&root))
    }

    /// ホーム（FEmusic_home）。chip_params で絞り込み、continuation で続き。
    pub async fn home(&self, continuation: Option<&str>, chip_params: Option<&str>) -> ApiResult<HomePage> {
        let root = match continuation {
            Some(token) => self.client.post("browse", json!({ "continuation": token }), true, &[]).await?,
            None => {
                let mut body = json!({ "browseId": HOME });
                if let Some(params) = chip_params {
                    body["params"] = json!(params);
                }
                self.client.post("browse", body, true, &[]).await?
            }
        };
        Ok(parsers::home_page(&root))
    }

    /// ライブラリのプレイリスト（続きのページまで。途中で失敗したらそこまでの分）。ログイン必須。
    /// 登録したアーティスト（続きのページまで）。2つめは、最後まで読めたか（途中で失敗・打ち切ったら false）。
    /// ライブラリの一覧（カードの並び）を続きのページまで読み、pick で拾ったものを重ねずに集める（途中で失敗したらそこまで）。
    async fn library_cards_all<T>(&self, browse_id: &str, pick: impl Fn(HomeItem) -> Option<T>, key: impl Fn(&T) -> String) -> ApiResult<Vec<T>> {
        let mut items: Vec<T> = Vec::new();
        let mut token: Option<String> = None;
        for page in 0..MAX_LIBRARY_PAGES {
            let body = match &token {
                Some(t) => json!({ "continuation": t }),
                None => json!({ "browseId": browse_id }),
            };
            let root = match self.logged_in_post("browse", body).await {
                Ok(root) => root,
                Err(e) if page == 0 => return Err(e),
                Err(_) => break,
            };
            for item in parsers::library_cards(&root).into_iter().filter_map(&pick) {
                if !items.iter().any(|x| key(x) == key(&item)) {
                    items.push(item);
                }
            }
            let next = parsers::library_continuation(&root);
            if next.is_none() || next == token {
                break;
            }
            token = next;
        }
        Ok(items)
    }

    /// ライブラリのアーティスト（曲を保存したアーティスト。Windows の LibraryArtistsAsync と同じ）。
    pub async fn library_artists(&self) -> ApiResult<Vec<ArtistSummary>> {
        self.library_cards_all("FEmusic_library_corpus_track_artists", |i| if let HomeItem::Artist(a) = i { Some(a) } else { None }, |a| a.browse_id.clone()).await
    }

    /// ライブラリのアルバム。
    pub async fn library_albums(&self) -> ApiResult<Vec<AlbumSummary>> {
        self.library_cards_all("FEmusic_liked_albums", |i| if let HomeItem::Album(a) = i { Some(a) } else { None }, |a| a.browse_id.clone()).await
    }

    /// 最近再生したアルバム・プレイリスト・アーティスト（マイライブラリの「最近」の並べ方に使う）。
    pub async fn recent_activity(&self) -> ApiResult<Vec<HomeItem>> {
        let items = parsers::library_cards(&self.logged_in_post("browse", json!({ "browseId": "FEmusic_library_landing" })).await?);
        // 作った直後でまだ出てこないプレイリストを先頭に（「最近」の並べ方で一番上に来るように）
        let present = |id: &str| items.iter().any(|i| matches!(i, HomeItem::Playlist(p) if p.playlist_id == id));
        let mut list: Vec<HomeItem> = self.pending_created(present).into_iter().map(HomeItem::Playlist).collect();
        list.extend(items);
        Ok(list)
    }

    pub async fn subscribed_artists(&self) -> ApiResult<(Vec<ArtistSummary>, bool)> {
        let mut items: Vec<ArtistSummary> = Vec::new();
        let mut token: Option<String> = None;
        let mut complete = false;
        for page in 0..MAX_LIBRARY_PAGES {
            let body = match &token {
                Some(t) => json!({ "continuation": t }),
                None => json!({ "browseId": "FEmusic_library_corpus_artists" }),
            };
            let root = match self.logged_in_post("browse", body).await {
                Ok(root) => root,
                Err(e) if page == 0 => return Err(e),
                Err(_) => break,
            };
            for item in parsers::library_cards(&root) {
                if let HomeItem::Artist(a) = item
                    && !items.iter().any(|x| x.browse_id == a.browse_id)
                {
                    items.push(a);
                }
            }
            let next = parsers::library_continuation(&root);
            if next.is_none() || next == token {
                complete = true;
                break;
            }
            token = next;
        }
        Ok((items, complete))
    }

    /// YouTube Music の新作のアルバム。
    pub async fn new_releases(&self) -> ApiResult<Vec<AlbumSummary>> {
        let root = self.client.post("browse", json!({ "browseId": "FEmusic_new_releases_albums" }), true, &[]).await?;
        Ok(parsers::new_releases(&root))
    }

    pub async fn library_playlists(&self) -> ApiResult<Vec<PlaylistSummary>> {
        let mut items: Vec<PlaylistSummary> = Vec::new();
        let mut token: Option<String> = None;
        for page in 0..MAX_LIBRARY_PAGES {
            let body = match &token {
                Some(t) => json!({ "continuation": t }),
                None => json!({ "browseId": LIBRARY_PLAYLISTS }),
            };
            let root = match self.logged_in_post("browse", body).await {
                Ok(root) => root,
                Err(e) if page == 0 => return Err(e),
                Err(_) => break,
            };
            for p in parsers::playlists(&root) {
                if !items.iter().any(|x| x.playlist_id == p.playlist_id) {
                    items.push(p);
                }
            }
            // 同じトークンが返ったら止める
            let next = parsers::library_continuation(&root);
            if next.is_none() || next == token {
                break;
            }
            token = next;
        }
        // 作った直後でまだ出てこないものを先頭に
        let mut pending = self.pending_created(|id| items.iter().any(|x| x.playlist_id == id));
        pending.extend(items);
        Ok(pending)
    }

    /// プレイリストの曲（高く評価した曲は LM）。continuation で続き。
    pub async fn playlist(&self, playlist_id: &str, continuation: Option<&str>) -> ApiResult<PlaylistPage> {
        self.playlist_in_order(playlist_id, continuation, None).await
    }

    /// プレイリストを YouTube Music の並べ方（order_params で作る）で読む。続きのページは最初の並べ方のまま返る。
    pub async fn playlist_in_order(&self, playlist_id: &str, continuation: Option<&str>, order: Option<&str>) -> ApiResult<PlaylistPage> {
        let body = match (continuation, order) {
            (Some(t), _) => json!({ "continuation": t }),
            (None, Some(params)) => json!({ "browseId": format!("VL{playlist_id}"), "params": params }),
            (None, None) => json!({ "browseId": format!("VL{playlist_id}") }),
        };
        Ok(parsers::playlist_page(&self.logged_in_post("browse", body).await?))
    }

    /// 次に流れる曲（ラジオ）。最初は video_id と playlist_id（RDAMVM<videoId>）、続きは continuation で取る。
    pub async fn up_next(&self, video_id: Option<&str>, playlist_id: Option<&str>, continuation: Option<&str>) -> ApiResult<UpNextPage> {
        let mut body = json!({ "contentCheckOk": true, "racyCheckOk": true });
        if let Some(v) = video_id {
            body["videoId"] = json!(v);
        }
        if let Some(p) = playlist_id {
            body["playlistId"] = json!(p);
        }
        if let Some(c) = continuation {
            body["continuation"] = json!(c);
        }
        Ok(parsers::up_next(&self.client.post("next", body, true, &[]).await?))
    }

    pub async fn search_podcasts(&self, query: &str, continuation: Option<&str>) -> ApiResult<SearchPage<PodcastSummary>> {
        Ok(podcast::search_podcasts(&self.search_raw(query, PODCASTS_FILTER, continuation).await?))
    }

    pub async fn search_episodes(&self, query: &str, continuation: Option<&str>) -> ApiResult<SearchPage<PodcastEpisode>> {
        Ok(podcast::search_episodes(&self.search_raw(query, EPISODES_FILTER, continuation).await?))
    }

    /// ポッドキャストの番組のページ（MPSP…）。エピソードは新しい順。
    pub async fn podcast(&self, browse_id: &str) -> ApiResult<PodcastPage> {
        let root = self.client.post("browse", json!({ "browseId": browse_id }), true, &[]).await?;
        podcast::podcast_page(&root, browse_id).ok_or(Failure::Parse)
    }

    /// 番組のページのエピソードの続き。show は番組名（行に無いのでエピソードのアーティストとして入れる）。
    /// 「新しいエピソード」の続きは行ごとに番組が付くので、show は何でもよい。
    pub async fn podcast_episodes(&self, continuation: &str, show: &ArtistRef, show_browse_id: Option<&str>) -> ApiResult<SearchPage<PodcastEpisode>> {
        let root = self.client.post("browse", json!({ "continuation": continuation }), true, &[]).await?;
        Ok(podcast::podcast_episodes(&root, show, show_browse_id))
    }

    /// ライブラリの「新しいエピソード」（VLRDPN。YouTube の分だけ、新しい順）。ログイン必須。
    /// 空のときは番組のページの形で返らないので、読めなければ空にする。RSS の回は new_episodes::merge で混ぜる。
    pub async fn new_episodes(&self) -> ApiResult<SearchPage<PodcastEpisode>> {
        let root = self.logged_in_post("browse", json!({ "browseId": NEW_EPISODES_BROWSE })).await?;
        Ok(match podcast::podcast_page(&root, NEW_EPISODES_BROWSE) {
            Some(page) => SearchPage { items: page.episodes, continuation: page.continuation },
            None => SearchPage { items: Vec::new(), continuation: None },
        })
    }

    /// ライブラリのポッドキャスト（保存した番組。続きのページまで。途中で失敗したらそこまでの分）。ログイン必須。
    pub async fn library_podcasts(&self) -> ApiResult<Vec<PodcastSummary>> {
        let mut items: Vec<PodcastSummary> = Vec::new();
        let mut token: Option<String> = None;
        for page in 0..MAX_LIBRARY_PAGES {
            let body = match &token {
                Some(t) => json!({ "continuation": t }),
                None => json!({ "browseId": LIBRARY_PODCASTS }),
            };
            let root = match self.logged_in_post("browse", body).await {
                Ok(root) => root,
                Err(e) if page == 0 => return Err(e),
                Err(_) => break,
            };
            for p in podcast::library_podcasts(&root) {
                if !items.iter().any(|x| x.browse_id == p.browse_id) {
                    items.push(p);
                }
            }
            let next = parsers::library_continuation(&root);
            if next.is_none() || next == token {
                break;
            }
            token = next;
        }
        Ok(items)
    }

    /// ポッドキャストをライブラリに保存する・外す（番組のプレイリスト PL… を高く評価するのと同じ書き込み。Windows・Android と同じ）。
    /// playlist_id は PodcastSummary::playlist_id・PodcastPage::playlist_id。ログイン必須。
    pub async fn set_podcast_saved(&self, playlist_id: &str, saved: bool) -> ApiResult<()> {
        self.set_playlist_saved(playlist_id, saved).await
    }

    /// プレイリスト（番組・アルバムの OLAK5uy_…）をライブラリに保存する・外す。
    pub async fn set_playlist_saved(&self, playlist_id: &str, saved: bool) -> ApiResult<()> {
        if !self.client.is_logged_in() {
            return Err(Failure::NotLoggedIn);
        }
        let endpoint = if saved { "like/like" } else { "like/removelike" };
        self.client.post(endpoint, json!({ "target": { "playlistId": playlist_id } }), true, &[]).await.map(|_| ())
    }

    /// ログイン必須の呼び出し。ログインの案内だけが返ったら NotLoggedIn。
    async fn logged_in_post(&self, endpoint: &str, body: serde_json::Value) -> ApiResult<serde_json::Value> {
        if !self.client.is_logged_in() {
            return Err(Failure::NotLoggedIn);
        }
        let root = self.client.post(endpoint, body, true, &[]).await?;
        if parsers::is_sign_in_prompt(&root) { Err(Failure::NotLoggedIn) } else { Ok(root) }
    }

    /// アルバムのページ（MPREb…）。
    pub async fn album(&self, browse_id: &str) -> ApiResult<AlbumPage> {
        let root = self.client.post("browse", json!({ "browseId": browse_id }), true, &[]).await?;
        parsers::album_page(&root, browse_id).ok_or(Failure::Parse)
    }

    /// アーティストのページ（UC…）。
    pub async fn artist(&self, browse_id: &str) -> ApiResult<ArtistPage> {
        let root = self.client.post("browse", json!({ "browseId": browse_id }), true, &[]).await?;
        parsers::artist_page(&root).ok_or(Failure::Parse)
    }

    /// アーティストの YouTube のチャンネルの投稿（本人のお知らせ。ライブ・ツアーの告知を拾うのに使う。Windows・Android と同じ）。
    /// www.youtube.com へ認証情報なしで送る。
    pub async fn artist_posts(&self, channel_id: &str) -> ApiResult<Vec<ArtistPost>> {
        let root = self.live.browse(channel_id, POSTS_PARAMS).await.ok_or(Failure::Network)?;
        Ok(parsers::artist_posts(&root))
    }

    /// 動画の説明文・再生回数・公開日（新作の出元の確かめに使う。Android と同じ）。www.youtube.com へ認証情報なしで送る。
    pub async fn video_facts(&self, video_id: &str) -> ApiResult<super::suspicion::VideoFacts> {
        let root = self.live.next(video_id).await.ok_or(Failure::Network)?;
        Ok(super::suspicion::video_facts(&root))
    }

    /// アーティスト（チャンネル）を登録する・登録を外す（Windows・Android と同じ）。ログイン必須。
    pub async fn set_subscribed(&self, channel_id: &str, subscribe: bool) -> ApiResult<()> {
        if !self.client.is_logged_in() {
            return Err(Failure::NotLoggedIn);
        }
        let endpoint = if subscribe { "subscription/subscribe" } else { "subscription/unsubscribe" };
        self.client.post(endpoint, json!({ "channelIds": [channel_id] }), true, &[]).await.map(|_| ())
    }

    /// 高く評価した曲を最後のページまで。最後まで読めたか（途中で切れたら false）も返す。
    pub async fn liked_songs(&self) -> ApiResult<(Vec<super::models::Song>, bool)> {
        let first = self.playlist(LIKED_SONGS, None).await?;
        let (mut songs, mut token) = (first.songs, first.continuation);
        for _ in 0..MAX_PLAYLIST_PAGES {
            let Some(t) = token.take() else { return Ok((songs, true)) };
            let Ok(next) = self.playlist(LIKED_SONGS, Some(&t)).await else { return Ok((songs, false)) };
            songs.extend(next.songs);
            token = next.continuation.filter(|n| *n != t);
        }
        Ok((songs, token.is_none()))
    }

    /// ログイン中のアカウントの名前と写真。
    pub async fn account(&self) -> ApiResult<Account> {
        let root = self.logged_in_post("account/account_menu", json!({})).await?;
        parsers::account(&root).ok_or(Failure::NotLoggedIn)
    }

    /// 今のログインが、保存した DATASYNC_ID のアカウントか（Windows の VerifiedAccountAsync と同じ）。端末の連携でアカウントの照合に使う。
    /// accounts_list の選択中のアカウントがちょうど1件で、その datasyncIdToken（"||" より前）が保存した値と同じで、
    /// 確かめている間にログインが変わっていないときだけ返す。値はログ・画面に出さない。
    pub async fn verified_account(&self) -> Option<VerifiedAccount> {
        let generation = self.client.generation();
        let saved = self.client.data_sync_id()?;
        let root = self.client.post("account/accounts_list", json!({}), true, &[]).await.ok()?;
        let mut selected: Vec<String> = parsers::account_tokens(&root).into_iter().filter(|(s, _)| *s).map(|(_, id)| id).collect();
        selected.dedup();
        (selected.len() == 1 && selected[0] == saved && self.client.generation() == generation).then_some(VerifiedAccount { generation, id: saved })
    }

    /// 曲の歌詞のタブ（MPLY…）の ID（next の最初の応答から）。無ければ None。
    pub async fn lyrics_browse_id(&self, video_id: &str) -> ApiResult<Option<String>> {
        let root = self.client.post("next", json!({ "videoId": video_id, "contentCheckOk": true, "racyCheckOk": true }), true, &[]).await?;
        Ok(parsers::lyrics_browse_id(&root))
    }

    /// 曲の、もう1つの言語（画面が日本語なら英語、それ以外なら日本語）での曲名と1人目のアーティスト名（next の最初の応答から）。
    /// 歌詞を LRCLIB で探すとき、アーティスト名が「緑黄色社会」と「Ryokuoushoku Shakai」のように言語で違う曲を一致させるため。分からなければ None。
    pub async fn names_in_other_language(&self, video_id: &str) -> ApiResult<Option<crate::lyrics::lrclib::OtherNames>> {
        let root = self.client.post_other_language("next", json!({ "videoId": video_id, "contentCheckOk": true, "racyCheckOk": true }), true, &[]).await?;
        Ok(parsers::up_next(&root).songs.into_iter().find(|s| s.video_id == video_id).and_then(|s| {
            let artist = s.artists.into_iter().next()?.name;
            Some(crate::lyrics::lrclib::OtherNames { title: s.title, artist })
        }))
    }

    /// 歌詞のタブの時刻なしの本文。無ければ None。
    pub async fn plain_lyrics_of_tab(&self, browse_id: &str) -> ApiResult<Option<crate::lyrics::SongLyrics>> {
        let root = self.client.post("browse", json!({ "browseId": browse_id }), true, &[]).await?;
        Ok(parsers::plain_lyrics(&root))
    }

    /// 曲の評価（next の最初の応答から）。分からなければ None。
    pub async fn like_status(&self, video_id: &str) -> ApiResult<Option<LikeStatus>> {
        let root = self.client.post("next", json!({ "videoId": video_id, "contentCheckOk": true, "racyCheckOk": true }), true, &[]).await?;
        Ok(parsers::like_status(&root, video_id))
    }

    /// 「高く評価」を付ける・外す。ログイン必須。
    pub async fn set_liked(&self, video_id: &str, liked: bool) -> ApiResult<()> {
        if !self.client.is_logged_in() {
            return Err(Failure::NotLoggedIn);
        }
        let endpoint = if liked { "like/like" } else { "like/removelike" };
        self.client.post(endpoint, json!({ "target": { "videoId": video_id } }), true, &[]).await.map(|_| ())
    }

    /// プレイリストの中の曲の videoId を全部読む。最後まで読めなければ None（重複を確かめられない）。
    pub async fn scan_playlist(&self, playlist_id: &str) -> Option<std::collections::HashSet<String>> {
        let mut ids = std::collections::HashSet::new();
        let mut token: Option<String> = None;
        for _ in 0..MAX_PLAYLIST_PAGES {
            let page = self.playlist(playlist_id, token.as_deref()).await.ok()?;
            ids.extend(page.songs.into_iter().map(|s| s.video_id));
            match page.continuation {
                None if page.end_confirmed => return Some(ids),
                None => return None,
                next => token = next,
            }
        }
        None
    }

    /// 曲をプレイリストに追加する。先に全ページを読んで重複を確かめ、読めなければ追加しない（known_empty なら確かめない）。
    pub async fn add_to_playlist(&self, playlist_id: &str, video_id: &str, known_empty: bool) -> AddToPlaylistResult {
        if !known_empty {
            match self.scan_playlist(playlist_id).await {
                None => return AddToPlaylistResult::NotChecked,
                Some(ids) if ids.contains(video_id) => return AddToPlaylistResult::AlreadyInPlaylist,
                Some(_) => {}
            }
        }
        if self.edit_playlist(playlist_id, json!({ "action": "ACTION_ADD_VIDEO", "addedVideoId": video_id })).await {
            AddToPlaylistResult::Added
        } else {
            AddToPlaylistResult::Failed
        }
    }

    /// プレイリストから曲を外す（set_video_id はプレイリストの中の項目の ID）。
    pub async fn remove_from_playlist(&self, playlist_id: &str, video_id: &str, set_video_id: &str) -> bool {
        self.edit_playlist(playlist_id, json!({ "action": "ACTION_REMOVE_VIDEO", "setVideoId": set_video_id, "removedVideoId": video_id })).await
    }

    async fn edit_playlist(&self, playlist_id: &str, action: serde_json::Value) -> bool {
        if !self.client.is_logged_in() {
            return false;
        }
        let id = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let result = self.client.post("browse/edit_playlist", json!({ "playlistId": id, "actions": [action] }), true, &[]).await;
        result.is_ok_and(|root| root.get("status").and_then(|s| s.as_str()) == Some("STATUS_SUCCEEDED"))
    }

    /// 非公開のプレイリストを作る。作った playlistId を返す。
    pub async fn create_playlist(&self, title: &str) -> ApiResult<String> {
        if !self.client.is_logged_in() {
            return Err(Failure::NotLoggedIn);
        }
        let root = self.client.post("playlist/create", json!({ "title": title, "privacyStatus": "PRIVATE" }), true, &[]).await?;
        let id = root.get("playlistId").and_then(|p| p.as_str()).map(String::from).ok_or(Failure::Parse)?;
        self.remember_created(&id, title, None);
        Ok(id)
    }

    /// 非公開のプレイリストを曲を入れて作る（曲はまとめて渡す。YouTube は同じ曲を2つ入れない）。作った playlistId を返す。
    /// subtitle は一覧に出てくるまで先頭に足して出すときの補足（曲数。画面の文言なのでアプリが作る）。
    pub async fn create_playlist_with(&self, title: &str, video_ids: &[String], subtitle: &str) -> ApiResult<String> {
        if !self.client.is_logged_in() {
            return Err(Failure::NotLoggedIn);
        }
        let root = self.client.post("playlist/create", json!({ "title": title, "privacyStatus": "PRIVATE", "videoIds": video_ids }), true, &[]).await?;
        let id = root.get("playlistId").and_then(|p| p.as_str()).map(String::from).ok_or(Failure::Parse)?;
        self.remember_created(&id, title, Some(subtitle.to_string()));
        Ok(id)
    }

    /// 自分のプレイリストの候補（おすすめの曲）を読む。token は最初のページの suggestions_continuation か、前の候補の reload（「更新」）。
    /// 候補の棚が無ければ Ok(None)。
    pub async fn playlist_suggestions(&self, token: &str) -> ApiResult<Option<PlaylistSuggestions>> {
        Ok(parsers::playlist_suggestions(&self.logged_in_post("browse", json!({ "continuation": token })).await?))
    }

    /// 曲に見せる映像（next の最初の応答から）。無ければ None。
    pub async fn music_video(&self, video_id: &str) -> ApiResult<Option<MusicVideo>> {
        let root = self.client.post("next", json!({ "videoId": video_id, "contentCheckOk": true, "racyCheckOk": true }), true, &[]).await?;
        Ok(parsers::music_video_of(&root, video_id))
    }

    /// 再生履歴の曲（最初のページ。新しい順）。ログイン必須。
    /// 再生履歴を区切り（「今日」など）ごとに。ログイン必須。
    pub async fn history_sections(&self) -> ApiResult<Vec<(Option<String>, Vec<super::models::Song>)>> {
        Ok(parsers::history_sections(&self.logged_in_post("browse", json!({ "browseId": "FEmusic_history" })).await?))
    }

    pub async fn history(&self) -> ApiResult<Vec<super::models::Song>> {
        Ok(parsers::history_songs(&self.logged_in_post("browse", json!({ "browseId": "FEmusic_history" })).await?))
    }
}

#[cfg(test)]
mod order_tests {
    use super::*;

    #[test]
    fn order_params_match_the_base64_of_the_sort_bytes() {
        // [0xda, 0x08, 0x04, 0x08, 0x02, 0x10, 0x03] → 2ggECAIQAw==
        assert_eq!(order_params(ORDER_ADDED, true), "2ggECAIQAw==");
        assert_eq!(order_params(ORDER_PUBLISHED, false), "2ggECAEQAQ==");
    }
}
