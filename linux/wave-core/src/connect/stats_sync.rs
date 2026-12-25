//! 聴取ログを、中継のグループの端末の間で合わせる（ADR-0018、設計は docs/relay-sqlite-stats-design.md。C# の StatsSync と同じ動き）。
//! 自分の記録を月ごとの塊にして、自分の塊にだけ版の CAS で書く。ほかの端末の塊は、開いて塊ごと置き換える。
//! 書き込みは 1 本ずつ。呼ぶ側は接続の処理と同じ 1 本の流れから呼ぶ（スレッドをまたがない）。
//! 中継のメッセージ（RelayMessage）には依らない。送るものは StatsRequest、届いたものは StatsReply に移して渡す。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::chain::{DeviceSigner, VerifiedChain};
use super::crypto::{self, b64};
use super::doc::{self, DocOpen, KxOpener};
use super::models::{DocKind, SealedDoc, StatsBlock, connect_json};
use crate::stats::{ListenEntry, StatsStorage, SyncRow};

/// 1 つの塊の本文の目安の大きさ（バイト）。超える月は `YYYY-MM.N` に分ける（平文の上限は 1MB）。
pub const CHUNK_BYTES: usize = 500_000;
/// 記録してから書くまで待つ（まとめ書き）。
pub const DEBOUNCE_MS: i64 = 30_000;
/// 回数の上限（rate_limited）を受けた後に、書き込みを再開するまで待つ。
pub const RETRY_MS: i64 = 61_000;
/// 1 つの月を分ける塊の数の上限（中継は N=1〜99 を受ける）。
const MAX_PARTS: usize = 100;

fn one() -> i32 {
    1
}

/// 塊の本文（暗号化する側）。month は塊のキー（`YYYY-MM[.N]`）と同じでなければ取り込まない。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatsBody {
    #[serde(default = "one")]
    pub v: i32,
    pub month: String,
    pub entries: Vec<ListenEntry>,
}

/// 中継へ送るもの（stats_get・stats_put）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatsRequest {
    Get { have: BTreeMap<String, i64> },
    Put { request_id: String, month: String, expect_version: i64, doc: Box<SealedDoc> },
}

/// 中継から届いたもの（stats・stats_ok・stats_conflict と、書き込みを断る error）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatsReply {
    Stats { blocks: Vec<StatsBlock>, done: bool, more: bool },
    Ok { request_id: String, month: String, version: i64 },
    Conflict { request_id: String, month: String, latest: Option<StatsBlock> },
    Error { request_id: Option<String>, code: String },
}

/// StatsSync が呼ぶ側に頼むこと。
pub trait StatsHost {
    fn signer(&self) -> &dyn DeviceSigner;
    fn opener(&self) -> &dyn KxOpener;
    /// 中継へ送る。送れたら true。
    fn send(&mut self, request: StatsRequest) -> bool;
    /// 検証した今の一覧（無ければ書かない・開かない）。
    fn chain(&self) -> Option<&VerifiedChain>;
    /// 中継の保存の ID（受け入れたもの。作り直しの確認待ちなら None）。
    fn store_id(&self) -> Option<&str>;
    fn epoch_ms(&self) -> i64;
    fn new_id(&mut self) -> String;
    /// ほかの端末の塊が手元に入った（統計の画面を更新する）。
    fn on_remote_changed(&mut self);
}

struct Inflight {
    request_id: String,
    key: String,
    hash: String,
    plain: Vec<u8>,
}

pub struct StatsSync {
    storage: Arc<dyn StatsStorage>,
    enabled: Box<dyn Fn() -> bool>,
    /// 覚えている塊の版（`端末ID/月キー`）。
    versions: HashMap<String, i64>,
    pending_months: HashSet<String>,
    /// 書く塊（月キー → 本文とそのハッシュ）。キーの順に 1 本ずつ書く。
    queue: BTreeMap<String, (Vec<u8>, String)>,
    /// 断られた・食い違いが続いた塊（この接続では書き直さない）。
    blocked: HashSet<String>,
    conflicts: HashMap<String, u32>,
    /// 開けなかった塊（一覧が古い）。一覧が届いたら開き直す。
    deferred: Vec<StatsBlock>,
    /// 接続して stats_get の返事を最後まで受けたか（受けるまで書かない）。
    synced: bool,
    full_scan: bool,
    inflight: Option<Inflight>,
    due_at: Option<i64>,
    retry_at: i64,
    last_problem: Option<String>,
}

impl StatsSync {
    pub fn new(storage: Arc<dyn StatsStorage>, enabled: Box<dyn Fn() -> bool>) -> Self {
        Self {
            storage,
            enabled,
            versions: HashMap::new(),
            pending_months: HashSet::new(),
            queue: BTreeMap::new(),
            blocked: HashSet::new(),
            conflicts: HashMap::new(),
            deferred: Vec::new(),
            synced: false,
            full_scan: false,
            inflight: None,
            due_at: None,
            retry_at: 0,
            last_problem: None,
        }
    }

