//! Spotify のデータのダウンロードの再生履歴を聴取ログへ取り込む（ADR-0018 の 5）。
//! 拡張版（Streaming_History_Audio_*.json。ts・ms_played・master_metadata_*・platform・incognito_mode）と、
//! 通常のアカウントデータ（StreamingHistory_music_*.json。endTime・artistName・trackName・msPlayed）の両方を読む。
//! 聴いたと数えるのは 30 秒以上。ポッドキャストのエピソードと、シークレットモードの行は取り込まない。
//! ip_addr・conn_country・offline_timestamp は読まず、保存もしない。

use std::collections::HashMap;

use serde_json::Value;

use super::date::parse_time;
use super::{ListenEntry, SOURCE_SPOTIFY_IMPORT};

pub const DEVICE_PREFIX: &str = "spotify:";
const MIN_MS: i64 = 30_000;

#[derive(Debug, Default)]
pub struct Parsed {
    pub entries: Vec<ListenEntry>,
    pub skipped: usize,
}

/// ファイル名が Spotify の再生履歴（音楽）か。
pub fn is_history_file(name: &str) -> bool {
    let n = name.rsplit(['/', '\\']).next().unwrap_or(name).to_ascii_lowercase();
    (n.starts_with("streaming_history_audio_") || n.starts_with("streaminghistory_music_")) && n.ends_with(".json")
}

fn text<'a>(row: &'a Value, name: &str) -> Option<&'a str> {
    row.get(name)?.as_str().filter(|s| !s.is_empty())
}

pub fn parse(json: &str) -> Result<Parsed, serde_json::Error> {
    let root: Value = serde_json::from_str(json)?;
    let Some(rows) = root.as_array() else { return Ok(Parsed::default()) };
    let mut out = Parsed::default();
    let mut seen: HashMap<String, u32> = HashMap::new();
    for row in rows {
        let extended = row.get("ts").is_some();
        let pick = |extended_name: &'static str, plain_name: &'static str| text(row, if extended { extended_name } else { plain_name });
        let title = pick("master_metadata_track_name", "trackName");
        let artist = pick("master_metadata_album_artist_name", "artistName");
        let ms = row.get(if extended { "ms_played" } else { "msPlayed" }).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).unwrap_or(0);
        let at = pick("ts", "endTime").and_then(parse_time);
        let incognito = extended && row.get("incognito_mode").and_then(Value::as_bool) == Some(true);
        let (Some(title), Some(artist), Some(at), false, true) = (title, artist, at, incognito, ms >= MIN_MS) else {
            out.skipped += 1;
            continue;
        };
        let key = text(row, "spotify_track_uri").map(String::from).unwrap_or_else(|| format!("{artist}|{title}"));
        // 通常版（分まで）と拡張版（秒まで）が重なる期間でも二重にならないよう、ID は曲の名前と「分」で作る
        let id_key = format!("{}:{artist}|{title}", at / 60_000);
        let n = seen.entry(id_key.clone()).and_modify(|n| *n += 1).or_insert(1);
        let platform = if extended { text(row, "platform") } else { None };
        out.entries.push(ListenEntry {
            id: format!("spotify:{id_key}:{n}"),
            device_id: format!("{DEVICE_PREFIX}{}", platform.map_or_else(|| "export".to_string(), short)),
            video_id: format!("spotify:{key}"),
            title: title.into(),
            artist: artist.into(),
            album: text(row, "master_metadata_album_album_name").map(String::from),
            duration_seconds: None,
            played_at_ms: at,
            listened_seconds: (ms / 1000) as u32,
            source: SOURCE_SPOTIFY_IMPORT.into(),
        });
    }
    Ok(out)
}

