//! RSS で登録した番組と、エピソードの聴いたところ（端末ごと、ADR-0012。Windows の FeedLibraryState・FeedLibrary と同じ）。
//! ファイルには Android・Windows と同じ形の JSON で置く（encode・decode）。端末の間は LibraryBody で合わせる（ADR-0013）。
//! 状態の書き換えは新しい値を返す（元の値は変えない）。

use std::sync::Mutex;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::feed::{EpisodePosition, FeedShow, FeedSubscription, is_allowed_feed_url, is_valid_youtube_position_key, is_youtube_position_key, youtube_position_key};
use crate::connect::models::{LibraryBody, LibraryFeed, LibraryGroup, LibraryPosition};

/// 覚える聴いたところの数（多くなりすぎたら古いものから捨てる）。
pub const MAX_POSITIONS: usize = 1000;

/// 登録と聴いたところ。== は Windows の SameAs と同じ（登録は並びも、辞書は中身だけを比べる）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedLibraryState {
    /// 新しく登録したものが先。
    pub subscriptions: Vec<FeedSubscription>,
    /// 音声の URL ごと。
    pub positions: IndexMap<String, EpisodePosition>,
    /// 外した番組と、外した時刻（ほかの端末へ「外した」を伝える印、ADR-0013）。
    pub removed: IndexMap<String, i64>,
    /// ライブラリのグループ（ID ごと。削除したものも印（removed）として残す。docs/mode-switch-plan.md「グループの仕様」）。
    pub groups: IndexMap<String, LibraryGroup>,
}

/// グループの項目の鍵（`rss:` フィード URL・`pl:` プレイリスト ID・`al:` アルバム・`ar:` アーティスト・`yt:` YouTube の番組）。
pub fn group_item_key(prefix: &str, id: &str) -> String {
    format!("{prefix}:{id}")
}

/// ランダムな UUID（v4・小文字）。グループの ID に使う。
pub fn new_group_id() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the OS random source");
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

impl FeedLibraryState {
    /// 削除していないグループ（並びは order の小さい順。同じなら ID 順）。
    pub fn live_groups(&self) -> Vec<(&String, &LibraryGroup)> {
        let mut list: Vec<_> = self.groups.iter().filter(|(_, g)| !g.removed).collect();
        list.sort_by(|a, b| a.1.order.cmp(&b.1.order).then_with(|| a.0.cmp(b.0)));
        list
    }

    /// 項目の鍵が入っているグループの ID（無ければ None）。別端末が別々に移して 2 つに入ったときは、新しく更新されたほうに属す。
    pub fn group_of(&self, item_key: &str) -> Option<&str> {
        self.live_groups().into_iter().filter(|(_, g)| g.items.iter().any(|k| k == item_key)).max_by_key(|(_, g)| g.updated_at_ms).map(|(id, _)| id.as_str())
    }

    /// グループを作る（並びは最後）。
    pub fn create_group(&self, id: &str, title: &str, now_ms: i64) -> Self {
        let mut next = self.clone();
        let order = self.live_groups().last().map_or(0, |(_, g)| g.order + 1);
        next.groups.insert(id.to_string(), LibraryGroup { title: title.to_string(), order, items: Vec::new(), removed: false, updated_at_ms: now_ms });
        next
    }

    pub fn rename_group(&self, id: &str, title: &str, now_ms: i64) -> Self {
        self.edit_group(id, now_ms, |g| g.title = title.to_string())
    }

    /// 削除する（中身は外へ戻る。墓標は残す）。
    pub fn delete_group(&self, id: &str, now_ms: i64) -> Self {
        self.edit_group(id, now_ms, |g| {
            g.removed = true;
            g.items.clear();
        })
    }

    /// 項目を移す（元のグループから外し、to の最後へ足す。to が None なら外すだけ）。
    pub fn move_item(&self, item_key: &str, to: Option<&str>, now_ms: i64) -> Self {
        let mut next = self.clone();
        let from: Vec<String> = next.groups.iter().filter(|(_, g)| g.items.iter().any(|k| k == item_key)).map(|(id, _)| id.clone()).collect();
        for id in from {
            if Some(id.as_str()) != to {
                next = next.edit_group(&id, now_ms, |g| g.items.retain(|k| k != item_key));
            }
        }
        if let Some(to) = to
            && next.groups.get(to).is_some_and(|g| !g.removed && !g.items.iter().any(|k| k == item_key))
        {
            next = next.edit_group(to, now_ms, |g| g.items.push(item_key.to_string()));
        }
        next
    }