    /// 直近に断られた・開けなかった理由（記録用。値は含めない）。
    pub fn last_problem(&self) -> Option<&str> {
        self.last_problem.as_deref()
    }

    /// 返事を待っている書き込みの requestId か。
    pub fn owns_request(&self, request_id: Option<&str>) -> bool {
        request_id.is_some() && self.inflight.as_ref().map(|i| i.request_id.as_str()) == request_id
    }

    /// つながった（welcome の後）。持っている版を添えて頼む。同期を切っているときは頼まない。
    pub fn on_connected(&mut self, host: &mut dyn StatsHost) {
        self.synced = false;
        self.inflight = None;
        let Some(sid) = host.store_id().map(String::from) else { return };
        if !(self.enabled)() {
            return;
        }
        self.versions.clear();
        let mut rows = self.storage.sync_rows();
        // 中継の保存が作り直された（storeId が違う）: 覚えていた版を捨てる（覚えた版のまま書くと食い違いが回り続ける）
        if rows.iter().any(|r| r.store_id.as_ref().is_some_and(|s| *s != sid)) {
            self.storage.forget_sync();
            rows.clear();
        }
        for r in &rows {
            self.versions.insert(format!("{}/{}", r.block_device, r.block_key), r.version);
        }
        self.blocked.clear();
        self.conflicts.clear();
        self.queue.clear();
        self.retry_at = 0;
        self.full_scan = true;
        host.send(StatsRequest::Get { have: self.have() });
    }

    pub fn on_disconnected(&mut self) {
        self.synced = false;
        self.inflight = None;
    }

    fn have(&self) -> BTreeMap<String, i64> {
        self.versions.iter().map(|(k, v)| (k.clone(), *v)).collect()
    }

    /// 一覧が新しくなった（端末の追加・取り外し）。開けずにいた塊を開き直し、自分の塊を包み直す。
    pub fn on_chain_updated(&mut self, host: &mut dyn StatsHost) {
        for block in std::mem::take(&mut self.deferred) {
            self.adopt(block, host);
        }
        self.full_scan = true;
        self.queue.clear();
        self.flush(host);
    }

    /// 手元の記録が変わった。しばらくまとめてから書く。
    pub fn notify_changed(&mut self, now_ms: i64) {
        self.due_at = Some(now_ms + DEBOUNCE_MS);
    }

    /// 時間待ちの処理（まとめ書き・断られた後の再開）。定期的に呼ぶ。
    pub fn tick(&mut self, host: &mut dyn StatsHost) {
        let now = host.epoch_ms();
        if self.due_at.is_some_and(|due| now >= due) {
            self.due_at = None;
            self.flush(host);
        } else if self.retry_at != 0 && now >= self.retry_at {
            self.retry_at = 0;
            self.flush(host);
        }
    }

    /// アプリを閉じる前など、待たずに書く。
    pub fn flush_now(&mut self, host: &mut dyn StatsHost) {
        self.due_at = None;
        self.retry_at = 0;
        self.flush(host);
    }

    pub fn on_message(&mut self, message: StatsReply, host: &mut dyn StatsHost) {
        match message {
            StatsReply::Stats { blocks, done, more } => {
                for block in blocks {
                    self.adopt(block, host);
                }
                if !self.synced && done {
                    if more {
                        host.send(StatsRequest::Get { have: self.have() });
                    } else {
                        self.synced = true;
                        self.flush(host);
                    }
                }
            }
            StatsReply::Ok { request_id, version, .. } => {
                let Some(sent) = self.take_inflight(&request_id) else { return };
                let me = host.signer().device_id().to_string();
                self.versions.insert(format!("{me}/{}", sent.key), version);
                let row = SyncRow {
                    block_device: me,
                    block_key: sent.key,
                    version,
                    content_hash: Some(sent.hash),
                    store_id: host.store_id().map(String::from),
                    members_hash: Some(members_hash(host)),
                };
                self.storage.set_sync(row);
                self.flush(host);
            }
            StatsReply::Conflict { request_id, latest, .. } => {
                let Some(sent) = self.take_inflight(&request_id) else { return };
                let me = host.signer().device_id().to_string();
                let count = self.conflicts.entry(sent.key.clone()).or_insert(0);
                *count += 1;
                if *count > 3 {
                    self.blocked.insert(sent.key);
                } else if let Some(latest) = latest {
                    self.adopt(latest, host);
                } else {
                    self.versions.insert(format!("{me}/{}", sent.key), 0);
                }
                self.flush(host);
            }
            StatsReply::Error { request_id, code } => {
                if !self.owns_request(request_id.as_deref()) {
                    return;
                }
                let Some(sent) = self.inflight.take() else { return };
                // 回数の上限は待ってやり直す。それ以外（大きすぎる・容量・形）は、この接続では書き直さない
                if code == "rate_limited" {
                    self.retry_at = host.epoch_ms() + RETRY_MS;
                    self.queue.insert(sent.key, (sent.plain, sent.hash));
                } else {
                    self.blocked.insert(sent.key);
                }
                self.last_problem = Some(code);
                self.flush(host);
            }
        }
    }

