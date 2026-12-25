//! この端末の聴取ログ（ADR-0018。Windows の ListenDb と同じ考え）。端末の中に先に保存する。
//! 保存先は ~/.local/share/wave/listens.db（SQLite、WAL）。聴くたびの記録は 1 行の INSERT で、全体を書き直さない。
//! 自分が書いた記録（listens。Spotify・YouTube の取り込みも含む）と、ほかの端末の塊から来た記録（remote_listens。塊ごとに丸ごと置き換える）を分けて持ち、
//! 統計は両方を ID で重複を除いて使う。中継との同期の窓口（StatsStorage）も兼ねる（同期は wave-core の StatsSync）。
//! 前の保存（listens.jsonl・listens-device.txt）は、初めて開くとき 1 つのトランザクションで移し、listens.jsonl を .migrated に改名する
//! （移行済みの印 meta.ready は最後に入れる。途中で落ちたら印が無いので、次の起動でやり直す）。
//! 記録の入切は設定の `record_listens`、同期の入切は `sync_listens`（既定はどちらも入）。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension, params};
use wave_core::music::models::Song;
use wave_core::stats::log;
use wave_core::stats::summary::{self, StatsPeriod, StatsSummary};
use wave_core::stats::{Day, ListenEntry, StatsStorage, SyncRow, Zone, month_of, source_of, spotify_import};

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

const COLUMNS: &str = "id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source";

struct Inner {
    device_id: String,
    conn: Connection,
    /// 前に同期へ渡してから手元で変わった月。
    changed_months: HashSet<String>,
    /// 統計の読み出しの写し（自分の記録 ∪ ほかの端末の記録）。変わったら捨てる。
    cache: Option<Arc<Vec<ListenEntry>>>,
}

/// 聴取ログ。どのスレッドからも使える。
#[derive(Clone)]
pub struct ListenStore {
    inner: Arc<Mutex<Inner>>,
    /// 手元の記録が変わった（同期の「まとめ書き」を始める合図。take_dirty で取り出す）。
    dirty: Arc<AtomicBool>,
}

fn parse_lines(text: &str) -> Vec<ListenEntry> {
    text.lines().filter_map(|l| serde_json::from_str::<ListenEntry>(l).ok()).collect()
}

fn read_entry(r: &rusqlite::Row<'_>) -> rusqlite::Result<ListenEntry> {
    Ok(ListenEntry {
        id: r.get(0)?,
        device_id: r.get(1)?,
        video_id: r.get(2)?,
        title: r.get(3)?,
        artist: r.get(4)?,
        album: r.get(5)?,
        duration_seconds: r.get::<_, Option<i64>>(6)?.map(|d| d.max(0) as u32),
        played_at_ms: r.get(7)?,
        listened_seconds: r.get::<_, i64>(8)?.max(0) as u32,
        source: r.get(9)?,
    })
}

fn insert_own(conn: &Connection, e: &ListenEntry) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "INSERT OR IGNORE INTO listens(id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source, month) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![e.id, e.device_id, e.video_id, e.title, e.artist, e.album, e.duration_seconds, e.played_at_ms, e.listened_seconds, e.source, month_of(e.played_at_ms)],
    )?;
    Ok(n > 0)
}

fn new_device_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("os random");
    hex::encode(bytes)
}

fn create_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS listens(
            id TEXT PRIMARY KEY, device_id TEXT NOT NULL, video_id TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT,
            duration INTEGER, played_at_ms INTEGER NOT NULL, listened_s INTEGER NOT NULL, source TEXT NOT NULL, month TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS listens_month ON listens(month);
         CREATE TABLE IF NOT EXISTS remote_listens(
            block_device TEXT NOT NULL, block_key TEXT NOT NULL,
            id TEXT NOT NULL, device_id TEXT NOT NULL, video_id TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT,
            duration INTEGER, played_at_ms INTEGER NOT NULL, listened_s INTEGER NOT NULL, source TEXT NOT NULL,
            PRIMARY KEY(block_device, block_key, id));
         CREATE INDEX IF NOT EXISTS remote_listens_id ON remote_listens(id);
         CREATE TABLE IF NOT EXISTS sync_state(
            block_device TEXT NOT NULL, month TEXT NOT NULL, version INTEGER NOT NULL, content_hash TEXT, store_id TEXT, members_hash TEXT,
            PRIMARY KEY(block_device, month));",
    )
}

