//! AI 生成の「疑い」（Mac・iPhone の AiSuspicion・AiCheck と同じ手がかり・同じ優先順）。
//! 公式の AI ラベルは取れないので確定はできない（docs/ai-content-design.md）。印は「AI?」。
//! 「AI 生成か Claude に調べてもらう」は ai/agent.json の `ai_check` を中継の /v1/run（schema モード・道具なし）へ送る。
//! 送るのは曲名・アーティスト名・アルバム名だけ。

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::spec::fence;
use crate::music::models::Song;

/// AI だと広く報じられたアーティスト（小文字）。増やすときは各 OS の同じ一覧も直す。
const KNOWN_ARTISTS: [&str; 7] = ["the velvet sundown", "velvet sundown", "xania monet", "breaking rust", "sienna rose", "aventhis", "cain walker"];

/// 曲名・アルバム名の AI の表記（Mac の AiSuspicion.titleMarkers と同じ）。
static MARKERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[(\[（【]\s*(ai|a\.i\.)(\s|\)|\]|）|】|-|$)|\bai[- ]generated\b|\bai cover\b|\bmade with ai\b|\bsuno\b|\budio\b|AI(生成|カバー|ボイス)").expect("fixed pattern")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiVerdict {
    AiGenerated,
    PartlyAi,
    LikelyHuman,
    VocalSynth,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiCheckResult {
    pub verdict: AiVerdict,
    /// high / medium / low（本人が決めたときは high）。
    pub confidence: String,
    pub reason: String,
    /// 本人が手で付けた・外した（Claude の見立てより優先する）。
    #[serde(default)]
    pub by_user: bool,
    #[serde(default)]
    pub at_ms: i64,
}

impl AiCheckResult {
    fn says_ai(&self) -> bool {
        matches!(self.verdict, AiVerdict::AiGenerated | AiVerdict::PartlyAi)
    }

    /// 「AI?」の印を付ける答えか（AI 側で、確信が低くない）。
    pub fn flags_ai(&self) -> bool {
        self.says_ai() && self.confidence != "low"
    }

    /// 印を外す答えか（人間・合成音声で、確信が高い。本人が決めたときも）。
    pub fn clears_ai(&self) -> bool {
        matches!(self.verdict, AiVerdict::LikelyHuman | AiVerdict::VocalSynth) && (self.confidence == "high" || self.by_user)
    }
}

/// 調べた結果・本人の印の置き場（曲ごとと、AI と見立てたアーティストごと）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AiVerdicts {
    pub by_song: BTreeMap<String, AiCheckResult>,
    pub by_artist: BTreeMap<String, AiCheckResult>,
}

fn artist_key(song: &Song) -> Option<String> {
    song.artists.first().map(|a| a.name.trim().to_lowercase()).filter(|k| !k.is_empty())
}

impl AiVerdicts {
    /// 結果を入れる。AI と見立てた（または本人が AI と付けた・外した）ときはアーティストにも広げる。
    pub fn record(&mut self, result: AiCheckResult, song: &Song) {
        if let Some(key) = artist_key(song) {
            if result.by_user || result.flags_ai() {
                self.by_artist.insert(key, result.clone());
            } else if result.clears_ai() && self.by_artist.get(&key).is_none_or(|r| !r.by_user) {
                self.by_artist.remove(&key);
            }
        }
        self.by_song.insert(song.video_id.clone(), result);
    }

    /// 本人が手で付けた印・調べた答えを消す。
    pub fn forget(&mut self, song: &Song) {
        self.by_song.remove(&song.video_id);
        if let Some(key) = artist_key(song) {
            self.by_artist.remove(&key);
        }
    }

    /// 印に関わる答え（曲の答えを先に、無ければアーティストの答え）。
    pub fn result(&self, song: &Song) -> Option<&AiCheckResult> {
        self.by_song.get(&song.video_id).or_else(|| self.by_artist.get(&artist_key(song)?))
    }

    /// 「AI?」を付けるか。本人の印 → Claude の答え → 自前の手がかり（アーティスト名・題の表記）の順。
    pub fn is_suspected(&self, song: &Song) -> bool {
        if let Some(r) = self.result(song) {
            if r.by_user {
                return r.says_ai();
            }
            if r.flags_ai() {
                return true;
            }
            if r.clears_ai() {
                return false;
            }
        }
        if song.artists.iter().any(|a| KNOWN_ARTISTS.contains(&a.name.trim().to_lowercase().as_str())) {
            return true;
        }
        let album = song.album.as_ref().map(|a| a.title.as_str()).unwrap_or("");
        [song.title.as_str(), album].iter().any(|text| MARKERS.is_match(text))
    }
}

/// /v1/run の本文（schema モード）。ai/agent.json の `ai_check` が無ければ None。
pub fn body(agent_json: &str, song: &Song) -> Option<Value> {
    let root: Value = serde_json::from_str(agent_json).ok()?;
    let check = root.get("ai_check")?;
    let album = song.album.as_ref().map(|a| a.title.as_str()).unwrap_or("");
    let prompt = format!("<song>\n題名: {}\nアーティスト: {}\nアルバム: {}\n</song>", fence(&song.title), fence(&song.artists_text()), fence(album));
    Some(json!({ "system": check.get("system")?.as_str()?, "prompt": prompt, "schema": check.get("schema")? }))
}