    fn take_inflight(&mut self, request_id: &str) -> Option<Inflight> {
        if self.inflight.as_ref().is_some_and(|i| i.request_id == request_id) { self.inflight.take() } else { None }
    }

    /// 中継の塊を開いて取り込む。古い版・開けない・見出しや本文が合わないものは捨てる。
    fn adopt(&mut self, block: StatsBlock, host: &mut dyn StatsHost) {
        let key = format!("{}/{}", block.device_id, block.month);
        if self.versions.get(&key).is_some_and(|known| block.version <= *known) {
            return;
        }
        let Some(chain) = host.chain() else {
            self.deferred.push(block);
            self.last_problem = Some("no_chain".into());
            return;
        };
        let (header, plaintext) = match doc::open(&block.doc, chain, host.opener()) {
            DocOpen::Ok { header, plaintext, .. } => (header, plaintext),
            DocOpen::NeedChain { .. } => {
                self.deferred.push(block);
                self.last_problem = Some("need_chain".into());
                return;
            }
            DocOpen::Fork => {
                self.last_problem = Some("fork".into());
                return;
            }
            DocOpen::Rejected(reason) => {
                self.last_problem = Some(reason.into());
                return;
            }
        };
        // 中継が付ける deviceId・month・version は署名されていないので、署名された見出しと本文で確かめる
        if header.kind != DocKind::Stats || header.writer_id != block.device_id || header.version != block.version {
            self.last_problem = Some("header".into());
            return;
        }
        let Some(body) = connect_json::decode_utf8::<StatsBody>(&plaintext).filter(|b| b.v == 1 && b.month == block.month) else {
            self.last_problem = Some("body".into());
            return;
        };
        let entries: Vec<ListenEntry> = body.entries.into_iter().filter(|e| !e.id.is_empty()).collect();
        let store_id = host.store_id().map(String::from);
        self.versions.insert(key, block.version);
        if block.device_id == host.signer().device_id() {
            // 自分の塊が中継にあった（端末のデータを失った後・別の書き手に追い越された）: 手元に無い記録を足してから、合わせて書き直す
            self.storage.merge_own(&entries);
            self.storage.set_sync(SyncRow {
                block_device: block.device_id,
                block_key: block.month,
                version: block.version,
                content_hash: Some(hash(&plaintext)),
                store_id,
                members_hash: None,
            });
            self.full_scan = true;
            self.queue.clear();
        } else {
            self.storage.replace_remote(&block.device_id, &block.month, &entries);
            self.storage.set_sync(SyncRow { block_device: block.device_id, block_key: block.month, version: block.version, content_hash: None, store_id, members_hash: None });
        }
        host.on_remote_changed();
    }

    /// 書く必要のある塊（キー → 本文）を集める。
    fn collect(&mut self, host: &dyn StatsHost) {
        self.pending_months.extend(self.storage.take_changed_months());
        let me = host.signer().device_id();
        let rows: HashMap<String, SyncRow> = self.storage.sync_rows().into_iter().filter(|r| r.block_device == me).map(|r| (r.block_key.clone(), r)).collect();
        if self.full_scan {
            self.full_scan = false;
            self.pending_months.extend(self.storage.own_months());
            self.pending_months.extend(rows.keys().map(|k| month_of_key(k).to_string()));
        }
        if self.pending_months.is_empty() {
            return;
        }
        let members = members_hash(host);
        for month in std::mem::take(&mut self.pending_months) {
            let chunks = chunk(self.storage.own_entries(&month));
            let mut live = HashSet::new();
            for (part, entries) in chunks.into_iter().enumerate().take(MAX_PARTS) {
                let key = key_of(&month, part);
                live.insert(key.clone());
                let plain = connect_json::encode_to_utf8(&StatsBody { v: 1, month: key.clone(), entries });
                let h = hash(&plain);
                if rows.get(&key).is_some_and(|r| r.content_hash.as_deref() == Some(h.as_str()) && r.members_hash.as_deref() == Some(members.as_str())) {
                    continue;
                }
                self.queue.insert(key, (plain, h));
            }
            // 前は書いたが今は空になった塊（消した・入れ替えた）は、空の塊で書き直す（ほかの端末も消える）
            for (key, row) in &rows {
                if month_of_key(key) != month || live.contains(key) {
                    continue;
                }
                let plain = connect_json::encode_to_utf8(&StatsBody { v: 1, month: key.clone(), entries: vec![] });
                let h = hash(&plain);
                if row.content_hash.as_deref() == Some(h.as_str()) && row.members_hash.as_deref() == Some(members.as_str()) {
                    continue;
                }
                self.queue.insert(key.clone(), (plain, h));
            }
        }
    }

