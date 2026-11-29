//! この端末の聴取ログ（ADR-0018 の 4。Windows の ListenStore と同じ考え）。端末の中に先に保存する。
//! 保存先は ~/.local/share/wave/listens.jsonl（1行に1件）。聴くたびの記録は末尾へ追記するだけで全体を書き直さず、
//! 取り込み・上限の切り詰め・消去のときだけ一時ファイルへ書いて置き換える。端末の ID は listens-device.txt。
//! 中継への同期は今回はやらない。記録の入切は設定の `record_listens`（既定は入）。

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use wave_core::music::models::Song;
use wave_core::stats::log;
use wave_core::stats::summary::{self, StatsPeriod, StatsSummary};
use wave_core::stats::{Day, ListenEntry, Zone, source_of, spotify_import};

/// 上限を超えてから切り詰めるまでの余裕（追記のたびに全体を書き直さないため）。
const SLACK: usize = 1000;

fn data_dir() -> PathBuf {
    glib::user_data_dir().join("wave")
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

unsafe extern "C" {
    fn tzset();
}

/// この端末の時間帯（libc の localtime）。
pub struct LocalZone;

impl Zone for LocalZone {
    fn offset_secs(&self, utc_ms: i64) -> i64 {
        // SAFETY: localtime_r は渡した tm にだけ書く。tzset で TZ を読ませてから呼ぶ。
        unsafe {
            tzset();
            let t: libc::time_t = utc_ms.div_euclid(1000);
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&t, &mut tm).is_null() { 0 } else { tm.tm_gmtoff }
        }
    }
}

struct Inner {
    device_id: String,
    entries: Vec<ListenEntry>,
    path: PathBuf,
    /// 追記した結果、行数が上限を大きく超えていないか見るための、ファイルの行数。
    lines: usize,
}

/// 聴取ログ。どのスレッドからも使える。
#[derive(Clone)]
pub struct ListenStore {
    inner: Arc<Mutex<Inner>>,
}

fn parse_lines(text: &str) -> Vec<ListenEntry> {
    text.lines().filter_map(|l| serde_json::from_str::<ListenEntry>(l).ok()).collect()
}

fn write_all(path: &std::path::Path, entries: &[ListenEntry]) -> std::io::Result<()> {
    std::fs::create_dir_all(path.parent().expect("file has a parent"))?;
    let tmp = path.with_extension("jsonl.tmp");
    {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        for e in entries {
            serde_json::to_writer(&mut out, e)?;
            out.write_all(b"\n")?;
        }
        out.flush()?;
    }
    std::fs::rename(tmp, path)
}

impl ListenStore {
    pub fn open() -> Self {
        Self::open_in(data_dir())
    }

    pub fn open_in(dir: PathBuf) -> Self {
        let path = dir.join("listens.jsonl");
        let mut entries = std::fs::read_to_string(&path).map(|t| parse_lines(&t)).unwrap_or_default();
        let lines = entries.len();
        let device_path = dir.join("listens-device.txt");
        let device_id = match std::fs::read_to_string(&device_path) {
            Ok(id) if !id.trim().is_empty() => id.trim().to_string(),
            _ => {
                let id = new_device_id();
                let _ = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&device_path, &id));
                id
            }
        };
        // 取り込み済みの Spotify の端末名のゆれ（OS / osx / ios など）をそろえる
        let mut changed = entries.len() > log::LIMIT;
        for e in &mut entries {
            let fixed = spotify_import::normalize_device(&e.device_id);
            if fixed != e.device_id {
                e.device_id = fixed;
                changed = true;
            }
        }
        log::trim(&mut entries);
        let mut inner = Inner { device_id, entries, path, lines };
        if changed {
            inner.rewrite();
        }
        Self { inner: Arc::new(Mutex::new(inner)) }
    }

    pub fn device_id(&self) -> String {
        self.inner.lock().unwrap().device_id.clone()
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().entries.len()
    }

    /// 全件を読むだけの使い方（集計・一覧）。コピーしない。
    pub fn with_entries<R>(&self, f: impl FnOnce(&[ListenEntry]) -> R) -> R {
        f(&self.inner.lock().unwrap().entries)
    }

    pub fn summarize(&self, period: StatsPeriod, top: usize) -> StatsSummary {
        self.with_entries(|e| summary::summarize(e, period, now_ms(), &LocalZone, top))
    }

    pub fn summarize_range(&self, from: Day, to: Day, top: usize) -> StatsSummary {
        self.with_entries(|e| summary::summarize_range(e, from, to, now_ms(), &LocalZone, top))
    }

    /// 1回聴いた（30秒か曲長の半分に達した）。末尾へ追記する。
    pub fn record(&self, song: &Song, listened_seconds: u32) {
        let mut inner = self.inner.lock().unwrap();
        let now = now_ms();
        let entry = ListenEntry {
            id: format!("{}:{now}:{}", inner.device_id, song.video_id),
            device_id: inner.device_id.clone(),
            video_id: song.video_id.clone(),
            title: song.title.clone(),
            artist: song.artists_text(),
            album: song.album.as_ref().map(|a| a.title.clone()),
            duration_seconds: song.duration_seconds,
            played_at_ms: now,
            listened_seconds,
            source: source_of(&song.video_id).into(),
        };
        if inner.entries.iter().rev().take(50).any(|e| e.id == entry.id) {
            return;
        }
        inner.append(entry);
    }

    /// 外から来た記録（YouTube の履歴・Google）を足す。足した件数を返す。
    pub fn import(&self, incoming: Vec<ListenEntry>) -> usize {
        let mut inner = self.inner.lock().unwrap();
        let added = log::import(&mut inner.entries, incoming);
        if added > 0 {
            inner.rewrite();
        }
        added
    }

    /// Spotify の履歴を足す（同じ曲が 2 分以内なら同じ再生。拡張版を残す）。
    pub fn import_spotify(&self, incoming: Vec<ListenEntry>) -> usize {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.entries.len();
        let added = log::import_spotify(&mut inner.entries, incoming);
        if added > 0 || inner.entries.len() != before {
            inner.rewrite();
        }
        added
    }

    /// 条件に合う記録を消す（取り込みの作り直し用）。
    pub fn remove_where(&self, matches: impl Fn(&ListenEntry) -> bool) -> usize {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.entries.len();
        inner.entries.retain(|e| !matches(e));
        let removed = before - inner.entries.len();
        if removed > 0 {
            inner.rewrite();
        }
        removed
    }

    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.entries.clear();
        inner.rewrite();
    }
}