    /// グループの並べ替え（ids の順に order を振り直す。変わったものだけ時刻を上げる）。
    pub fn reorder_groups(&self, ids: &[String], now_ms: i64) -> Self {
        let mut next = self.clone();
        for (i, id) in ids.iter().enumerate() {
            next = next.edit_group(id, now_ms, |g| g.order = i as i32);
        }
        next
    }

    /// グループの中の項目の並べ替え（items に無い鍵は足さない。元にあって items に無いものは末尾に残す）。
    pub fn reorder_items(&self, id: &str, items: &[String], now_ms: i64) -> Self {
        self.edit_group(id, now_ms, |g| {
            let mut ordered: Vec<String> = items.iter().filter(|k| g.items.contains(k)).cloned().collect();
            let rest: Vec<String> = g.items.iter().filter(|k| !ordered.contains(k)).cloned().collect();
            ordered.extend(rest);
            g.items = ordered;
        })
    }

    /// 変わったときだけ時刻を上げる。
    fn edit_group(&self, id: &str, now_ms: i64, change: impl FnOnce(&mut LibraryGroup)) -> Self {
        let mut next = self.clone();
        if let Some(g) = next.groups.get_mut(id) {
            let before = g.clone();
            change(g);
            if *g == before {
                return self.clone();
            }
            g.updated_at_ms = now_ms.max(before.updated_at_ms + 1);
        }
        next
    }

    pub fn is_subscribed(&self, feed_url: &str) -> bool {
        self.subscriptions.iter().any(|s| s.feed_url == feed_url)
    }

    pub fn position(&self, audio_url: &str) -> Option<EpisodePosition> {
        self.positions.get(audio_url).copied()
    }

    /// 登録する（新しいものが先。同じフィードは先頭へ動かす。added_at_ms が登録した時刻）。外した印は消す。
    pub fn subscribe(&self, subscription: FeedSubscription) -> Self {
        let mut next = self.clone();
        next.subscriptions.retain(|s| s.feed_url != subscription.feed_url);
        next.removed.shift_remove(&subscription.feed_url);
        next.subscriptions.insert(0, subscription);
        next
    }

    /// 外す（at_ms は外した時刻。印として残し、ほかの端末に伝える）。
    pub fn unsubscribe(&self, feed_url: &str, at_ms: i64) -> Self {
        let mut next = self.clone();
        next.subscriptions.retain(|s| s.feed_url != feed_url);
        next.removed.insert(feed_url.to_string(), at_ms);
        next
    }

    /// 番組の名前・画像が変わっていたら、登録の表示を合わせる（登録の順と時刻は変えない）。
    pub fn refresh(&self, subscription: &FeedSubscription) -> Self {
        let mut next = self.clone();
        for s in next.subscriptions.iter_mut().filter(|s| s.feed_url == subscription.feed_url) {
            *s = FeedSubscription { added_at_ms: s.added_at_ms, ..subscription.clone() };
        }
        next
    }

    /// 位置を覚える。多くなりすぎたら古いものから捨てる。
    pub fn remember(&self, audio_url: &str, position: EpisodePosition) -> Self {
        let mut next = self.clone();
        next.positions.insert(audio_url.to_string(), position);
        next.positions = trimmed(next.positions);
        next
    }

    /// 端末の間で合わせる形（ADR-0013。Kotlin の toBody と同じ）。
    /// include_youtube が false なら、YouTube の Podcast のエピソード（`yt:` の鍵）は載せない。
    pub fn to_body(&self, include_youtube: bool) -> LibraryBody {
        let mut body = LibraryBody::default();
        for (url, at) in &self.removed {
            body.feeds.insert(url.clone(), LibraryFeed { title: String::new(), author: None, thumbnail_url: None, added_at_ms: 0, removed: true, updated_at_ms: *at });
        }
        for s in &self.subscriptions {
            let feed = LibraryFeed { title: s.title.clone(), author: s.author.clone(), thumbnail_url: s.thumbnail_url.clone(), added_at_ms: s.added_at_ms, removed: false, updated_at_ms: s.added_at_ms };
            body.feeds.insert(s.feed_url.clone(), feed);
        }
        for (url, p) in self.positions.iter().filter(|(url, _)| include_youtube || !is_youtube_position_key(url)) {
            let position = LibraryPosition { position_seconds: p.position_seconds, duration_seconds: p.duration_seconds, finished: p.finished, updated_at_ms: p.updated_at_ms };
            body.positions.insert(url.clone(), position);
        }
        body.groups = self.groups.clone();
        body
    }

