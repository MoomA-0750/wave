//! 統計の行に出すアートワークと、再生できる曲の解決（Windows の ListenArtwork と同じ）。聴取ログには画像が入っていない
//! （Spotify の取り込みは曲名とアーティストだけ）ので、画面に出す行だけを YouTube Music で検索して見つけ、
//! 結果を ~/.local/share/wave/listen-art.json に覚える（同じ曲は二度検索しない。通信の失敗は覚えない）。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use wave_core::music::models::{AlbumRef, ArtistRef, Song};
use wave_core::music::repository::MusicRepository;
use wave_core::stats::ListenEntry;

/// 同時に検索する数。
const PARALLEL: usize = 8;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Cached {
    video_id: Option<String>,
    album: Option<String>,
    album_id: Option<String>,
    thumb: Option<String>,
    duration: Option<u32>,
}

struct Inner {
    cache: HashMap<String, Cached>,
    dirty: bool,
    path: PathBuf,
}

#[derive(Clone)]
pub struct ListenArt {
    inner: Arc<Mutex<Inner>>,
    limit: Arc<tokio::sync::Semaphore>,
}

fn key_of(title: &str, artist: &str) -> String {
    format!("{}\u{1}{}", title.trim().to_lowercase(), artist.trim().to_lowercase())
}

fn key(e: &ListenEntry) -> String {
    key_of(&e.title, &e.artist)
}

/// YouTube Music の曲の ID か（Spotify の取り込み・RSS のエピソードではない）。
pub fn is_real(video_id: &str) -> bool {
    !video_id.starts_with("spotify:") && !video_id.starts_with("ext:")
}

/// 検索の結果から、この記録の曲を選ぶ（同じ ID → 同じ曲名で最初のアーティストが含まれる → 同じ曲名）。
fn pick(e: &ListenEntry, songs: &[Song]) -> Option<Cached> {
    let title = e.title.trim().to_lowercase();
    let first_artist = e.artist.split(',').next().unwrap_or("").trim().to_lowercase();
    let same_title = |s: &&Song| s.title.trim().to_lowercase() == title;
    let found = songs
        .iter()
        .find(|s| is_real(&e.video_id) && s.video_id == e.video_id)
        .or_else(|| songs.iter().filter(same_title).find(|s| s.artists_text().to_lowercase().contains(&first_artist)))
        .or_else(|| songs.iter().find(same_title))?;
    Some(Cached { video_id: Some(found.video_id.clone()), album: found.album.as_ref().map(|a| a.title.clone()), album_id: found.album.as_ref().and_then(|a| a.browse_id.clone()), thumb: found.thumbnail_url.clone(), duration: found.duration_seconds })
}

