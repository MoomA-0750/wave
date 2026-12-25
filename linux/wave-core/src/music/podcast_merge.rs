//! YouTube Music で保存した番組と RSS で登録した番組を、出どころで分けずに一つの一覧にする（ADR-0019。Android の PodcastMerge と同じ規則）。
//! 正規化した題と正規化した作者の両方が一致し、作者が空でないときだけ同じ番組とみなして 1 行にまとめ、RSS を表にする。

use std::collections::{HashMap, HashSet};

use super::podcast::PodcastSummary;

/// ライブラリのポッドキャストの 1 行。show が表（RSS とまとめたときは RSS の番組）、youtube はまとめた YouTube Music の番組。
#[derive(Debug, Clone, PartialEq)]
pub struct CombinedShow {
    pub show: PodcastSummary,
    pub youtube: Option<PodcastSummary>,
}

const SEPARATOR: char = '\u{1}';
const BULLET: &str = " • ";
const KIND_LABELS: [&str; 3] = ["podcast", "podcasts", "ポッドキャスト"];

/// まとめた一覧。並びは YouTube Music の順の後ろに RSS の順。まとめた番組は RSS の位置に出る。
/// 同じ側に同じ番組が 2 つあっても、まとめる相手は 1 つだけ（先のもの）。
pub fn combine(youtube: &[PodcastSummary], feeds: &[PodcastSummary]) -> Vec<CombinedShow> {
    let mut by_key: HashMap<String, &PodcastSummary> = HashMap::new();
    for show in youtube {
        if let Some(key) = show_key(show) {
            by_key.entry(key).or_insert(show);
        }
    }
    let mut paired: HashSet<&str> = HashSet::new();
    let feed_rows: Vec<CombinedShow> = feeds
        .iter()
        .map(|feed| {
            let found = show_key(feed).and_then(|key| by_key.remove(&key));
            if let Some(m) = found {
                paired.insert(m.browse_id.as_str());
            }
            CombinedShow { show: feed.clone(), youtube: found.cloned() }
        })
        .collect();
    youtube
        .iter()
        .filter(|s| !paired.contains(s.browse_id.as_str()))
        .map(|s| CombinedShow { show: s.clone(), youtube: None })
        .chain(feed_rows)
        .collect()
}

/// 同じ番組とみなす鍵（正規化した題と作者）。作者が空なら None（まとめない）。
pub fn show_key(show: &PodcastSummary) -> Option<String> {
    let author = key(&strip_kind_label(show.author.as_deref().unwrap_or("")));
    let title = key(&show.title);
    if author.is_empty() || title.is_empty() {
        return None;
    }
    Some(format!("{title}{SEPARATOR}{author}"))
}

/// 同じ回とみなす鍵（正規化した番組名と回の題）。
pub fn episode_key(show_title: &str, episode_title: &str) -> String {
    format!("{}{SEPARATOR}{}", key(show_title), key(episode_title))
}

/// 比べる形: 大文字・小文字、全角・半角（NFKC）、ひらがな・カタカナを区別せず、文字と数字だけを残す。
pub fn key(text: &str) -> String {
    let nfkc = icu_normalizer::ComposingNormalizerBorrowed::new_nfkc().normalize(text);
    let mut out = String::with_capacity(nfkc.len());
    for c in nfkc.chars().flat_map(char::to_lowercase) {
        // カタカナ（ァ〜ヶ）はひらがなに
        let c = if ('ァ'..='ヶ').contains(&c) { char::from_u32(c as u32 - 0x60).unwrap_or(c) } else { c };
        if c.is_alphanumeric() {
            out.push(c);
        }
    }
    out
}

/// 作者の頭に付く種類の表示（「ポッドキャスト • 」「Podcast • 」）を外す。
pub fn strip_kind_label(author: &str) -> String {
    match author.split_once(BULLET) {
        Some((head, rest)) if KIND_LABELS.contains(&head.trim().to_lowercase().as_str()) => rest.trim().to_string(),
        _ => author.to_string(),
    }
}

#[cfg(test)]
mod tests {
    //! Android の PodcastMergeTest と同じ場合（4 つの OS で同じ規則か）。
    use super::*;
    use crate::music::feed;
    use crate::music::models::{ArtistRef, Song};
    use crate::music::new_episodes;
    use crate::music::podcast::PodcastEpisode;

    fn ytm(id: &str, title: &str, author: Option<&str>) -> PodcastSummary {
        PodcastSummary { browse_id: format!("MPSP{id}"), title: title.into(), author: author.map(Into::into), thumbnail_url: None }
    }

    fn rss(url: &str, title: &str, author: Option<&str>) -> PodcastSummary {
        PodcastSummary { browse_id: feed::show_browse_id(url), title: title.into(), author: author.map(Into::into), thumbnail_url: None }
    }