/// 開く（無ければ作る）。前の保存が残っていて移行済みでなければ、ここで移す。
fn open_db(dir: &Path) -> rusqlite::Result<(Connection, String)> {
    let _ = std::fs::create_dir_all(dir);
    let conn = Connection::open(dir.join("listens.db"))?;
    // WAL を返す PRAGMA は結果の行を返すので query で読み捨てる
    conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
    conn.execute_batch("PRAGMA synchronous=FULL")?;
    prepare(conn, dir)
}

fn prepare(mut conn: Connection, dir: &Path) -> rusqlite::Result<(Connection, String)> {
    create_tables(&conn)?;
    let ready = conn.query_row("SELECT value FROM meta WHERE key='ready'", [], |r| r.get::<_, String>(0)).optional()?;
    if ready.is_none() {
        let jsonl = dir.join("listens.jsonl");
        let legacy = match std::fs::read_to_string(&jsonl) {
            Ok(text) => Some(parse_lines(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            // 読めないのに「移行済み」にしない
            Err(e) => return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(e))),
        };
        let device_id = std::fs::read_to_string(dir.join("listens-device.txt")).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).unwrap_or_else(new_device_id);
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM listens", [])?;
        for e in legacy.iter().flatten() {
            insert_own(&tx, e)?;
        }
        tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('device_id', ?1)", [&device_id])?;
        tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('ready', '1')", [])?;
        tx.commit()?;
        if legacy.is_some() {
            let _ = std::fs::rename(&jsonl, dir.join("listens.jsonl.migrated"));
        }
    }
    let device_id: String = conn.query_row("SELECT value FROM meta WHERE key='device_id'", [], |r| r.get(0))?;
    // 取り込み済みの Spotify の端末名のゆれ（OS / osx / ios など）をそろえる（記録の ID は変えない）
    let rows: Vec<(String, String)> = {
        let mut stmt = conn.prepare("SELECT id, device_id FROM listens WHERE source=?1")?;
        stmt.query_map([wave_core::stats::SOURCE_SPOTIFY_IMPORT], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (id, device) in rows {
        let fixed = spotify_import::normalize_device(&device);
        if fixed != device {
            conn.execute("UPDATE listens SET device_id=?1 WHERE id=?2", params![fixed, id])?;
        }
    }
    Ok((conn, device_id))
}

/// DB の失敗は記録に残して先へ進む（聴取ログの失敗で再生などを止めない）。
fn note<T>(what: &str, result: rusqlite::Result<T>) -> Option<T> {
    match result {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("listen log {what} failed: {e}");
            None
        }
    }
}

impl ListenStore {
    pub fn open() -> Self {
        Self::open_in(data_dir())
    }

    pub fn open_in(dir: PathBuf) -> Self {
        let (conn, device_id) = match open_db(&dir) {
            Ok(opened) => opened,
            Err(e) => {
                // 開けないときは、この起動の間だけ使えるメモリの DB で続ける（保存はされない）
                eprintln!("listen db open failed: {e}");
                let conn = Connection::open_in_memory().expect("in-memory db");
                create_tables(&conn).expect("create tables");
                (conn, new_device_id())
            }
        };
        let inner = Inner { device_id, conn, changed_months: HashSet::new(), cache: None };
        Self { inner: Arc::new(Mutex::new(inner)), dirty: Arc::default() }
    }

    pub fn device_id(&self) -> String {
        self.inner.lock().unwrap().device_id.clone()
    }

