//! 聴取ログの保存の窓口（中継との同期 StatsSync が使う）。端末ごとの保存（Linux は SQLite）が実装し、試験ではメモリの実装を使う。
//! 自分が書いた記録（own）と、ほかの端末の塊から来た記録（remote。塊ごとに丸ごと置き換える）を分けて持つ。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

use super::{Day, ListenEntry};

/// UTC の月（`YYYY-MM`）。塊のキーになる。
pub fn month_of(played_at_ms: i64) -> String {
    let (y, m, _) = Day(played_at_ms.div_euclid(86_400_000)).ymd();
    format!("{y:04}-{m:02}")
}

/// 同期の記録 1 行。`block_device` は塊を書いた端末（Connect の端末 ID）、`block_key` は `YYYY-MM[.N]`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRow {
    pub block_device: String,
    pub block_key: String,
    pub version: i64,
    pub content_hash: Option<String>,
    pub store_id: Option<String>,
    pub members_hash: Option<String>,
}

pub trait StatsStorage: Send + Sync {
    /// 前に呼んでから手元で変わった月（取り出すと空になる）。
    fn take_changed_months(&self) -> Vec<String>;
    fn own_months(&self) -> Vec<String>;
    /// その月の自分の記録（古い順）。
    fn own_entries(&self, month: &str) -> Vec<ListenEntry>;
    fn sync_rows(&self) -> Vec<SyncRow>;
    fn set_sync(&self, row: SyncRow);
    fn forget_sync(&self);
    /// ほかの端末の塊を丸ごと置き換える（消した・入れ替えた行も伝わる）。
    fn replace_remote(&self, block_device: &str, block_key: &str, entries: &[ListenEntry]);
    /// 中継にあった自分の塊の記録を、まだ手元に無いものだけ足す（端末のデータを失った後の復元）。足した件数。
    /// 中継から来たものなので、変更の印は付けない。
    fn merge_own(&self, entries: &[ListenEntry]) -> usize;
}

#[derive(Default)]
struct MemoryInner {
    own: Vec<ListenEntry>,
    remote: HashMap<(String, String), Vec<ListenEntry>>,
    sync: BTreeMap<(String, String), SyncRow>,
    changed: HashSet<String>,
}

/// 試験用のメモリの保存。
#[derive(Default)]
pub struct MemoryStatsStorage {
    inner: Mutex<MemoryInner>,
}

impl MemoryStatsStorage {
    pub fn new() -> Self {
        Self::default()
    }

    /// 自分の記録を足す（同じ ID は足さない）。
    pub fn add(&self, entries: &[ListenEntry]) {
        let mut inner = self.inner.lock().unwrap();
        for e in entries {
            if inner.own.iter().all(|o| o.id != e.id) {
                inner.own.push(e.clone());
                inner.changed.insert(month_of(e.played_at_ms));
            }
        }
    }

    pub fn remove(&self, ids: &[&str]) {
        let mut inner = self.inner.lock().unwrap();
        let months: Vec<String> = inner.own.iter().filter(|e| ids.contains(&e.id.as_str())).map(|e| month_of(e.played_at_ms)).collect();
        inner.own.retain(|e| !ids.contains(&e.id.as_str()));
        inner.changed.extend(months);
    }

    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap();
        let months: Vec<String> = inner.own.iter().map(|e| month_of(e.played_at_ms)).collect();
        inner.changed.extend(months);
        inner.own.clear();
    }

    /// 自分の記録とほかの端末の記録（同じ ID は 1 件。自分のものを残す）。古い順。
    pub fn entries(&self) -> Vec<ListenEntry> {
        let inner = self.inner.lock().unwrap();
        let mut seen = HashSet::new();
        let mut all: Vec<ListenEntry> = inner.own.iter().chain(inner.remote.values().flatten()).filter(|e| seen.insert(e.id.clone())).cloned().collect();
        all.sort_by(|a, b| (a.played_at_ms, &a.id).cmp(&(b.played_at_ms, &b.id)));
        all
    }

    pub fn own_all(&self) -> Vec<ListenEntry> {
        self.inner.lock().unwrap().own.clone()
    }
}

impl StatsStorage for MemoryStatsStorage {
    fn take_changed_months(&self) -> Vec<String> {
        std::mem::take(&mut self.inner.lock().unwrap().changed).into_iter().collect()
    }

    fn own_months(&self) -> Vec<String> {
        let mut months: Vec<String> = self.inner.lock().unwrap().own.iter().map(|e| month_of(e.played_at_ms)).collect::<HashSet<_>>().into_iter().collect();
        months.sort();
        months
    }

    fn own_entries(&self, month: &str) -> Vec<ListenEntry> {
        let mut entries: Vec<ListenEntry> = self.inner.lock().unwrap().own.iter().filter(|e| month_of(e.played_at_ms) == month).cloned().collect();
        entries.sort_by(|a, b| (a.played_at_ms, &a.id).cmp(&(b.played_at_ms, &b.id)));
        entries
    }

    fn sync_rows(&self) -> Vec<SyncRow> {
        self.inner.lock().unwrap().sync.values().cloned().collect()
    }

    fn set_sync(&self, row: SyncRow) {
        self.inner.lock().unwrap().sync.insert((row.block_device.clone(), row.block_key.clone()), row);
    }

    fn forget_sync(&self) {
        self.inner.lock().unwrap().sync.clear();
    }

    fn replace_remote(&self, block_device: &str, block_key: &str, entries: &[ListenEntry]) {
        let mut seen = HashSet::new();
        let unique = entries.iter().filter(|e| seen.insert(e.id.clone())).cloned().collect();
        self.inner.lock().unwrap().remote.insert((block_device.into(), block_key.into()), unique);
    }

    fn merge_own(&self, entries: &[ListenEntry]) -> usize {
        let mut inner = self.inner.lock().unwrap();
        let mut added = 0;
        for e in entries {
            if inner.own.iter().all(|o| o.id != e.id) {
                inner.own.push(e.clone());
                added += 1;
            }
        }
        added
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_is_utc() {
        assert_eq!(month_of(0), "1970-01");
        assert_eq!(month_of(1_760_000_000_000), "2025-10");
        // 月末の 23:59:59.999 UTC は同じ月、1 ミリ秒後は次の月
        assert_eq!(month_of(1_759_276_799_999), "2025-09");
        assert_eq!(month_of(1_759_276_800_000), "2025-10");
    }
}