    fn youtube_ids(rows: &[CombinedShow]) -> Vec<Option<&str>> {
        rows.iter().map(|r| r.youtube.as_ref().map(|y| y.browse_id.as_str())).collect()
    }

    #[test]
    fn podcast_merge_combines_when_title_and_author_match() {
        let rows = combine(&[ytm("a", "Rebuild", Some("Rebuild Podcast")), ytm("b", "Other", Some("X"))], &[rss("https://r.example/f", "Rebuild", Some("Rebuild Podcast"))]);
        // YouTube Music の順の後ろに RSS。まとめた番組は RSS の位置に、RSS を表にして出る
        assert_eq!(rows.iter().map(|r| r.show.browse_id.as_str()).collect::<Vec<_>>(), ["MPSPb", "rss:https://r.example/f"]);
        assert_eq!(youtube_ids(&rows), [None, Some("MPSPa")]);
    }

    #[test]
    fn podcast_merge_does_not_combine_without_author() {
        let rows = combine(&[ytm("a", "Rebuild", None)], &[rss("https://r.example/f", "Rebuild", None)]);
        assert_eq!(youtube_ids(&rows), [None, None]);
        // 片方だけ空でもまとめない
        assert_eq!(combine(&[ytm("a", "Rebuild", Some(""))], &[rss("https://r.example/f", "Rebuild", Some("Rebuild Podcast"))]).len(), 2);
    }

    #[test]
    fn podcast_merge_does_not_combine_different_titles() {
        assert_eq!(combine(&[ytm("a", "Rebuild", Some("Rebuild Podcast"))], &[rss("https://r.example/f", "Rebuild FM", Some("Rebuild Podcast"))]).len(), 2);
    }

    #[test]
    fn podcast_merge_folds_width_kana_case_and_punctuation() {
        let rows = combine(
            &[ytm("a", "ＲＥＢＵＩＬＤ！", Some("ぽっどきゃすと 部")), ytm("b", "Podcast", Some("Podcast • Some One"))],
            &[rss("https://r.example/f", "rebuild", Some("ポッドキャスト部")), rss("https://s.example/f", "Podcast", Some("Some One"))],
        );
        assert_eq!(youtube_ids(&rows), [Some("MPSPa"), Some("MPSPb")]);
    }

    #[test]
    fn podcast_merge_pairs_each_show_once() {
        let rows = combine(&[ytm("a", "Rebuild", Some("R"))], &[rss("https://r.example/1", "Rebuild", Some("R")), rss("https://r.example/2", "Rebuild", Some("R"))]);
        assert_eq!(youtube_ids(&rows), [Some("MPSPa"), None]);
    }

    #[test]
    fn podcast_merge_new_episodes_keep_only_the_rss_copy() {
        let now = 1_791_853_200; // 2026-10-13 01:00 UTC
        let xml = "<rss><channel><title>Rebuild</title><itunes:author>Rebuild Podcast</itunes:author>\
            <item><title>401: Ｎｅｗ Ｔｈｉｎｇｓ</title><pubDate>12 Oct 2026 01:00:00 GMT</pubDate><enclosure url=\"https://r.example/401.mp3\"/></item>\
            </channel></rss>";
        let show = feed::parse_feed("https://r.example/f", xml).expect("読める");
        let episode = |id: &str, title: &str, show_title: &str| PodcastEpisode {
            song: Song {
                video_id: id.into(),
                title: title.into(),
                artists: vec![ArtistRef { name: show_title.into(), browse_id: None }],
                album: None,
                duration_seconds: None,
                thumbnail_url: None,
                kind: None,
                is_live: false,
            },
            published_text: Some("1 日前".into()),
            duration_text: None,
            description: None,
            progress_percent: None,
            show_browse_id: None,
        };
        let youtube = [episode("y401", "401: New Things", "Rebuild"), episode("y400", "400: Old", "Rebuild"), episode("z1", "401: New Things", "Other")];
        let merged = new_episodes::merge(&youtube, std::slice::from_ref(&show), now, &[ytm("a", "Rebuild", Some("Rebuild Podcast"))], |_| None);
        // 重なった回は RSS だけ。RSS に無い回・まとめていない番組の回は残る
        let ids: Vec<String> = merged.iter().map(|e| e.song.video_id.clone()).collect();
        assert_eq!(ids, ["y400".to_string(), "z1".into(), feed::audio_video_id("https://r.example/401.mp3")]);
        // 番組を渡さなければ今までどおり全部
        assert_eq!(new_episodes::merge(&youtube, std::slice::from_ref(&show), now, &[], |_| None).len(), 4);
    }
}