    /// 手元の記録が変わったか（取り出すと戻る）。同期の「まとめ書き」を始めるのに使う。
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    /// 統計に使う全件（自分の記録 ∪ ほかの端末の塊の記録。同じ ID は 1 件。古い順）。
    fn all(&self) -> Arc<Vec<ListenEntry>> {
        let mut inner = self.inner.lock().unwrap();
        if let Some(cache) = &inner.cache {
            return cache.clone();
        }
        let sql = format!(
            "SELECT {COLUMNS} FROM (SELECT {COLUMNS} FROM listens UNION ALL SELECT {COLUMNS} FROM remote_listens WHERE id NOT IN (SELECT id FROM listens)) ORDER BY played_at_ms, id"
        );
        let rows = note("read", (|| {
            let mut stmt = inner.conn.prepare(&sql)?;
            stmt.query_map([], read_entry)?.collect::<Result<Vec<_>, _>>()
        })())
        .unwrap_or_default();
        let mut seen = HashSet::new();
        let all = Arc::new(rows.into_iter().filter(|e| seen.insert(e.id.clone())).collect::<Vec<_>>());
        inner.cache = Some(all.clone());
        all
    }

    pub fn len(&self) -> usize {
        self.all().len()
    }

    /// 全件を読むだけの使い方（集計・一覧）。
    pub fn with_entries<R>(&self, f: impl FnOnce(&[ListenEntry]) -> R) -> R {
        f(&self.all())
    }

    pub fn summarize(&self, period: StatsPeriod, top: usize) -> StatsSummary {
        self.with_entries(|e| summary::summarize(e, period, now_ms(), &LocalZone, top))
    }

    pub fn summarize_range(&self, from: Day, to: Day, top: usize) -> StatsSummary {
        self.with_entries(|e| summary::summarize_range(e, from, to, now_ms(), &LocalZone, top))
    }

    /// 自分の記録が変わった（写しを捨て、同期の合図を立てる）。
    fn changed(&self, inner: &mut Inner, months: impl IntoIterator<Item = String>) {
        inner.cache = None;
        inner.changed_months.extend(months);
        self.dirty.store(true, Ordering::Release);
    }

    /// 1回聴いた（30秒か曲長の半分に達した）。1 行を足す。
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
        if note("insert", insert_own(&inner.conn, &entry)) == Some(true) {
            self.changed(&mut inner, [month_of(now)]);
        }
    }

    /// 自分の記録として足す（同じ ID は足さない）。足した記録の月を返す。
    fn insert_many(conn: &mut Connection, entries: &[ListenEntry]) -> (usize, HashSet<String>) {
        let mut months = HashSet::new();
        let mut added = 0;
        let done = (|| {
            let tx = conn.transaction()?;
            for e in entries {
                if insert_own(&tx, e)? {
                    added += 1;
                    months.insert(month_of(e.played_at_ms));
                }
            }
            tx.commit()
        })();
        if note("import", done).is_none() {
            return (0, HashSet::new());
        }
        (added, months)
    }

    /// 外から来た記録（YouTube の履歴・Google）を足す。足した件数を返す。
    pub fn import(&self, incoming: Vec<ListenEntry>) -> usize {
        let mut inner = self.inner.lock().unwrap();
        let (added, months) = Self::insert_many(&mut inner.conn, &incoming);
        if added > 0 {
            self.changed(&mut inner, months);
        }
        added
    }

    /// 自分の記録のうち、条件に合うものを消す。消した記録の月を返す。
    fn delete_ids(conn: &mut Connection, entries: &[ListenEntry]) -> HashSet<String> {
        let months: HashSet<String> = entries.iter().map(|e| month_of(e.played_at_ms)).collect();
        let done = (|| {
            let tx = conn.transaction()?;
            for e in entries {
                tx.execute("DELETE FROM listens WHERE id=?1", [&e.id])?;
            }
            tx.commit()
        })();
        if note("delete", done).is_none() { HashSet::new() } else { months }
    }

    /// Spotify の履歴を足す（同じ曲が 2 分以内なら同じ再生。拡張版を残す）。
    pub fn import_spotify(&self, incoming: Vec<ListenEntry>) -> usize {
        let mut inner = self.inner.lock().unwrap();
        let existing = note("read", (|| {
            let mut stmt = inner.conn.prepare(&format!("SELECT {COLUMNS} FROM listens WHERE source=?1 ORDER BY played_at_ms, id"))?;
            stmt.query_map([wave_core::stats::SOURCE_SPOTIFY_IMPORT], read_entry)?.collect::<Result<Vec<_>, _>>()
        })())
        .unwrap_or_default();
        let before: HashSet<String> = existing.iter().map(|e| e.id.clone()).collect();
        let mut merged = existing.clone();
        let added = log::import_spotify(&mut merged, incoming);
        let after: HashSet<&str> = merged.iter().map(|e| e.id.as_str()).collect();
        // 通常版を拡張版へ入れ替えた分は消す
        let dropped: Vec<ListenEntry> = existing.into_iter().filter(|e| !after.contains(e.id.as_str())).collect();
        let fresh: Vec<ListenEntry> = merged.into_iter().filter(|e| !before.contains(&e.id)).collect();
        let mut months = Self::delete_ids(&mut inner.conn, &dropped);
        let (_, added_months) = Self::insert_many(&mut inner.conn, &fresh);
        months.extend(added_months);
        if !months.is_empty() {
            self.changed(&mut inner, months);
        }
        added
    }

    /// 条件に合う記録（自分の記録）を消す（取り込みの作り直し用）。
    pub fn remove_where(&self, matches: impl Fn(&ListenEntry) -> bool) -> usize {
        let mut inner = self.inner.lock().unwrap();
        let own = note("read", (|| {
            let mut stmt = inner.conn.prepare(&format!("SELECT {COLUMNS} FROM listens"))?;
            stmt.query_map([], read_entry)?.collect::<Result<Vec<_>, _>>()
        })())
        .unwrap_or_default();
        let doomed: Vec<ListenEntry> = own.into_iter().filter(|e| matches(e)).collect();
        if doomed.is_empty() {
            return 0;
        }
        let months = Self::delete_ids(&mut inner.conn, &doomed);
        self.changed(&mut inner, months);
        doomed.len()
    }

    /// 自分の記録を全部消す（設定の「統計を全消去」）。同期は、書いてあった塊を空の塊で書く（版を進める）。
    /// ほかの端末の塊から来た記録は、その端末が消すまで残る。
    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap();
        let months = note("read", (|| {
            let mut stmt = inner.conn.prepare("SELECT DISTINCT month FROM listens")?;
            stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()
        })())
        .unwrap_or_default();
        note("clear", inner.conn.execute("DELETE FROM listens", []));
        // 書いてある塊（同期の記録）の月も、空にして書き直す対象にする
        self.changed(&mut inner, months);
    }
}

