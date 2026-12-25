//! 統計（ADR-0018）。聴取ログの集計と、外からの取り込み。画面に依らない。
//! Windows の `Wave.Core.Stats` と同じ規則（`ListenStatsTests` と同じ内容の試験を各ファイルに置く）。

pub mod date;
pub mod history_import;
pub mod log;
pub mod spotify_import;
pub mod storage;
pub mod summary;
pub mod takeout_import;

use serde::{Deserialize, Serialize};

pub use date::{Day, Fixed, Utc, Zone};
pub use storage::{MemoryStatsStorage, StatsStorage, SyncRow, month_of};
pub use summary::{Ranked, StatsPeriod, StatsSummary};

pub const SOURCE_YOUTUBE_MUSIC: &str = "ytm";
pub const SOURCE_RSS: &str = "rss";
pub const SOURCE_SPOTIFY_IMPORT: &str = "spotify-import";

/// 聴取ログの1件。聴いたと数える規則は 30 秒か曲長の半分（シークは除く）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenEntry {
    pub id: String,
    pub device_id: String,
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_seconds: Option<u32>,
    pub played_at_ms: i64,
    pub listened_seconds: u32,
    pub source: String,
}

pub fn source_of(video_id: &str) -> &'static str {
    if video_id.starts_with("ext:") { SOURCE_RSS } else { SOURCE_YOUTUBE_MUSIC }
}
