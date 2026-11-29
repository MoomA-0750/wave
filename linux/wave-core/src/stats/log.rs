//! 聴取ログの足し方（保存の形に依らない。上限・重複・Spotify の近傍重複）。

use std::collections::HashSet;

use super::{ListenEntry, SOURCE_SPOTIFY_IMPORT};

/// 聴取ログの上限（古いものから捨てる）。
pub const LIMIT: usize = 300_000;
const NEAR_WINDOW_MS: i64 = 120_000;

/// 外から来た記録を足す（同じ ID は足さない）。時刻順に並べ、上限を超えた古い分を捨てる。足した件数を返す。
pub fn import(entries: &mut Vec<ListenEntry>, incoming: Vec<ListenEntry>) -> usize {
    let mut known: HashSet<String> = entries.iter().map(|e| e.id.clone()).collect();
    let fresh: Vec<ListenEntry> = incoming.into_iter().filter(|e| known.insert(e.id.clone())).collect();
    if fresh.is_empty() {
        return 0;
    }
    let added = fresh.len();
    entries.extend(fresh);
    entries.sort_by_key(|e| e.played_at_ms);
    trim(entries);
    added
}

pub fn trim(entries: &mut Vec<ListenEntry>) {
    if entries.len() > LIMIT {
        entries.drain(..entries.len() - LIMIT);
    }
}

/// Spotify の履歴を足す。通常版（endTime が分まで）と拡張版（秒まで）は同じ再生を別の時刻の形で持つので、
/// 同じ曲が 2 分以内にあれば同じ再生とみなす。重なったときは、platform の付いた拡張版を残す。
pub fn import_spotify(entries: &mut Vec<ListenEntry>, incoming: Vec<ListenEntry>) -> usize {
    use std::collections::HashMap;
    let key = |e: &ListenEntry| format!("{}\u{1}{}", e.title, e.artist);
    let mut by_key: HashMap<String, Vec<(String, i64, bool)>> = HashMap::new();
    for e in entries.iter().filter(|e| e.source == SOURCE_SPOTIFY_IMPORT) {
        by_key.entry(key(e)).or_default().push((e.id.clone(), e.played_at_ms, e.device_id == "spotify:export"));
    }
    let known: HashSet<String> = entries.iter().map(|e| e.id.clone()).collect();
    let mut drop: HashSet<String> = HashSet::new();
    let mut fresh = Vec::new();
    for e in incoming {
        if known.contains(&e.id) {
            continue;
        }
        let near = by_key.get(&key(&e)).and_then(|l| l.iter().find(|(id, at, _)| (at - e.played_at_ms).abs() <= NEAR_WINDOW_MS && !drop.contains(id)));
        if let Some((id, _, plain)) = near {
            // 既にある方が通常版で、これが拡張版なら入れ替える。それ以外は同じ再生なので足さない
            if *plain && e.device_id != "spotify:export" {
                drop.insert(id.clone());
            } else {
                continue;
            }
        }
        fresh.push(e);
    }
    if !drop.is_empty() {
        entries.retain(|e| !drop.contains(&e.id));
    }
    import(entries, fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp(id: &str, device: &str, at: i64) -> ListenEntry {
        ListenEntry {
            id: id.into(),
            device_id: device.into(),
            video_id: "spotify:k".into(),
            title: "曲".into(),
            artist: "X".into(),
            album: None,
            duration_seconds: None,
            played_at_ms: at,
            listened_seconds: 200,
            source: SOURCE_SPOTIFY_IMPORT.into(),
        }
    }

    #[test]
    fn import_skips_known_ids_and_sorts_by_time() {
        let mut log = vec![sp("a", "spotify:iOS", 2000)];
        assert_eq!(import(&mut log, vec![sp("a", "spotify:iOS", 2000), sp("b", "spotify:iOS", 1000)]), 1);
        assert_eq!(log.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
    }

    #[test]
    fn spotify_import_counts_a_play_seen_in_both_exports_once_and_keeps_the_extended_one() {
        let mut log = vec![sp("plain", "spotify:export", 1_000_000)];
        assert_eq!(import_spotify(&mut log, vec![sp("ext", "spotify:iOS", 1_030_000)]), 1);
        assert_eq!(log.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["ext"]);
        // 通常版を後から足しても、拡張版があれば足さない
        assert_eq!(import_spotify(&mut log, vec![sp("plain", "spotify:export", 1_000_000)]), 0);
        // 2 分より離れていれば別の再生
        assert_eq!(import_spotify(&mut log, vec![sp("later", "spotify:iOS", 1_300_000)]), 1);
        assert_eq!(log.len(), 2);
    }
}
