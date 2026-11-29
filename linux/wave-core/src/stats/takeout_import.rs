//! Google の「データのダウンロード」（Takeout）の YouTube の視聴履歴（watch-history.json）を聴取ログへ取り込む。
//! 時刻は正確（ISO 8601）。YouTube Music の再生（header が YouTube Music、または music.youtube.com の URL）だけを取り、
//! 聴いた秒数は分からないので 180 秒とみなす。広告・コミュニティ投稿など動画でない項目は飛ばす。

use std::collections::HashMap;

use regex::Regex;
use serde_json::Value;

use super::date::parse_time;
use super::{ListenEntry, SOURCE_YOUTUBE_MUSIC};

pub const DEVICE_ID: &str = "google-takeout";
const UNKNOWN_SECONDS: u32 = 180;

#[derive(Debug, Default)]
pub struct Parsed {
    pub entries: Vec<ListenEntry>,
    pub skipped: usize,
}

fn str_of<'a>(v: &'a Value, name: &str) -> Option<&'a str> {
    v.get(name)?.as_str()
}

pub fn parse(json: &str) -> Result<Parsed, serde_json::Error> {
    let root: Value = serde_json::from_str(json)?;
    let Some(items) = root.as_array() else { return Ok(Parsed::default()) };
    let video_re = Regex::new(r"[?&]v=([A-Za-z0-9_-]{11})").expect("valid regex");
    // 「〜 を視聴しました」「Watched 〜」
    let suffix_re = Regex::new(r"(\s*を視聴しました$|^Watched\s+)").expect("valid regex");
    let mut out = Parsed::default();
    let mut seen: HashMap<String, u32> = HashMap::new();
    for item in items {
        let url = str_of(item, "titleUrl");
        let video = url.and_then(|u| video_re.captures(u)).map(|m| m[1].to_string());
        let music = str_of(item, "header") == Some("YouTube Music") || url.is_some_and(|u| u.contains("music.youtube.com"));
        let at = str_of(item, "time").and_then(parse_time);
        let (true, Some(video), Some(title), Some(at)) = (music, video, str_of(item, "title"), at) else {
            out.skipped += 1;
            continue;
        };
        let title = suffix_re.replace_all(title, "").trim().to_string();
        let artist = item.get("subtitles").and_then(Value::as_array).and_then(|s| s.first()).and_then(|s| str_of(s, "name")).unwrap_or("");
        let artist = artist.strip_suffix(" - Topic").unwrap_or(artist).to_string();
        let n = seen.entry(format!("{video}:{at}")).and_modify(|n| *n += 1).or_insert(1);
        out.entries.push(ListenEntry {
            id: format!("tko:{video}:{at}:{n}"),
            device_id: DEVICE_ID.into(),
            video_id: video,
            title,
            artist,
            album: None,
            duration_seconds: None,
            played_at_ms: at,
            listened_seconds: UNKNOWN_SECONDS,
            source: SOURCE_YOUTUBE_MUSIC.into(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takeout_keeps_only_youtube_music_watches_with_their_exact_times() {
        let json = r#"[
          {"header":"YouTube Music","title":"Watched 曲A","titleUrl":"https://music.youtube.com/watch?v=abcdefghijk","subtitles":[{"name":"X - Topic"}],"time":"2025-03-01T10:00:00.000Z"},
          {"header":"YouTube","title":"動画を視聴しました","titleUrl":"https://www.youtube.com/watch?v=zzzzzzzzzzz","time":"2025-03-01T11:00:00.000Z"},
          {"header":"YouTube Music","title":"曲B を視聴しました","titleUrl":"https://music.youtube.com/watch?v=bbbbbbbbbbb","time":"2025-03-02T10:00:00.000Z"}
        ]"#;
        let r = parse(json).unwrap();
        assert_eq!(r.entries.len(), 2);
        assert_eq!(r.skipped, 1);
        assert_eq!((r.entries[0].title.as_str(), r.entries[0].artist.as_str()), ("曲A", "X"));
        assert_eq!(r.entries[1].title, "曲B");
        assert_eq!(r.entries[0].played_at_ms, 1_740_823_200_000);
    }
}