/// "iOS 17.0 (iPhone14,2)"・"OS X 10.15.7 [x86 8]"・"ios" のような名前を、OS の表示名にそろえる。
fn short(platform: &str) -> String {
    let p = platform.trim();
    let lower = p.to_lowercase();
    for (prefixes, name) in [
        (&["os x", "osx", "macos", "mac os"][..], "macOS"),
        (&["ios"][..], "iOS"),
        (&["windows"][..], "Windows"),
        (&["android"][..], "Android"),
        (&["linux"][..], "Linux"),
        (&["cast"][..], "Cast"),
    ] {
        if prefixes.iter().any(|x| lower.starts_with(x)) {
            return name.into();
        }
    }
    let name = p.split([' ', '(', '/']).next().unwrap_or(p);
    let mut chars = name.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => name.into(),
    }
}

/// 取り込み済みの端末名（"spotify:OS"・"spotify:ios" など）を今の呼び名にそろえる。そろえ直し不要なら同じ値を返す。
pub fn normalize_device(device_id: &str) -> String {
    let Some(rest) = device_id.strip_prefix(DEVICE_PREFIX) else { return device_id.into() };
    if rest == "export" {
        return device_id.into();
    }
    let name = if rest == "OS" { "macOS".to_string() } else { short(rest) };
    format!("{DEVICE_PREFIX}{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_history_keeps_long_enough_non_private_rows_and_no_ip() {
        let json = r#"[
          {"ts":"2024-05-01T10:00:00Z","platform":"iOS 17.0 (iPhone14,2)","ms_played":200000,"conn_country":"JP","ip_addr":"1.2.3.4","master_metadata_track_name":"曲A","master_metadata_album_artist_name":"X","master_metadata_album_album_name":"Al","spotify_track_uri":"spotify:track:1","incognito_mode":false},
          {"ts":"2024-05-01T11:00:00Z","platform":"iOS","ms_played":10000,"master_metadata_track_name":"短い","master_metadata_album_artist_name":"X","spotify_track_uri":"spotify:track:2","incognito_mode":false},
          {"ts":"2024-05-01T12:00:00Z","platform":"iOS","ms_played":200000,"master_metadata_track_name":"秘密","master_metadata_album_artist_name":"X","spotify_track_uri":"spotify:track:3","incognito_mode":true},
          {"ts":"2024-05-01T13:00:00Z","platform":"iOS","ms_played":200000,"master_metadata_track_name":null,"master_metadata_album_artist_name":null,"episode_name":"ep","spotify_track_uri":null,"incognito_mode":false}
        ]"#;
        let r = parse(json).unwrap();
        assert_eq!(r.entries.len(), 1);
        assert_eq!(r.skipped, 3);
        let e = &r.entries[0];
        assert_eq!((e.title.as_str(), e.artist.as_str(), e.album.as_deref(), e.device_id.as_str(), e.listened_seconds), ("曲A", "X", Some("Al"), "spotify:iOS", 200));
        assert!(!serde_json::to_string(&r.entries).unwrap().contains("1.2.3.4"));
    }

    #[test]
    fn account_data_history_is_read_too() {
        let json = r#"[{"endTime":"2025-11-23 08:12","artistName":"Y","trackName":"曲B","msPlayed":180000},{"endTime":"2025-11-23 08:20","artistName":"Y","trackName":"飛ばした","msPlayed":3000}]"#;
        let r = parse(json).unwrap();
        assert_eq!(r.entries.len(), 1);
        assert_eq!((r.entries[0].device_id.as_str(), r.entries[0].source.as_str()), ("spotify:export", SOURCE_SPOTIFY_IMPORT));
        assert!(is_history_file("Spotify Account Data/StreamingHistory_music_0.json"));
        assert!(!is_history_file("YourLibrary.json"));
    }

    #[test]
    fn device_names_are_normalized() {
        assert_eq!(normalize_device("spotify:OS"), "spotify:macOS");
        assert_eq!(normalize_device("spotify:ios"), "spotify:iOS");
        assert_eq!(normalize_device("spotify:export"), "spotify:export");
        assert_eq!(normalize_device("youtube-history"), "youtube-history");
    }
}