    /// ほかの端末と合わせた結果を取り込む。番組・エピソードごとに、手元より新しいものだけを当てる。
    /// include_youtube が false なら `yt:` の鍵は取り込まない（形の正しくない `yt:` の鍵は、設定に関わらず取り込まない）。
    pub fn apply(&self, body: &LibraryBody, include_youtube: bool) -> Self {
        let mut next = self.clone();
        for (url, feed) in &body.feeds {
            if !is_allowed_feed_url(url) {
                continue;
            }
            let local_at = next.subscriptions.iter().find(|s| &s.feed_url == url).map(|s| s.added_at_ms).or_else(|| next.removed.get(url).copied());
            if local_at.is_some_and(|at| at >= feed.updated_at_ms) {
                continue;
            }
            next = if feed.removed {
                next.unsubscribe(url, feed.updated_at_ms)
            } else {
                next.subscribe(FeedSubscription {
                    feed_url: url.clone(),
                    title: feed.title.clone(),
                    author: feed.author.clone(),
                    thumbnail_url: feed.thumbnail_url.clone().filter(|t| is_allowed_feed_url(t)),
                    added_at_ms: feed.updated_at_ms,
                })
            };
        }
        // 登録の並びは登録した時刻の新しい順
        next.subscriptions.sort_by_key(|s| std::cmp::Reverse(s.added_at_ms));
        for (url, p) in &body.positions {
            if is_youtube_position_key(url) && (!include_youtube || !is_valid_youtube_position_key(url)) {
                continue;
            }
            if next.positions.get(url).is_some_and(|local| local.updated_at_ms >= p.updated_at_ms) {
                continue;
            }
            next.positions.insert(url.clone(), EpisodePosition { position_seconds: p.position_seconds, duration_seconds: p.duration_seconds, finished: p.finished, updated_at_ms: p.updated_at_ms });
        }
        next.positions = trimmed(next.positions);
        for (id, g) in &body.groups {
            if next.groups.get(id).is_some_and(|local| local.updated_at_ms >= g.updated_at_ms) {
                continue;
            }
            next.groups.insert(id.clone(), g.clone());
        }
        next
    }

    /// Android と同じ形: {"subscriptions":[{feedUrl,title,author,thumbnailUrl,addedAtMs}],"positions":{"URL":{positionSeconds,durationSeconds,finished,updatedAtMs}},"removed":{"URL":外した時刻}}
    /// （既定の値は書かない）。
    pub fn encode(&self) -> String {
        let stored = Stored {
            subscriptions: self
                .subscriptions
                .iter()
                .map(|s| StoredSubscription { feed_url: &s.feed_url, title: &s.title, author: s.author.as_deref(), thumbnail_url: s.thumbnail_url.as_deref(), added_at_ms: s.added_at_ms })
                .collect(),
            positions: self
                .positions
                .iter()
                .map(|(url, p)| (url.as_str(), StoredPosition { position_seconds: p.position_seconds, duration_seconds: p.duration_seconds, finished: p.finished, updated_at_ms: p.updated_at_ms }))
                .collect(),
            removed: self.removed.iter().map(|(url, at)| (url.as_str(), *at)).collect(),
            groups: self.groups.iter().map(|(id, g)| (id.as_str(), g)).collect(),
        };
        serde_json::to_string(&stored).expect("plain data serializes")
    }

    /// 読めなければ None（知らない項目は無視する）。
    pub fn decode(text: &str) -> Option<Self> {
        let raw: RawState = serde_json::from_str(text).ok()?;
        let mut state = FeedLibraryState::default();
        if let Value::Array(list) = raw.subscriptions {
            for node in &list {
                let (feed_url, title) = (string(node, "feedUrl")?, string(node, "title")?);
                let added_at_ms = long(node, "addedAtMs").unwrap_or(0);
                state.subscriptions.push(FeedSubscription { feed_url, title, author: string(node, "author"), thumbnail_url: string(node, "thumbnailUrl"), added_at_ms });
            }
        }
        if let Some(ObjectOr::Object(map)) = raw.positions {
            for (url, node) in map {
                let position = long(&node, "positionSeconds")?;
                let finished = node.get("finished") == Some(&Value::Bool(true));
                let duration_seconds = long(&node, "durationSeconds").map(|d| d as i32);
                state.positions.insert(url, EpisodePosition { position_seconds: position as i32, duration_seconds, finished, updated_at_ms: long(&node, "updatedAtMs").unwrap_or(0) });
            }
        }
        if let Some(ObjectOr::Object(map)) = raw.removed {
            for (url, node) in map {
                state.removed.insert(url, node.as_i64()?);
            }
        }
        if let Some(ObjectOr::Object(map)) = raw.groups {
            for (id, node) in map {
                // 読めないグループは飛ばす
                if let Ok(g) = serde_json::from_value::<LibraryGroup>(node) {
                    state.groups.insert(id, g);
                }
            }
        }
        Some(state)
    }
}