    /// 手元に中継より新しいものがあれば、次の 1 本を書く。
    pub fn flush(&mut self, host: &mut dyn StatsHost) {
        if !(self.enabled)() || !self.synced || self.inflight.is_some() || host.store_id().is_none() {
            return;
        }
        if self.retry_at > host.epoch_ms() {
            return;
        }
        let me = host.signer().device_id().to_string();
        if !host.chain().is_some_and(|c| c.members().contains_key(&me)) {
            return;
        }
        self.collect(host);
        let Some(key) = self.queue.keys().find(|k| !self.blocked.contains(*k)).cloned() else { return };
        let (plain, h) = self.queue[&key].clone();
        let version = self.versions.get(&format!("{me}/{key}")).copied().unwrap_or(0);
        let epoch = host.epoch_ms();
        let sealed = host.chain().and_then(|chain| doc::seal(host.signer(), chain, DocKind::Stats, version + 1, None, epoch, &plain, None).ok());
        let Some(sealed) = sealed else {
            // 封じられない（大きすぎる）塊は、この接続では書き直さない
            self.queue.remove(&key);
            self.blocked.insert(key);
            self.last_problem = Some("seal".into());
            return;
        };
        let request_id = host.new_id();
        if host.send(StatsRequest::Put { request_id: request_id.clone(), month: key.clone(), expect_version: version, doc: Box::new(sealed) }) {
            self.queue.remove(&key);
            self.inflight = Some(Inflight { request_id, key, hash: h, plain });
        }
    }
}

fn members_hash(host: &dyn StatsHost) -> String {
    let mut ids: Vec<&str> = host.chain().map(|c| c.members().keys().map(String::as_str).collect()).unwrap_or_default();
    ids.sort_unstable();
    hash(ids.join(",").as_bytes())
}

fn hash(bytes: &[u8]) -> String {
    b64::encode(&crypto::sha256(&[bytes]))
}

fn month_of_key(key: &str) -> &str {
    key.split_once('.').map_or(key, |(month, _)| month)
}

fn key_of(month: &str, part: usize) -> String {
    if part == 0 { month.to_string() } else { format!("{month}.{part}") }
}