impl StatsStorage for ListenStore {
    fn take_changed_months(&self) -> Vec<String> {
        std::mem::take(&mut self.inner.lock().unwrap().changed_months).into_iter().collect()
    }

    fn own_months(&self) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        note("read", (|| {
            let mut stmt = inner.conn.prepare("SELECT DISTINCT month FROM listens ORDER BY month")?;
            stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()
        })())
        .unwrap_or_default()
    }

    fn own_entries(&self, month: &str) -> Vec<ListenEntry> {
        let inner = self.inner.lock().unwrap();
        note("read", (|| {
            let mut stmt = inner.conn.prepare(&format!("SELECT {COLUMNS} FROM listens WHERE month=?1 ORDER BY played_at_ms, id"))?;
            stmt.query_map([month], read_entry)?.collect::<Result<Vec<_>, _>>()
        })())
        .unwrap_or_default()
    }

    fn sync_rows(&self) -> Vec<SyncRow> {
        let inner = self.inner.lock().unwrap();
        note("read", (|| {
            let mut stmt = inner.conn.prepare("SELECT block_device, month, version, content_hash, store_id, members_hash FROM sync_state")?;
            stmt.query_map([], |r| {
                Ok(SyncRow { block_device: r.get(0)?, block_key: r.get(1)?, version: r.get(2)?, content_hash: r.get(3)?, store_id: r.get(4)?, members_hash: r.get(5)? })
            })?
            .collect::<Result<Vec<_>, _>>()
        })())
        .unwrap_or_default()
    }

    fn set_sync(&self, row: SyncRow) {
        let inner = self.inner.lock().unwrap();
        note(
            "sync_state",
            inner.conn.execute(
                "INSERT OR REPLACE INTO sync_state(block_device, month, version, content_hash, store_id, members_hash) VALUES (?1,?2,?3,?4,?5,?6)",
                params![row.block_device, row.block_key, row.version, row.content_hash, row.store_id, row.members_hash],
            ),
        );
    }

    fn forget_sync(&self) {
        note("sync_state", self.inner.lock().unwrap().conn.execute("DELETE FROM sync_state", []));
    }

    fn replace_remote(&self, block_device: &str, block_key: &str, entries: &[ListenEntry]) {
        let mut inner = self.inner.lock().unwrap();
        let done = (|| {
            let tx = inner.conn.transaction()?;
            tx.execute("DELETE FROM remote_listens WHERE block_device=?1 AND block_key=?2", params![block_device, block_key])?;
            for e in entries {
                tx.execute(
                    "INSERT OR IGNORE INTO remote_listens(block_device, block_key, id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                    params![block_device, block_key, e.id, e.device_id, e.video_id, e.title, e.artist, e.album, e.duration_seconds, e.played_at_ms, e.listened_seconds, e.source],
                )?;
            }
            tx.commit()
        })();
        note("remote", done);
        inner.cache = None;
    }

    fn merge_own(&self, entries: &[ListenEntry]) -> usize {
        let mut inner = self.inner.lock().unwrap();
        let (added, _) = Self::insert_many(&mut inner.conn, entries);
        if added > 0 {
            inner.cache = None;
        }
        // 中継から来たものなので、変更の印は付けない（内容が変わらなければ書き直さない）
        added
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

    fn entry(id: &str, at: i64) -> ListenEntry {
        ListenEntry {
            id: id.into(),
            device_id: "dev".into(),
            video_id: format!("v{id}"),
            title: "曲".into(),
            artist: "X".into(),
            album: None,
            duration_seconds: None,
            played_at_ms: at,
            listened_seconds: 100,
            source: "ytm".into(),
        }
    }

    fn ids(store: &ListenStore) -> Vec<String> {
        store.with_entries(|e| e.iter().map(|e| e.id.clone()).collect())
    }

    const OCT: i64 = 1_760_000_000_000;

    #[test]
    fn records_are_added_and_survive_a_reopen() {
        let d = dir();
        let store = ListenStore::open_in(d.clone());
        store.record(&song("a"), 40);
        store.record(&song("b"), 50);
        assert!(store.take_dirty());
        assert!(!store.take_dirty());
        let id = store.device_id();
        drop(store);
        let again = ListenStore::open_in(d.clone());
        assert_eq!(again.len(), 2);
        assert_eq!(again.device_id(), id);
        assert_eq!(again.with_entries(|e| e.iter().map(|e| e.listened_seconds).sum::<u32>()), 90);
        assert!(d.join("listens.db").exists());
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
    fn the_old_jsonl_is_moved_once_and_renamed() {
        let d = dir();
        std::fs::create_dir_all(&d).unwrap();
        let lines: Vec<String> = [entry("a", OCT), entry("b", OCT + 1)].iter().map(|e| serde_json::to_string(e).unwrap()).collect();
        std::fs::write(d.join("listens.jsonl"), format!("{}\nnot json\n{}\n", lines[0], lines[1])).unwrap();
        std::fs::write(d.join("listens-device.txt"), "olddevice\n").unwrap();
        let store = ListenStore::open_in(d.clone());
        assert_eq!(ids(&store), ["a", "b"]);
        assert_eq!(store.device_id(), "olddevice");
        assert!(!d.join("listens.jsonl").exists());
        assert!(d.join("listens.jsonl.migrated").exists());
        // 新しい記録は DB だけに入り、開き直しても移行をやり直さない
        store.record(&song("c"), 40);
        drop(store);
        let again = ListenStore::open_in(d.clone());
        assert_eq!(again.len(), 3);
        assert_eq!(again.device_id(), "olddevice");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_interrupted_migration_is_redone_from_scratch() {
        let d = dir();
        std::fs::create_dir_all(&d).unwrap();
        // 前の移行が途中で落ちた: 表と一部の行はあるが、完了印（meta.ready）が無い
        {
            let conn = Connection::open(d.join("listens.db")).unwrap();
            create_tables(&conn).unwrap();
            insert_own(&conn, &entry("half", OCT)).unwrap();
        }
        std::fs::write(d.join("listens.jsonl"), format!("{}\n", serde_json::to_string(&entry("a", OCT)).unwrap())).unwrap();
        let store = ListenStore::open_in(d.clone());
        assert_eq!(ids(&store), ["a"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn import_skips_known_ids_and_clear_marks_the_written_months() {
        let d = dir();
        let store = ListenStore::open_in(d.clone());
        assert_eq!(store.import(vec![entry("a", OCT), entry("b", OCT + 1), entry("a", OCT)]), 2);
        assert_eq!(store.import(vec![entry("a", OCT)]), 0);
        assert_eq!(store.take_changed_months(), ["2025-10"]);
        assert!(store.take_changed_months().is_empty());
        assert_eq!(store.own_months(), ["2025-10"]);
        store.clear();
        assert_eq!(store.len(), 0);
        assert_eq!(store.take_changed_months(), ["2025-10"]);
        assert!(store.take_dirty());
        // 全消去の後も、開き直すと空
        drop(store);
        assert_eq!(ListenStore::open_in(d.clone()).len(), 0);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn remove_where_deletes_matching_own_records() {
        let d = dir();
        let store = ListenStore::open_in(d.clone());
        store.record(&song("a"), 40);
        assert_eq!(store.remove_where(|e| e.video_id == "a"), 1);
        assert_eq!(ListenStore::open_in(d.clone()).len(), 0);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn stats_use_own_and_remote_records_without_duplicates() {
        let d = dir();
        let store = ListenStore::open_in(d.clone());
        store.import(vec![entry("a", OCT)]);
        // ほかの端末の塊: a は自分の記録と同じ ID、b は同じ ID が 2 つの塊にある
        store.replace_remote("dev2", "2025-10", &[entry("a", OCT), entry("b", OCT + 5)]);
        store.replace_remote("dev3", "2025-10", &[entry("b", OCT + 5), entry("c", OCT + 9)]);
        assert_eq!(ids(&store), ["a", "b", "c"]);
        // 塊は丸ごと置き換える（消した行は消える）。自分の記録は触れない
        store.replace_remote("dev2", "2025-10", &[]);
        store.replace_remote("dev3", "2025-10", &[entry("c", OCT + 9)]);
        assert_eq!(ids(&store), ["a", "c"]);
        // 同期の窓口: 自分の記録だけが月の塊になる
        assert_eq!(store.own_entries("2025-10").len(), 1);
        // 失った端末の復元: 中継の自分の塊から、手元に無い記録だけ足す。変更の印は付けない
        store.take_changed_months();
        assert_eq!(store.merge_own(&[entry("a", OCT), entry("z", OCT + 20)]), 1);
        assert!(store.take_changed_months().is_empty());
        assert_eq!(ids(&store), ["a", "c", "z"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn sync_state_is_kept_and_forgotten() {
        let d = dir();
        let store = ListenStore::open_in(d.clone());
        let row = SyncRow { block_device: "dev".into(), block_key: "2025-10".into(), version: 3, content_hash: Some("h".into()), store_id: Some("s".into()), members_hash: None };
        store.set_sync(row.clone());
        drop(store);
        let again = ListenStore::open_in(d.clone());
        assert_eq!(again.sync_rows(), [row]);
        again.forget_sync();
        assert!(again.sync_rows().is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn spotify_import_keeps_the_extended_version() {
        let d = dir();
        let store = ListenStore::open_in(d.clone());
        let sp = |id: &str, device: &str, at: i64| ListenEntry {
            id: id.into(),
            device_id: device.into(),
            video_id: "spotify:k".into(),
            title: "曲".into(),
            artist: "X".into(),
            album: None,
            duration_seconds: None,
            played_at_ms: at,
            listened_seconds: 200,
            source: "spotify-import".into(),
        };
        assert_eq!(store.import_spotify(vec![sp("plain", "spotify:export", OCT)]), 1);
        assert_eq!(store.import_spotify(vec![sp("ext", "spotify:iOS", OCT + 30_000)]), 1);
        assert_eq!(ids(&store), ["ext"]);
        assert_eq!(store.import_spotify(vec![sp("plain", "spotify:export", OCT)]), 0);
        let _ = std::fs::remove_dir_all(d);
    }
}