fn new_device_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("os random");
    hex::encode(bytes)
}

impl Inner {
    fn append(&mut self, entry: ListenEntry) {
        let line = serde_json::to_string(&entry).expect("plain data always serializes");
        self.entries.push(entry);
        self.lines += 1;
        if self.entries.len() > log::LIMIT + SLACK {
            log::trim(&mut self.entries);
            self.rewrite();
            return;
        }
        let result = std::fs::create_dir_all(self.path.parent().expect("file has a parent"))
            .and_then(|_| std::fs::OpenOptions::new().create(true).append(true).open(&self.path))
            .and_then(|mut f| writeln!(f, "{line}"));
        if let Err(e) = result {
            eprintln!("listen log append failed: {}", e.kind());
        }
    }

    fn rewrite(&mut self) {
        match write_all(&self.path, &self.entries) {
            Ok(()) => self.lines = self.entries.len(),
            Err(e) => eprintln!("listen log write failed: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wave_core::music::models::ArtistRef;

    fn song(id: &str) -> Song {
        Song { video_id: id.into(), title: format!("曲{id}"), artists: vec![ArtistRef { name: "X".into(), browse_id: None }], album: None, duration_seconds: Some(200), thumbnail_url: None, kind: None, is_live: false }
    }

    fn dir() -> PathBuf {
        let mut bytes = [0u8; 6];
        getrandom::fill(&mut bytes).unwrap();
        std::env::temp_dir().join(format!("wave-listens-test-{}", hex::encode(bytes)))
    }

    #[test]
    fn records_are_appended_and_survive_a_reopen() {
        let d = dir();
        let store = ListenStore::open_in(d.clone());
        store.record(&song("a"), 40);
        store.record(&song("b"), 50);
        let id = store.device_id();
        let again = ListenStore::open_in(d.clone());
        assert_eq!(again.len(), 2);
        assert_eq!(again.device_id(), id);
        assert_eq!(again.with_entries(|e| e[1].listened_seconds), 50);
        assert_eq!(std::fs::read_to_string(d.join("listens.jsonl")).unwrap().lines().count(), 2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn rss_episodes_are_recorded_with_the_rss_source() {
        let d = dir();
        let store = ListenStore::open_in(d.clone());
        store.record(&song("ext:https://x/a.mp3"), 60);
        assert_eq!(store.with_entries(|e| e[0].source.clone()), "rss");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn clear_and_remove_rewrite_the_file() {
        let d = dir();
        let store = ListenStore::open_in(d.clone());
        store.record(&song("a"), 40);
        assert_eq!(store.remove_where(|e| e.video_id == "a"), 1);
        assert_eq!(ListenStore::open_in(d.clone()).len(), 0);
        let _ = std::fs::remove_dir_all(d);
    }
}