/// 1 つの月の記録を、本文が大きくなりすぎない塊に分ける。
pub fn chunk(entries: Vec<ListenEntry>) -> Vec<Vec<ListenEntry>> {
    let mut chunks = Vec::new();
    let mut current: Vec<ListenEntry> = Vec::new();
    let mut bytes = 0usize;
    for e in entries {
        let chars = |s: &str| s.chars().count();
        let size = 160 + 3 * (chars(&e.id) + chars(&e.video_id) + chars(&e.title) + chars(&e.artist) + e.album.as_deref().map_or(0, chars) + chars(&e.device_id) + chars(&e.source));
        if !current.is_empty() && bytes + size > CHUNK_BYTES {
            chunks.push(std::mem::take(&mut current));
            bytes = 0;
        }
        current.push(e);
        bytes += size;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    use super::super::chain::{self, DeviceIdentity};
    use super::super::models::Role;
    use super::super::test_support::{TestDevice, verified};
    use super::*;
    use crate::stats::{MemoryStatsStorage, SOURCE_YOUTUBE_MUSIC, month_of};

    /// 版の CAS だけをする中継（stats のところだけ）。
    struct Relay {
        store_id: String,
        blocks: BTreeMap<(String, String), StatsBlock>,
        inboxes: Vec<VecDeque<StatsReply>>,
        subscribed: Vec<bool>,
        ids: Vec<String>,
        rate_limit_next: bool,
        puts: usize,
    }

    impl Relay {
        fn handle(&mut self, from: usize, request: StatsRequest) {
            match request {
                StatsRequest::Get { have } => {
                    self.subscribed[from] = true;
                    let blocks: Vec<StatsBlock> =
                        self.blocks.iter().filter(|((d, m), b)| have.get(&format!("{d}/{m}")) != Some(&b.version)).map(|(_, b)| b.clone()).collect();
                    self.inboxes[from].push_back(StatsReply::Stats { blocks, done: true, more: false });
                }
                StatsRequest::Put { request_id, month, expect_version, doc } => {
                    self.puts += 1;
                    if self.rate_limit_next {
                        self.rate_limit_next = false;
                        self.inboxes[from].push_back(StatsReply::Error { request_id: Some(request_id), code: "rate_limited".into() });
                        return;
                    }
                    let me = self.ids[from].clone();
                    assert_eq!(me, doc.header.writer_id, "書けるのは自分の塊だけ");
                    let key = (me.clone(), month.clone());
                    let current = self.blocks.get(&key).map_or(0, |b| b.version);
                    if current != expect_version {
                        let latest = self.blocks.get(&key).cloned();
                        self.inboxes[from].push_back(StatsReply::Conflict { request_id, month, latest });
                        return;
                    }
                    let block = StatsBlock { device_id: me, month: month.clone(), version: current + 1, doc: *doc, received_at_server_ms: 1 };
                    self.blocks.insert(key, block.clone());
                    self.inboxes[from].push_back(StatsReply::Ok { request_id, month, version: current + 1 });
                    for i in 0..self.inboxes.len() {
                        if i != from && self.subscribed[i] {
                            self.inboxes[i].push_back(StatsReply::Stats { blocks: vec![block.clone()], done: true, more: false });
                        }
                    }
                }
            }
        }
    }

    struct Host {
        index: usize,
        device: TestDevice,
        chain: VerifiedChain,
        relay: Rc<RefCell<Relay>>,
        now: Rc<Cell<i64>>,
        /// この端末が見ている中継の保存の ID。
        store_id: String,
        outbox: Vec<StatsRequest>,
        remote_changes: usize,
        ids: usize,
    }

    impl StatsHost for Host {
        fn signer(&self) -> &dyn DeviceSigner {
            &self.device
        }
        fn opener(&self) -> &dyn KxOpener {
            &self.device
        }
        fn send(&mut self, request: StatsRequest) -> bool {
            self.outbox.push(request);
            true
        }
        fn chain(&self) -> Option<&VerifiedChain> {
            Some(&self.chain)
        }
        fn store_id(&self) -> Option<&str> {
            Some(&self.store_id)
        }
        fn epoch_ms(&self) -> i64 {
            self.now.get()
        }
        fn new_id(&mut self) -> String {
            self.ids += 1;
            format!("req-{}-{}", self.index, self.ids)
        }
        fn on_remote_changed(&mut self) {
            self.remote_changes += 1;
        }
    }

    fn run(syncs: &mut [StatsSync], hosts: &mut [Host]) {
        loop {
            let mut moved = false;
            for i in 0..hosts.len() {
                for request in std::mem::take(&mut hosts[i].outbox) {
                    hosts[i].relay.borrow_mut().handle(i, request);
                    moved = true;
                }
                let reply = hosts[i].relay.borrow_mut().inboxes[i].pop_front();
                if let Some(reply) = reply {
                    syncs[i].on_message(reply, &mut hosts[i]);
                    moved = true;
                }
            }
            if !moved {
                return;
            }
        }
    }

    fn entry(id: &str, at: i64) -> ListenEntry {
        ListenEntry {
            id: id.into(),
            device_id: "dev".into(),
            video_id: format!("vid-{id}"),
            title: "曲".into(),
            artist: "アーティスト".into(),
            album: Some("アルバム".into()),
            duration_seconds: Some(200),
            played_at_ms: at,
            listened_seconds: 120,
            source: SOURCE_YOUTUBE_MUSIC.into(),
        }
    }

    const T0: i64 = 1_760_000_000_000; // 2025-10

    struct World {
        syncs: Vec<StatsSync>,
        hosts: Vec<Host>,
        storages: Vec<Arc<MemoryStatsStorage>>,
        relay: Rc<RefCell<Relay>>,
        now: Rc<Cell<i64>>,
    }

    impl World {
        fn new() -> Self {
            let a = TestDevice::new(Role::Player);
            let b = TestDevice::new(Role::Player);
            let genesis = chain::genesis(&a, &a.keys).unwrap();
            let add = chain::add(&a, &verified(std::slice::from_ref(&genesis)), &b.keys);
            let chain = verified(&[genesis, add]);
            let ids = vec![a.device_id().to_string(), b.device_id().to_string()];
            let relay = Rc::new(RefCell::new(Relay {
                store_id: "store-1".into(),
                blocks: BTreeMap::new(),
                inboxes: vec![VecDeque::new(), VecDeque::new()],
                subscribed: vec![false, false],
                ids,
                rate_limit_next: false,
                puts: 0,
            }));
            let now = Rc::new(Cell::new(T0));
            let host = |index, device| Host {
                index,
                device,
                chain: chain.clone(),
                relay: relay.clone(),
                now: now.clone(),
                store_id: "store-1".into(),
                outbox: vec![],
                remote_changes: 0,
                ids: 0,
            };
            let hosts = vec![host(0, a), host(1, b)];
            let storages = vec![Arc::new(MemoryStatsStorage::new()), Arc::new(MemoryStatsStorage::new())];
            let syncs = storages.iter().map(|s| StatsSync::new(s.clone(), Box::new(|| true))).collect();
            let mut world = Self { syncs, hosts, storages, relay, now };
            for i in 0..2 {
                world.syncs[i].on_connected(&mut world.hosts[i]);
            }
            world.run();
            world
        }

        fn run(&mut self) {
            run(&mut self.syncs, &mut self.hosts);
        }

        /// まとめ書きの待ちを過ぎて、書く。
        fn sync(&mut self, i: usize) {
            self.syncs[i].notify_changed(self.now.get());
            self.now.set(self.now.get() + DEBOUNCE_MS + 1_000);
            self.syncs[i].tick(&mut self.hosts[i]);
            self.run();
        }

        fn ids(&self, i: usize) -> Vec<String> {
            self.storages[i].entries().into_iter().map(|e| e.id).collect()
        }

        fn version(&self, i: usize, month: &str) -> i64 {
            let device = self.hosts[i].device.device_id().to_string();
            self.relay.borrow().blocks.get(&(device, month.to_string())).map_or(0, |b| b.version)
        }
    }

    #[test]
    fn records_reach_the_other_device_and_deletions_follow() {
        let mut w = World::new();
        w.storages[0].add(&[entry("a1", T0), entry("a2", T0 + 1)]);
        // まとめ書きの前には書かない
        w.syncs[0].notify_changed(w.now.get());
        w.syncs[0].tick(&mut w.hosts[0]);
        w.run();
        assert!(w.ids(1).is_empty());
        w.sync(0);
        assert_eq!(vec!["a1", "a2"], w.ids(1));
        assert!(w.hosts[1].remote_changes > 0);
        // 手元で消した行は、ほかの端末からも消える（塊ごと置き換える）
        w.storages[0].remove(&["a1"]);
        w.sync(0);
        assert_eq!(vec!["a2"], w.ids(1));
        // 全消去: 空の塊で版を進める
        let version = w.version(0, "2025-10");
        w.storages[0].clear();
        w.sync(0);
        assert!(w.ids(1).is_empty());
        assert_eq!(version + 1, w.version(0, "2025-10"));
        // 変わっていなければ書き直さない
        let puts = w.relay.borrow().puts;
        w.sync(0);
        assert_eq!(puts, w.relay.borrow().puts);
    }

    #[test]
    fn each_device_writes_only_its_own_blocks_and_both_see_both() {
        let mut w = World::new();
        w.storages[0].add(&[entry("a1", T0)]);
        w.storages[1].add(&[entry("b1", T0 + 5)]);
        w.syncs[0].notify_changed(w.now.get());
        w.syncs[1].notify_changed(w.now.get());
        w.now.set(w.now.get() + DEBOUNCE_MS + 1);
        w.syncs[0].tick(&mut w.hosts[0]);
        w.syncs[1].tick(&mut w.hosts[1]);
        w.run();
        assert_eq!(vec!["a1", "b1"], w.ids(0));
        assert_eq!(vec!["a1", "b1"], w.ids(1));
        // 自分の記録は自分の塊にだけある（相手の塊を自分の記録に混ぜない）
        assert_eq!(1, w.storages[0].own_all().len());
    }

    #[test]
    fn an_offline_device_catches_up_on_connect() {
        let mut w = World::new();
        w.syncs[1].on_disconnected();
        w.relay.borrow_mut().subscribed[1] = false;
        w.storages[0].add(&[entry("a1", T0)]);
        w.sync(0);
        assert!(w.ids(1).is_empty());
        w.syncs[1].on_connected(&mut w.hosts[1]);
        w.run();
        assert_eq!(vec!["a1"], w.ids(1));
        // 版を覚えているので、2 回目の接続は同じ塊を取り直さない
        let have = w.syncs[1].have();
        assert_eq!(1, have.len());
    }

    #[test]
    fn a_lost_local_store_is_restored_from_the_relay_before_writing() {
        let mut w = World::new();
        w.storages[0].add(&[entry("a1", T0), entry("a2", T0 + 1)]);
        w.sync(0);
        let version = w.version(0, "2025-10");
        // 端末のデータを失った（新しい空の保存）。中継の履歴を上書きしない
        w.syncs[0].on_disconnected();
        let fresh = Arc::new(MemoryStatsStorage::new());
        fresh.add(&[entry("a3", T0 + 2)]);
        w.syncs[0] = StatsSync::new(fresh.clone(), Box::new(|| true));
        w.syncs[0].on_connected(&mut w.hosts[0]);
        w.run();
        let own: Vec<String> = fresh.own_all().into_iter().map(|e| e.id).collect();
        assert!(own.contains(&"a1".to_string()) && own.contains(&"a2".to_string()) && own.contains(&"a3".to_string()));
        assert!(w.version(0, "2025-10") > version);
        assert_eq!(vec!["a1", "a2", "a3"], w.ids(1));
    }

    #[test]
    fn a_conflict_is_opened_merged_and_rewritten() {
        let mut w = World::new();
        w.storages[0].add(&[entry("a1", T0)]);
        w.sync(0);
        // 同じ端末の別の書き手（別のプロセス）が先に書いた: 中継の版が手元の記憶より進む
        let device = w.hosts[0].device.device_id().to_string();
        let plain = connect_json::encode_to_utf8(&StatsBody { v: 1, month: "2025-10".into(), entries: vec![entry("a1", T0), entry("a9", T0 + 9)] });
        let doc = doc::seal(&w.hosts[0].device, &w.hosts[0].chain, DocKind::Stats, 2, None, 1, &plain, None).unwrap();
        w.relay.borrow_mut().blocks.insert((device, "2025-10".into()), StatsBlock { device_id: w.hosts[0].device.device_id().into(), month: "2025-10".into(), version: 2, doc, received_at_server_ms: 1 });
        w.storages[0].add(&[entry("a2", T0 + 1)]);
        w.sync(0);
        assert_eq!(3, w.version(0, "2025-10"));
        assert_eq!(vec!["a1", "a2", "a9"], w.ids(1));
        assert_eq!(vec!["a1", "a2", "a9"], w.storages[0].own_all().into_iter().map(|e| e.id).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>());
    }

    #[test]
    fn a_rate_limited_write_is_retried_after_a_while() {
        let mut w = World::new();
        w.relay.borrow_mut().rate_limit_next = true;
        w.storages[0].add(&[entry("a1", T0)]);
        w.sync(0);
        assert!(w.ids(1).is_empty());
        assert_eq!(Some("rate_limited"), w.syncs[0].last_problem());
        // 待つ間は書かない
        w.now.set(w.now.get() + 30_000);
        w.syncs[0].tick(&mut w.hosts[0]);
        w.run();
        assert!(w.ids(1).is_empty());
        w.now.set(w.now.get() + 32_000);
        w.syncs[0].tick(&mut w.hosts[0]);
        w.run();
        assert_eq!(vec!["a1"], w.ids(1));
    }

    #[test]
    fn other_refusals_stop_that_block_for_this_connection() {
        let mut w = World::new();
        w.storages[0].add(&[entry("a1", T0)]);
        w.syncs[0].notify_changed(w.now.get());
        w.now.set(w.now.get() + DEBOUNCE_MS + 1);
        w.syncs[0].tick(&mut w.hosts[0]);
        let StatsRequest::Put { request_id, .. } = w.hosts[0].outbox.remove(0) else { panic!("put") };
        w.syncs[0].on_message(StatsReply::Error { request_id: Some(request_id), code: "too_large".into() }, &mut w.hosts[0]);
        w.run();
        assert!(w.hosts[0].outbox.is_empty());
        assert_eq!(0, w.version(0, "2025-10"));
        assert_eq!(Some("too_large"), w.syncs[0].last_problem());
    }

    #[test]
    fn a_new_store_id_makes_the_device_forget_versions() {
        let mut w = World::new();
        w.storages[0].add(&[entry("a1", T0)]);
        w.sync(0);
        assert_eq!(1, w.version(0, "2025-10"));
        // 中継の保存が作り直された（空・新しい ID）。覚えた版 1 のまま書けば食い違いが回る
        w.relay.borrow_mut().blocks.clear();
        w.relay.borrow_mut().store_id = "store-2".into();
        w.syncs[0].on_disconnected();
        w.relay.borrow_mut().subscribed[0] = false;
        w.hosts[0].store_id = "store-2".into();
        w.syncs[0].on_connected(&mut w.hosts[0]);
        w.run();
        assert_eq!(1, w.version(0, "2025-10"));
        assert!(w.storages[0].sync_rows().iter().all(|r| r.store_id.as_deref() == Some("store-2")));
        assert_eq!(vec!["a1"], w.ids(0));
    }

    #[test]
    fn nothing_is_requested_or_written_when_sync_is_off() {
        let mut w = World::new();
        let off = Rc::new(Cell::new(false));
        let flag = off.clone();
        w.syncs[0] = StatsSync::new(w.storages[0].clone(), Box::new(move || flag.get()));
        w.hosts[0].outbox.clear();
        w.syncs[0].on_connected(&mut w.hosts[0]);
        assert!(w.hosts[0].outbox.is_empty());
        w.storages[0].add(&[entry("a1", T0)]);
        w.sync(0);
        assert_eq!(0, w.relay.borrow().puts);
        // 入れると、つなぎ直して頼む
        off.set(true);
        w.syncs[0].on_connected(&mut w.hosts[0]);
        w.run();
        w.syncs[0].notify_changed(w.now.get());
        w.syncs[0].flush_now(&mut w.hosts[0]);
        w.run();
        assert_eq!(vec!["a1"], w.ids(1));
    }

    #[test]
    fn flush_before_exit_writes_without_waiting_and_notifies_the_other_device() {
        let mut w = World::new();
        w.storages[0].add(&[entry("a1", T0)]);
        w.syncs[0].notify_changed(w.now.get());
        w.run();
        assert_eq!(0, w.relay.borrow().puts, "まとめ書きの待ちの間は書かない");
        let before = w.hosts[1].remote_changes;
        w.syncs[0].flush_now(&mut w.hosts[0]);
        w.run();
        assert_eq!(1, w.relay.borrow().puts);
        assert_eq!(vec!["a1"], w.ids(1));
        assert!(w.hosts[1].remote_changes > before, "ほかの端末の塊が届いたら画面へ知らせる");
    }

    #[test]
    fn a_block_whose_declared_month_or_writer_differs_is_not_adopted() {
        let mut w = World::new();
        w.storages[0].add(&[entry("a1", T0)]);
        w.sync(0);
        let real = w.relay.borrow().blocks.values().next().cloned().unwrap();
        w.storages[1].replace_remote("x", "y", &[]);
        let before = w.storages[1].sync_rows().len();
        // 中継が月を入れ替えて配っても、本文の month と合わないので取り込まない
        let swapped = StatsBlock { month: "1999-01".into(), ..real.clone() };
        w.syncs[1].on_message(StatsReply::Stats { blocks: vec![swapped], done: true, more: false }, &mut w.hosts[1]);
        assert_eq!(Some("body"), w.syncs[1].last_problem());
        // 書き手を入れ替えても取り込まない
        let forged = StatsBlock { device_id: w.hosts[1].device.device_id().into(), version: 99, ..real.clone() };
        w.syncs[1].on_message(StatsReply::Stats { blocks: vec![forged], done: true, more: false }, &mut w.hosts[1]);
        assert_eq!(Some("header"), w.syncs[1].last_problem());
        // 版を偽っても取り込まない
        let old = StatsBlock { version: real.version + 5, ..real };
        w.syncs[1].on_message(StatsReply::Stats { blocks: vec![old], done: true, more: false }, &mut w.hosts[1]);
        assert_eq!(Some("header"), w.syncs[1].last_problem());
        assert!(w.storages[1].sync_rows().iter().all(|r| r.block_key != "1999-01"));
        let _ = before;
    }

    #[test]
    fn a_stale_version_from_the_relay_is_ignored() {
        let mut w = World::new();
        w.storages[0].add(&[entry("a1", T0)]);
        w.sync(0);
        let v1 = w.relay.borrow().blocks.values().next().cloned().unwrap();
        w.storages[0].add(&[entry("a2", T0 + 1)]);
        w.sync(0);
        assert_eq!(vec!["a1", "a2"], w.ids(1));
        // 中継が古い版を返しても、覚えている版より古いので置き換えない
        w.syncs[1].on_message(StatsReply::Stats { blocks: vec![v1], done: true, more: false }, &mut w.hosts[1]);
        assert_eq!(vec!["a1", "a2"], w.ids(1));
    }

    #[test]
    fn a_truncated_reply_asks_again_with_updated_versions() {
        let mut w = World::new();
        w.syncs[1].on_disconnected();
        w.storages[0].add(&[entry("a1", T0)]);
        w.sync(0);
        w.relay.borrow_mut().subscribed[1] = false;
        // 何も覚えていない端末として、つなぎ直す
        w.syncs[1] = StatsSync::new(Arc::new(MemoryStatsStorage::new()), Box::new(|| true));
        w.syncs[1].on_connected(&mut w.hosts[1]);
        let StatsRequest::Get { have } = w.hosts[1].outbox.remove(0) else { panic!("get") };
        assert!(have.is_empty());
        let block = w.relay.borrow().blocks.values().next().cloned().unwrap();
        w.syncs[1].on_message(StatsReply::Stats { blocks: vec![block], done: true, more: true }, &mut w.hosts[1]);
        let Some(StatsRequest::Get { have }) = w.hosts[1].outbox.pop() else { panic!("もう一度 get") };
        assert_eq!(1, have.len());
    }

    #[test]
    fn large_months_are_split_into_chunks_that_fit() {
        let entries: Vec<ListenEntry> = (0..4000)
            .map(|i| {
                let mut e = entry(&format!("id{i}"), T0 + i);
                e.title = "あ".repeat(200);
                e
            })
            .collect();
        let total = entries.len();
        let chunks = chunk(entries);
        assert!(chunks.len() > 1);
        assert_eq!(total, chunks.iter().map(Vec::len).sum::<usize>());
        for (i, c) in chunks.iter().enumerate() {
            let body = StatsBody { v: 1, month: key_of("2025-10", i), entries: c.clone() };
            assert!(connect_json::encode_to_utf8(&body).len() < doc::MAX_PLAINTEXT);
        }
        assert_eq!("2025-10.2", key_of("2025-10", 2));
        assert_eq!("2025-10", month_of_key("2025-10.2"));
        assert_eq!("2025-10", month_of(T0));
    }
}