fn build(e: &ListenEntry, hit: &Cached) -> Song {
    let album = e.album.clone().or_else(|| hit.album.clone()).filter(|a| !a.is_empty());
    Song {
        video_id: hit.video_id.clone().unwrap_or_else(|| e.video_id.clone()),
        title: e.title.clone(),
        artists: vec![ArtistRef { name: e.artist.clone(), browse_id: None }],
        album: album.map(|title| AlbumRef { title, browse_id: hit.album_id.clone() }),
        duration_seconds: e.duration_seconds.or(hit.duration),
        thumbnail_url: hit.thumb.clone().or_else(|| is_real(&e.video_id).then(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", e.video_id))),
        kind: None,
        is_live: false,
    }
}

impl ListenArt {
    pub fn open() -> Self {
        Self::open_at(glib::user_data_dir().join("wave").join("listen-art.json"))
    }

    pub fn open_at(path: PathBuf) -> Self {
        let cache = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Self { inner: Arc::new(Mutex::new(Inner { cache, dirty: false, path })), limit: Arc::new(tokio::sync::Semaphore::new(PARALLEL)) }
    }

    /// 検索せずに、今わかっている範囲で作った曲。覚えてあればアートワーク付き（true）、無ければ記録の中身だけ（false）。
    /// 画面はまずこれで行を出し、false のものは `song` で探してから差し替える。
    pub fn quick(&self, e: &ListenEntry) -> (Song, bool) {
        let inner = self.inner.lock().unwrap();
        match inner.cache.get(&key(e)) {
            Some(hit) => (build(e, hit), true),
            None => (build(e, &Cached::default()), false),
        }
    }

    /// この記録の曲（アートワーク付き）。見つからなければ記録の中身だけの曲。通信の失敗は覚えず、None を返す。
    pub async fn song(&self, repo: &MusicRepository, e: &ListenEntry) -> Option<Song> {
        if let Some(hit) = self.inner.lock().unwrap().cache.get(&key(e)).cloned() {
            return Some(build(e, &hit));
        }
        let _permit = self.limit.acquire().await.ok()?;
        let query = format!("{} {}", e.title, e.artist);
        let (repo, entry) = (repo.clone(), e.clone());
        let page = crate::runtime::run(async move { repo.search_songs(&query, None).await }).await.ok()?;
        let found = pick(e, &page.songs);
        let hit = found.clone().unwrap_or_default();
        if found.is_some() {
            let mut inner = self.inner.lock().unwrap();
            inner.cache.insert(key(&entry), hit.clone());
            inner.dirty = true;
        } else {
            // 見つからなかったことも覚える（次に開いたとき探し直さない）
            let mut inner = self.inner.lock().unwrap();
            inner.cache.insert(key(&entry), Cached::default());
            inner.dirty = true;
        }
        Some(build(e, &hit))
    }

    /// 本人が選んだ対応づけ（この曲名・アーティストは、この YouTube Music の曲）を覚える。検索の結果より優先する。
    pub fn set_match(&self, e: &ListenEntry, song: &Song) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.cache.insert(
                key(e),
                Cached { video_id: Some(song.video_id.clone()), album: song.album.as_ref().map(|a| a.title.clone()), album_id: song.album.as_ref().and_then(|a| a.browse_id.clone()), thumb: song.thumbnail_url.clone(), duration: song.duration_seconds },
            );
            inner.dirty = true;
        }
        self.save();
    }

    /// 覚えた結果をファイルに書く（画面の行を解決し終えたあとに呼ぶ）。
    pub fn save(&self) {
        let (json, path) = {
            let mut inner = self.inner.lock().unwrap();
            if !inner.dirty {
                return;
            }
            inner.dirty = false;
            (serde_json::to_string(&inner.cache).expect("plain data always serializes"), inner.path.clone())
        };
        let result = std::fs::create_dir_all(path.parent().expect("file has a parent")).and_then(|_| {
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, json)?;
            std::fs::rename(tmp, &path)
        });
        if let Err(e) = result {
            eprintln!("listen art save failed: {}", e.kind());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wave_core::stats::SOURCE_SPOTIFY_IMPORT;

    fn entry(video: &str, title: &str, artist: &str) -> ListenEntry {
        ListenEntry { id: "1".into(), device_id: "spotify:iOS".into(), video_id: video.into(), title: title.into(), artist: artist.into(), album: None, duration_seconds: None, played_at_ms: 0, listened_seconds: 200, source: SOURCE_SPOTIFY_IMPORT.into() }
    }

    fn song(id: &str, title: &str, artist: &str) -> Song {
        Song { video_id: id.into(), title: title.into(), artists: vec![ArtistRef { name: artist.into(), browse_id: None }], album: None, duration_seconds: Some(200), thumbnail_url: Some(format!("t{id}")), kind: None, is_live: false }
    }

    #[test]
    fn match_prefers_same_title_and_artist_over_same_title_only() {
        let e = entry("spotify:track:1", "Song", "Alpha, Beta");
        let songs = vec![song("x", "Song", "Other"), song("y", "song", "Alpha")];
        assert_eq!(pick(&e, &songs).unwrap().video_id.as_deref(), Some("y"));
        assert_eq!(pick(&e, &[song("x", "Song", "Other")]).unwrap().video_id.as_deref(), Some("x"));
        assert!(pick(&e, &[song("z", "Different", "Alpha")]).is_none());
    }

    #[test]
    fn rows_use_the_remembered_match_and_fall_back_to_the_log_entry() {
        let dir = std::env::temp_dir().join(format!("wave-art-test-{}", std::process::id()));
        let art = ListenArt::open_at(dir.join("listen-art.json"));
        let e = entry("spotify:track:1", "Song", "Alpha");
        let (quick, known) = art.quick(&e);
        assert!(!known);
        assert_eq!((quick.video_id.as_str(), quick.thumbnail_url), ("spotify:track:1", None));
        art.set_match(&e, &song("y", "Song", "Alpha"));
        let (quick, known) = art.quick(&e);
        assert!(known);
        assert_eq!((quick.video_id.as_str(), quick.thumbnail_url.as_deref()), ("y", Some("ty")));
        // 開き直しても覚えている
        assert!(ListenArt::open_at(dir.join("listen-art.json")).quick(&e).1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