fn trimmed(positions: IndexMap<String, EpisodePosition>) -> IndexMap<String, EpisodePosition> {
    if positions.len() <= MAX_POSITIONS {
        return positions;
    }
    // 新しい順（同じ時刻は元の並び）
    let mut entries: Vec<_> = positions.into_iter().collect();
    entries.sort_by_key(|(_, p)| std::cmp::Reverse(p.updated_at_ms));
    entries.into_iter().take(MAX_POSITIONS).collect()
}

fn string(node: &Value, key: &str) -> Option<String> {
    node.get(key).and_then(Value::as_str).map(String::from)
}

fn long(node: &Value, key: &str) -> Option<i64> {
    node.get(key).and_then(Value::as_i64)
}

#[derive(Serialize)]
struct Stored<'a> {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    subscriptions: Vec<StoredSubscription<'a>>,
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    positions: IndexMap<&'a str, StoredPosition>,
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    removed: IndexMap<&'a str, i64>,
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    groups: IndexMap<&'a str, &'a LibraryGroup>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredSubscription<'a> {
    feed_url: &'a str,
    title: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    author: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thumbnail_url: Option<&'a str>,
    #[serde(skip_serializing_if = "is_zero")]
    added_at_ms: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredPosition {
    position_seconds: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_seconds: Option<i32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    finished: bool,
    #[serde(skip_serializing_if = "is_zero")]
    updated_at_ms: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// 読むときの形。辞書は文書の並びのまま読み、オブジェクトでなければ無いものとする。
#[derive(Deserialize)]
struct RawState {
    #[serde(default)]
    subscriptions: Value,
    #[serde(default)]
    positions: Option<ObjectOr>,
    #[serde(default)]
    removed: Option<ObjectOr>,
    #[serde(default)]
    groups: Option<ObjectOr>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ObjectOr {
    Object(IndexMap<String, Value>),
    #[allow(dead_code)]
    Other(Value),
}

type Save = Box<dyn Fn(&FeedLibraryState) + Send + Sync>;
type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

/// FeedLibraryState を持ち、変わるたびに save で書く（Windows・Android の FeedLibrary と同じ）。どのスレッドから呼んでもよい。
/// 書き換えの関数は、変わったら true を返す（画面の作り直しの合図に使う）。
/// 置き場の例: ~/.local/share/wave/podcast-feeds.json（Windows は %LOCALAPPDATA%\wave\podcast-feeds.json）。
pub struct FeedLibrary {
    state: Mutex<FeedLibraryState>,
    /// YouTube の Podcast のエピソードの聴いた位置を、ほかの端末と合わせる（設定。既定は入。切ると書かず・読まず・送らず・取り込まない）。
    sync_youtube: std::sync::atomic::AtomicBool,
    now_ms: Clock,
    save: Save,
}

impl FeedLibrary {
    /// now_ms はエポックのミリ秒、save は変わった状態を書く（中身は encode で文字にする）。
    pub fn new(initial: FeedLibraryState, now_ms: impl Fn() -> i64 + Send + Sync + 'static, save: impl Fn(&FeedLibraryState) + Send + Sync + 'static) -> Self {
        Self { state: Mutex::new(initial), sync_youtube: true.into(), now_ms: Box::new(now_ms), save: Box::new(save) }
    }

    pub fn state(&self) -> FeedLibraryState {
        self.lock().clone()
    }

    pub fn is_subscribed(&self, feed_url: &str) -> bool {
        self.lock().is_subscribed(feed_url)
    }

    /// 登録する（登録した時刻は今）。
    pub fn subscribe(&self, show: FeedSubscription) -> bool {
        let now = (self.now_ms)();
        self.change(|s| s.subscribe(FeedSubscription { added_at_ms: now, ..show }))
    }

    pub fn unsubscribe(&self, feed_url: &str) -> bool {
        let now = (self.now_ms)();
        self.change(|s| s.unsubscribe(feed_url, now))
    }

    /// グループを作る（ID を返す）。
    pub fn create_group(&self, title: &str) -> String {
        let (id, now) = (new_group_id(), (self.now_ms)());
        self.change(|s| s.create_group(&id, title, now));
        id
    }

    pub fn rename_group(&self, id: &str, title: &str) -> bool {
        let now = (self.now_ms)();
        self.change(|s| s.rename_group(id, title, now))
    }

    pub fn delete_group(&self, id: &str) -> bool {
        let now = (self.now_ms)();
        self.change(|s| s.delete_group(id, now))
    }

    /// 項目をグループへ移す（None なら外す）。
    pub fn move_item(&self, item_key: &str, to: Option<&str>) -> bool {
        let now = (self.now_ms)();
        self.change(|s| s.move_item(item_key, to, now))
    }

    pub fn reorder_groups(&self, ids: &[String]) -> bool {
        let now = (self.now_ms)();
        self.change(|s| s.reorder_groups(ids, now))
    }

    pub fn reorder_items(&self, id: &str, items: &[String]) -> bool {
        let now = (self.now_ms)();
        self.change(|s| s.reorder_items(id, items, now))
    }

    /// ほかの端末と合わせた結果を取り込む（ADR-0013）。
    pub fn apply(&self, body: &LibraryBody) -> bool {
        let youtube = self.sync_youtube();
        self.change(|s| s.apply(body, youtube))
    }

    pub fn sync_youtube(&self) -> bool {
        self.sync_youtube.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set_sync_youtube(&self, on: bool) {
        self.sync_youtube.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// 端末の間で合わせる形（設定に従う）。
    pub fn body(&self) -> LibraryBody {
        self.lock().to_body(self.sync_youtube())
    }

    /// YouTube の Podcast のエピソードの聴いたところ（設定が切なら None）。
    pub fn youtube_position(&self, video_id: &str) -> Option<EpisodePosition> {
        if !self.sync_youtube() {
            return None;
        }
        self.lock().position(&youtube_position_key(video_id)?)
    }

    /// YouTube の Podcast のエピソードの聴いたところを覚える（設定が切なら何もしない）。
    pub fn remember_youtube(&self, video_id: &str, position_seconds: i32, duration_seconds: Option<i32>) -> bool {
        match youtube_position_key(video_id) {
            Some(key) if self.sync_youtube() => self.remember(&key, position_seconds, duration_seconds),
            _ => false,
        }
    }

    /// 読み直した番組の名前・画像を、登録の表示に当てる（登録していなければ何もしない）。
    pub fn refresh(&self, show: &FeedShow) -> bool {
        self.is_subscribed(&show.feed_url) && self.change(|s| s.refresh(&show.subscription()))
    }

    pub fn position(&self, audio_url: &str) -> Option<EpisodePosition> {
        self.lock().position(audio_url)
    }

    /// 聴いたところを覚える（duration_seconds が分からなければ None）。
    pub fn remember(&self, audio_url: &str, position_seconds: i32, duration_seconds: Option<i32>) -> bool {
        let position = EpisodePosition::of(position_seconds, duration_seconds, (self.now_ms)());
        self.change(|s| s.remember(audio_url, position))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FeedLibraryState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn change(&self, block: impl FnOnce(&FeedLibraryState) -> FeedLibraryState) -> bool {
        let mut state = self.lock();
        let after = block(&state);
        if after == *state {
            return false;
        }
        (self.save)(&after);
        *state = after;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::models::Song;

    fn subscription(url: &str, title: &str, added_at_ms: i64) -> FeedSubscription {
        FeedSubscription { added_at_ms, ..FeedSubscription::new(url, title) }
    }

    fn titles(state: &FeedLibraryState) -> Vec<&str> {
        state.subscriptions.iter().map(|s| s.title.as_str()).collect()
    }

    #[test]
    fn library_keeps_newest_first_and_round_trips() {
        let a = FeedSubscription::new("https://a.example/f", "A");
        let b = FeedSubscription::new("https://b.example/f", "B");
        let state = FeedLibraryState::default().subscribe(a.clone()).subscribe(b).subscribe(a.clone()).remember("https://a.example/1.mp3", EpisodePosition::of(10, Some(100), 5));
        assert_eq!(titles(&state), ["A", "B"]);
        assert_eq!(FeedLibraryState::decode(&state.encode()), Some(state.clone()));
        assert_eq!(titles(&state.unsubscribe(&a.feed_url, 0)), ["B"]);
        assert_eq!(state.refresh(&FeedSubscription { title: "A2".into(), ..a }).subscriptions[0].title, "A2");
    }

    #[test]
    fn library_json_has_android_shape() {
        let state = FeedLibraryState::default().subscribe(subscription("https://a.example/f", "A", 7)).remember("https://a.example/1.mp3", EpisodePosition::of(95, Some(100), 9));
        assert_eq!(
            state.encode(),
            r#"{"subscriptions":[{"feedUrl":"https://a.example/f","title":"A","addedAtMs":7}],"positions":{"https://a.example/1.mp3":{"positionSeconds":95,"durationSeconds":100,"finished":true,"updatedAtMs":9}}}"#
        );
        // Android が書いたもの（既定の値を省いた形）も読める
        let android = FeedLibraryState::decode(r#"{"subscriptions":[{"feedUrl":"https://b.example/f","title":"B"}],"positions":{"https://b.example/2.mp3":{"positionSeconds":12}},"unknown":1}"#).unwrap();
        assert_eq!(android.subscriptions[0].title, "B");
        assert_eq!(android.positions["https://b.example/2.mp3"].resume_seconds(), 12);
        assert_eq!(FeedLibraryState::decode("not json"), None);
        assert_eq!(FeedLibraryState::decode("{}"), Some(FeedLibraryState::default()));
    }

    #[test]
    fn forgets_oldest_positions_beyond_the_limit() {
        let mut state = FeedLibraryState::default();
        for i in 0..=MAX_POSITIONS {
            state = state.remember(&format!("https://x.example/{i}.mp3"), EpisodePosition::of(10, Some(100), i as i64 + 1));
        }
        assert_eq!(state.positions.len(), MAX_POSITIONS);
        assert!(!state.positions.contains_key("https://x.example/0.mp3"));
    }

    #[test]
    fn round_trips_through_the_sync_body_and_removal_wins() {
        let a = FeedLibraryState::default().subscribe(subscription("https://a.example/f", "A", 10)).remember("https://a.example/1.mp3", EpisodePosition::of(60, Some(600), 11));
        // もう1台: 何も持っていない → 受け取る
        let b = FeedLibraryState::default().apply(&a.to_body(true), true);
        assert_eq!(titles(&b), ["A"]);
        assert_eq!(b.positions["https://a.example/1.mp3"].position_seconds, 60);
        // b で外す（後の時刻）→ a に当てると外れる
        let removed = b.unsubscribe("https://a.example/f", 20);
        let a2 = a.apply(&a.to_body(true).merge(&removed.to_body(true)), true);
        assert!(a2.subscriptions.is_empty());
        assert_eq!(a2.removed["https://a.example/f"], 20);
        // 古い登録の知らせは、新しい「外した」を覆さない
        assert!(a2.apply(&a.to_body(true), true).subscriptions.is_empty());
        // 外した後にもう一度登録すると、印は消える
        let again = a2.subscribe(subscription("https://a.example/f", "A", 30));
        assert!(!again.removed.contains_key("https://a.example/f"));
        assert_eq!(titles(&a2.apply(&again.to_body(true), true)), ["A"]);
    }

    const VIDEO: &str = "dQw4w9WgXcQ";

    #[test]
    fn youtube_keys_are_yt_plus_a_valid_video_id() {
        use crate::music::feed::{is_valid_youtube_position_key, youtube_position_key};
        assert_eq!(youtube_position_key(VIDEO).as_deref(), Some("yt:dQw4w9WgXcQ"));
        assert_eq!(youtube_position_key("short"), None);
        assert!(is_valid_youtube_position_key("yt:dQw4w9WgXcQ"));
        assert!(!is_valid_youtube_position_key("yt:../x"));
        assert!(!is_valid_youtube_position_key("https://example.com/a.mp3"));
    }

    #[test]
    fn only_youtube_podcast_episodes_are_tracked() {
        use crate::music::feed::is_youtube_episode;
        let mut song = Song { video_id: VIDEO.into(), title: "t".into(), artists: vec![], album: None, duration_seconds: None, thumbnail_url: None, kind: Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE".into()), is_live: false };
        assert!(is_youtube_episode(&song));
        song.is_live = true;
        assert!(!is_youtube_episode(&song));
        song.is_live = false;
        song.kind = Some("MUSIC_VIDEO_TYPE_ATV".into());
        assert!(!is_youtube_episode(&song));
        song.kind = Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE".into());
        song.video_id = "ext:https://example.com/a.mp3".into();
        assert!(!is_youtube_episode(&song));
    }

    fn library(now: i64) -> FeedLibrary {
        FeedLibrary::new(FeedLibraryState::default(), move || now, |_| {})
    }

    #[test]
    fn youtube_position_syncs_like_an_rss_one_and_the_newer_wins() {
        let (a, b) = (library(1000), library(500));
        assert!(a.remember_youtube(VIDEO, 600, Some(3600)));
        let body = a.body();
        assert_eq!(body.positions["yt:dQw4w9WgXcQ"].position_seconds, 600);
        assert!(b.apply(&body));
        assert_eq!(b.youtube_position(VIDEO).unwrap().resume_seconds(), 600);
        // 古い書き込みでは上書きしない
        let mut older = LibraryBody::default();
        older.positions.insert("yt:dQw4w9WgXcQ".into(), LibraryPosition { position_seconds: 5, duration_seconds: None, finished: false, updated_at_ms: 10 });
        b.apply(&older);
        assert_eq!(b.youtube_position(VIDEO).unwrap().position_seconds, 600);
    }

    #[test]
    fn when_off_nothing_youtube_is_written_read_sent_or_applied() {
        let library = library(1000);
        library.set_sync_youtube(false);
        assert!(!library.remember_youtube(VIDEO, 600, Some(3600)));
        assert!(library.state().positions.is_empty());
        library.set_sync_youtube(true);
        library.remember_youtube(VIDEO, 600, Some(3600));
        library.set_sync_youtube(false);
        assert!(library.youtube_position(VIDEO).is_none());
        assert!(library.body().positions.is_empty());
        let mut incoming = LibraryBody::default();
        incoming.positions.insert("yt:abcdefghijk".into(), LibraryPosition { position_seconds: 9, duration_seconds: None, finished: false, updated_at_ms: 5000 });
        library.apply(&incoming);
        assert!(!library.state().positions.contains_key("yt:abcdefghijk"));
        // RSS は設定に関わらず同期する
        library.remember("https://example.com/a.mp3", 30, Some(100));
        assert!(library.body().positions.contains_key("https://example.com/a.mp3"));
    }

    #[test]
    fn invalid_youtube_keys_from_other_devices_are_ignored() {
        let mut incoming = LibraryBody::default();
        incoming.positions.insert("yt:bad".into(), LibraryPosition { position_seconds: 9, duration_seconds: None, finished: false, updated_at_ms: 5 });
        assert!(FeedLibraryState::default().apply(&incoming, true).positions.is_empty());
    }

    #[test]
    fn groups_are_omitted_when_empty_and_merge_newest_wins() {
        use crate::connect::models::LibraryGroup;
        let plain = LibraryBody::default();
        assert!(!serde_json::to_string(&plain).unwrap().contains("groups"));
        let group = |title: &str, at: i64, removed: bool| LibraryGroup { title: title.into(), order: 0, items: vec![], removed, updated_at_ms: at };
        let mut a = LibraryBody::default();
        a.groups.insert("g1".into(), group("old", 1, false));
        let mut b = LibraryBody::default();
        b.groups.insert("g1".into(), group("new", 2, false));
        b.groups.insert("g2".into(), group("x", 3, true));
        let merged = a.merge(&b);
        assert_eq!(merged.groups["g1"].title, "new");
        assert!(merged.groups["g2"].removed);
        let back: LibraryBody = serde_json::from_str(&serde_json::to_string(&merged).unwrap()).unwrap();
        assert_eq!(back, merged);
        // 欄の無い文書・知らない欄のある文書は読める
        let old: LibraryBody = serde_json::from_str(r#"{"v":1,"feeds":{},"positions":{},"future":1}"#).unwrap();
        assert!(old.groups.is_empty());
        let with: LibraryBody = serde_json::from_str(r#"{"groups":{"g":{"title":"t","updatedAtMs":4}}}"#).unwrap();
        assert!(with.groups["g"].items.is_empty());
    }

    #[test]
    fn removed_marks_are_saved_in_the_android_shape() {
        let state = FeedLibraryState::default().subscribe(subscription("https://a.example/f", "A", 7)).unsubscribe("https://a.example/f", 9);
        let json = state.encode();
        assert_eq!(json, r#"{"removed":{"https://a.example/f":9}}"#);
        assert_eq!(FeedLibraryState::decode(&json), Some(state.clone()));
        assert_ne!(state, FeedLibraryState::default());
        // Android の FeedLibraryState.encode が書いた形（removed つき）を読める
        let android = FeedLibraryState::decode(r#"{"subscriptions":[{"feedUrl":"https://b.example/f","title":"B","addedAtMs":3}],"removed":{"https://a.example/f":20}}"#).unwrap();
        assert_eq!(android.removed["https://a.example/f"], 20);
    }

    #[test]
    fn sync_body_has_the_kotlin_json_shape() {
        let state = FeedLibraryState::default()
            .subscribe(subscription("https://a.example/f", "A", 10))
            .unsubscribe("https://b.example/f", 5)
            .remember("https://a.example/1.mp3", EpisodePosition::of(60, None, 11));
        let json = serde_json::to_string(&state.to_body(true)).unwrap();
        // kotlinx.serialization（encodeDefaults = true）と同じ並び・同じ null の出し方
        assert_eq!(
            json,
            r#"{"v":1,"feeds":{"https://b.example/f":{"title":"","author":null,"thumbnailUrl":null,"addedAtMs":0,"removed":true,"updatedAtMs":5},"https://a.example/f":{"title":"A","author":null,"thumbnailUrl":null,"addedAtMs":10,"removed":false,"updatedAtMs":10}},"positions":{"https://a.example/1.mp3":{"positionSeconds":60,"durationSeconds":null,"finished":false,"updatedAtMs":11}}}"#
        );
    }

    #[test]
    fn library_saves_only_when_something_changes() {
        let saved = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = saved.clone();
        let library = FeedLibrary::new(FeedLibraryState::default(), || 42, move |s| sink.lock().unwrap().push(s.encode()));
        assert!(library.subscribe(FeedSubscription::new("https://a.example/f", "A")));
        assert!(!library.subscribe(FeedSubscription::new("https://a.example/f", "A")));
        assert!(library.remember("https://a.example/1.mp3", 30, Some(600)));
        assert_eq!(library.position("https://a.example/1.mp3").map(|p| p.resume_seconds()), Some(30));
        assert_eq!(library.state().subscriptions[0].added_at_ms, 42);
        assert_eq!(saved.lock().unwrap().len(), 2);
    }

    #[test]
    fn groups_create_move_reorder_delete() {
        let s = FeedLibraryState::default().create_group("g1", "A", 10).create_group("g2", "B", 11);
        assert_eq!(s.groups["g2"].order, 1);
        let s = s.move_item("pl:X", Some("g1"), 20).move_item("rss:https://a.example/f", Some("g1"), 21);
        assert_eq!(s.group_of("pl:X"), Some("g1"));
        // 別のグループへ移すと元から外れ、両方の時刻が上がる
        let s = s.move_item("pl:X", Some("g2"), 30);
        assert_eq!(s.groups["g1"].items, ["rss:https://a.example/f"]);
        assert_eq!((s.groups["g1"].updated_at_ms, s.groups["g2"].updated_at_ms), (30, 30));
        assert_eq!(s.group_of("pl:X"), Some("g2"));
        // 外す
        assert_eq!(s.move_item("pl:X", None, 40).group_of("pl:X"), None);
        // 名前変更・並べ替え
        let s = s.rename_group("g1", "A2", 50).reorder_groups(&["g2".into(), "g1".into()], 60);
        assert_eq!(s.live_groups().iter().map(|(_, g)| g.title.as_str()).collect::<Vec<_>>(), ["B", "A2"]);
        let s = s.move_item("ar:Z", Some("g1"), 61).reorder_items("g1", &["ar:Z".into(), "rss:https://a.example/f".into()], 62);
        assert_eq!(s.groups["g1"].items, ["ar:Z", "rss:https://a.example/f"]);
        // 同じ並べ替えは時刻を変えない
        assert_eq!(s.reorder_groups(&["g2".into(), "g1".into()], 99), s);
        // 削除: 中身は外へ戻り、墓標が残る
        let s = s.delete_group("g1", 70);
        assert!(s.groups["g1"].removed && s.groups["g1"].items.is_empty());
        assert_eq!(s.group_of("ar:Z"), None);
        assert_eq!(s.live_groups().len(), 1);
        // 消えたグループへは移せない
        assert_eq!(s.move_item("ar:Z", Some("g1"), 80).group_of("ar:Z"), None);
    }

    #[test]
    fn groups_round_trip_and_sync() {
        let a = FeedLibraryState::default().create_group("g1", "A", 10).move_item("pl:X", Some("g1"), 11);
        assert_eq!(FeedLibraryState::decode(&a.encode()), Some(a.clone()));
        // 別の端末に届くと一覧に出る
        let b = FeedLibraryState::default().apply(&a.to_body(true), true);
        assert_eq!(b.group_of("pl:X"), Some("g1"));
        // 削除が伝わる
        let deleted = b.delete_group("g1", 20);
        let a2 = a.apply(&deleted.to_body(true), true);
        assert!(a2.live_groups().is_empty());
        // 古い知らせは新しい削除を覆さない
        assert!(a2.apply(&a.to_body(true), true).live_groups().is_empty());
        // グループが無いあいだは文書にも書き出さない
        assert!(!FeedLibraryState::default().encode().contains("groups"));
        assert!(FeedLibraryState::default().to_body(true).groups.is_empty());
    }

    #[test]
    fn an_item_in_two_groups_belongs_to_the_newer_one() {
        let s = FeedLibraryState::default().create_group("g1", "A", 10).create_group("g2", "B", 10);
        let mut s = s.move_item("pl:X", Some("g1"), 20);
        // 別端末が g2 へ移した（g1 からは外していない）状態を、取り込みで作る
        s.groups.get_mut("g2").unwrap().items.push("pl:X".into());
        s.groups.get_mut("g2").unwrap().updated_at_ms = 30;
        assert_eq!(s.group_of("pl:X"), Some("g2"));
    }

    #[test]
    fn group_ids_are_lowercase_uuids() {
        let id = new_group_id();
        assert_eq!(id.len(), 36);
        assert_eq!(id.as_bytes()[14], b'4');
        assert!(id.chars().all(|c| c == '-' || c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(id, new_group_id());
    }
}