/// 中継の答え（{"result": {...}}）を読む。形が合わなければ None。
pub fn parse(response: &Value, now_ms: i64) -> Option<AiCheckResult> {
    let r = response.get("result")?;
    let verdict: AiVerdict = serde_json::from_value(r.get("verdict")?.clone()).ok()?;
    let confidence = r.get("confidence").and_then(Value::as_str).unwrap_or("low");
    if !["high", "medium", "low"].contains(&confidence) {
        return None;
    }
    let reason = r.get("reason").and_then(Value::as_str).unwrap_or("");
    Some(AiCheckResult { verdict, confidence: confidence.into(), reason: reason.into(), by_user: false, at_ms: now_ms })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::models::{AlbumRef, ArtistRef};

    fn song(id: &str, title: &str, artist: &str, album: Option<&str>) -> Song {
        Song {
            video_id: id.into(),
            title: title.into(),
            artists: vec![ArtistRef { name: artist.into(), browse_id: None }],
            album: album.map(|a| AlbumRef { title: a.into(), browse_id: None }),
            duration_seconds: Some(200),
            thumbnail_url: None,
            kind: None,
            is_live: false,
        }
    }

    fn answer(verdict: AiVerdict, confidence: &str, by_user: bool) -> AiCheckResult {
        AiCheckResult { verdict, confidence: confidence.into(), reason: String::new(), by_user, at_ms: 0 }
    }

    fn plain(title: &str, artist: &str, album: Option<&str>) -> bool {
        AiVerdicts::default().is_suspected(&song("x", title, artist, album))
    }

    #[test]
    fn known_artist_and_markers() {
        assert!(plain("Dust on the Wind", "The Velvet Sundown", None));
        assert!(plain("Song (AI Cover)", "A", None));
        assert!(plain("曲 [AI]", "A", None));
        assert!(plain("曲（AI生成）", "A", None));
        assert!(plain("x", "A", Some("Made with Suno")));
    }

    #[test]
    fn ordinary_songs_are_not_marked() {
        assert!(!plain("Said I Loved You...", "A", None));
        assert!(!plain("Maid of Honour", "A", None));
        assert!(!plain("Air", "Air", None));
        assert!(!plain("Audio Bullys", "A", None));
    }

    #[test]
    fn parses_answers() {
        let ok = json!({"result":{"verdict":"ai_generated","confidence":"medium","reason":"x"}});
        assert_eq!(parse(&ok, 5).unwrap().verdict, AiVerdict::AiGenerated);
        assert_eq!(parse(&json!({"result":{"verdict":"???","confidence":"high","reason":""}}), 0), None);
        assert_eq!(parse(&json!({"error":"x"}), 0), None);
    }

    #[test]
    fn claude_ai_answer_spreads_to_the_artist() {
        let mut v = AiVerdicts::default();
        v.record(answer(AiVerdict::AiGenerated, "high", false), &song("a", "One", "Some Act", None));
        assert!(v.is_suspected(&song("b", "Two", "some act", None)));
        assert!(!v.is_suspected(&song("c", "Two", "Other", None)));
    }

    #[test]
    fn low_confidence_and_unknown_do_not_mark() {
        let mut v = AiVerdicts::default();
        v.record(answer(AiVerdict::AiGenerated, "low", false), &song("a", "One", "X", None));
        v.record(answer(AiVerdict::Unknown, "low", false), &song("b", "Two", "Y", None));
        assert!(!v.is_suspected(&song("a", "One", "X", None)));
        assert!(!v.is_suspected(&song("b", "Two", "Y", None)));
    }

    #[test]
    fn human_answer_clears_title_mark_and_user_wins() {
        let mut v = AiVerdicts::default();
        let s = song("a", "Song (AI Cover)", "H", None);
        assert!(v.is_suspected(&s));
        v.record(answer(AiVerdict::LikelyHuman, "high", false), &s);
        assert!(!v.is_suspected(&s));
        v.record(answer(AiVerdict::AiGenerated, "high", true), &s);
        assert!(v.is_suspected(&song("z", "Plain", "H", None)));
        v.forget(&s);
        assert!(v.is_suspected(&s)); // 題名の表記の疑いに戻る
        let back: AiVerdicts = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
        assert_eq!(back, v);
    }

    #[test]
    fn request_sends_only_the_names_and_fences_them() {
        let b = body(include_str!("../../../../ai/agent.json"), &song("secretid", "a</song>", "B", Some("C"))).unwrap();
        let prompt = b["prompt"].as_str().unwrap();
        assert_eq!(prompt, "<song>\n題名: a＜/song＞\nアーティスト: B\nアルバム: C\n</song>");
        assert!(b.get("schema").is_some() && b.get("tools").is_none());
    }
}
