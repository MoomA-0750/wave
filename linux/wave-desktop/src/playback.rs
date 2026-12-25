//! 再生の流れ（主スレッド）: キュー・今の曲・次と前・曲の終わりで次へ・キューの終わりでラジオを継ぎ足す。
//! 一覧を流し終えるときは、最後の曲から始まるラジオにつなぐ（Mac の PlayerService・Android の QueueSession と同じ。決定 E4）。
//! 画面は on_change に登録して、変わるたびに描き直す。
//! キューの曲には項目の ID を振る（端末の連携で、ほかの端末と同じ曲を指すのに使う）。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use wave_core::music::models::Song;
use wave_core::music::repository::MusicRepository;

use crate::player::Player;
use crate::runtime;

/// 前の曲のボタンで、曲の頭へ戻すか前の曲へ行くかの境（これより進んでいれば頭へ戻す）。
const RESTART_THRESHOLD_MS: u64 = 3000;
use wave_core::music::queue_radio;

/// キューの曲がどこから来たか（ほかの端末と同じ区別）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// 選んだ一覧・アルバムの曲。
    Source,
    /// ラジオで継ぎ足した曲。
    Suggestion,
    /// 「次に再生」「キューに追加」で足した曲。
    UserAdded,
}

#[derive(Clone, Debug)]
pub struct QueueItem {
    pub song: Song,
    pub item_id: String,
    pub origin: Origin,
}

impl QueueItem {
    pub fn new(song: Song, origin: Origin) -> Self {
        Self { song, item_id: new_item_id(), origin }
    }
}

/// 項目の ID（UUID v4 の形）。
pub fn new_item_id() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the OS random source");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// 手元の操作のうち、ほかの端末を操作している間は、その端末への命令にするもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Toggle,
    Next,
    Previous,
}

/// 繰り返し（ほかの端末と同じ3つ）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    /// キュー全体を繰り返す（最後の曲の次は最初の曲）。
    All,
    /// 今の曲を繰り返す（曲の終わりで同じ曲を頭から）。
    One,
}

/// 本人が手元で再生を始めた・止めたことの知らせ（端末の連携が、グループの再生を引き受けるのに使う）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserAction {
    /// 曲を選んだ（キューを置き換えた・飛んだ）。
    Selected,
    /// 再生ボタンで再開した。
    Resumed,
    Paused,
}

/// ラジオ・一覧の出どころ（ほかの端末に渡すキューに入れる）。
#[derive(Clone, Debug, Default)]
pub struct QueueSource {
    /// 一覧（プレイリスト・アルバム）の ID。
    pub playlist_id: Option<String>,
    /// ラジオを続けているか（続けていれば最初の曲が種）。
    pub radio: bool,
    pub radio_playlist_id: Option<String>,
    pub continuation: Option<String>,
}

type UserListeners = RefCell<Vec<Box<dyn Fn(UserAction)>>>;
type Interceptor = Box<dyn Fn(Transport) -> bool>;
/// 曲と「次に再生」か。true を返したら手元のキューには入れない。
type QueueInterceptor = Box<dyn Fn(&Song, bool) -> bool>;

pub struct Playback {
    player: Player,
    repo: MusicRepository,
    queue: RefCell<Vec<QueueItem>>,
    index: Cell<Option<usize>>,
    /// ラジオの続き（RDAMVM の流れ）。無ければ最初の曲から始める。
    radio: RefCell<Option<(Option<String>, Option<String>)>>,
    /// 選んだ一覧の ID（ほかの端末に渡す出どころ）。
    source_id: RefCell<Option<String>>,
    refilling: Cell<bool>,
    /// 長い一覧を最初のページから鳴らし始め、残りをまだ読んでいる（読み終えるまでラジオへ切り替えない）。
    rest_pending: Cell<bool>,
    /// 「次に流れる曲」を消して流れを止めた（ラジオへ切り替えず、継ぎ足さない）。
    flow_stopped: Cell<bool>,
    /// 最後の曲を流し終えて止まっている（ラジオの曲が足せたら、そのまま続きを鳴らす）。
    ended_at_last: Cell<bool>,
    repeat: Cell<Repeat>,
    /// シャッフルを入れる前の並び（項目の ID）。シャッフル中だけ持つ。
    unshuffled: RefCell<Option<Vec<String>>>,
    /// 前回のキューを戻して、まだ読み込んでいない（再生を押したら、この位置から読み込んで鳴らす）。
    restored_position: Cell<Option<u64>>,
    /// 本人がこの PC でシークした（ほかの端末を映し始めるまで）。立っている間は、グループの最新に合わせる（stage）が位置・キューを上書きしない。
    user_seeked: Cell<bool>,
    /// 曲を頼んだ回数。読み込みの途中で別の曲が頼まれたら、古い方の結果は捨てる。
    request: Cell<u64>,
    listeners: RefCell<Vec<Box<dyn Fn()>>>,
    /// 部品がある間だけ呼ぶもの（曲の行の「今の曲」の印など、数が多く入れ替わるもの）。false を返したものは外す。
    watchers: RefCell<Vec<Box<dyn Fn() -> bool>>>,
    user_listeners: UserListeners,
    /// ほかの端末を操作している間に、手元の再生・次・前を横取りする（true を返したら手元では何もしない）。
    interceptor: RefCell<Option<Interceptor>>,
    /// ほかの端末を操作している間に、「次に再生」「キューに追加」をその端末のキューへの追加にする。
    queue_interceptor: RefCell<Option<QueueInterceptor>>,
    _watch: RefCell<Option<gst::bus::BusWatchGuard>>,
    /// 続けて鳴らせなかった曲の数（3曲で止める）。
    failures: Cell<u32>,
    /// 解き直しても音の取得を拒まれた曲（2分は飛ばす）。
    rejected: RefCell<wave_core::stream::rejected::RejectedSongs>,
    /// 本人に知らせる文（画面の下の短い知らせ）。
    notices: RefCell<Vec<Box<dyn Fn(&str)>>>,
    /// 通信できないか（OS が外へ出られると確かめていない）。無ければ通信できるとみなす。
    offline_check: RefCell<Option<Box<dyn Fn() -> bool>>>,
}

/// 続けて鳴らせなかったら止める曲の数（Windows・Android と同じ）。
const MAX_CONSECUTIVE_FAILURES: u32 = 3;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl Playback {
    pub fn new(player: Player, repo: MusicRepository) -> Rc<Self> {
        let playback = Rc::new(Self {
            player,
            repo,
            queue: RefCell::default(),
            index: Cell::default(),
            radio: RefCell::default(),
            source_id: RefCell::default(),
            refilling: Cell::default(),
            rest_pending: Cell::default(),
            flow_stopped: Cell::default(),
            ended_at_last: Cell::default(),
            repeat: Cell::default(),
            unshuffled: RefCell::default(),
            restored_position: Cell::default(),
            user_seeked: Cell::default(),
            request: Cell::default(),
            listeners: RefCell::default(),
            watchers: RefCell::default(),
            user_listeners: RefCell::default(),
            interceptor: RefCell::default(),
            queue_interceptor: RefCell::default(),
            _watch: RefCell::default(),
            failures: Cell::default(),
            rejected: RefCell::default(),
            notices: RefCell::default(),
            offline_check: RefCell::default(),
        });
        let weak = Rc::downgrade(&playback);
        let watch = playback.player.watch(move |failed| {
            if let Some(playback) = weak.upgrade() {
                if failed {
                    eprintln!("song failed, skipping");
                    playback.skip_failed(None);
                    return;
                }
                // 最後まで鳴った: 続けての失敗を数え直す
                playback.failures.set(0);
                // 1曲の繰り返しは、曲の終わりで同じ曲を頭から
                match (playback.repeat.get(), playback.index.get()) {
                    (Repeat::One, Some(i)) => playback.start_at(i, 0, true),
                    _ => playback.advance(),
                }
            }
        });
        *playback._watch.borrow_mut() = Some(watch);
        // 先に取るのに失敗した次の曲を、鳴っている間に時々もう一度試す（試す間と回数は Player::warm が決める）
        let weak = Rc::downgrade(&playback);
        glib::timeout_add_seconds_local(5, move || {
            let Some(playback) = weak.upgrade() else { return glib::ControlFlow::Break };
            if playback.player.is_playing() {
                playback.warm_next();
                playback.learn_duration();
            }
            glib::ControlFlow::Continue
        });
        playback
    }

    /// 曲の長さが分からないまま（YouTube の Podcast のエピソードなど）鳴らしていて、再生部品が長さを知ったら、キューの項目に覚える。
    /// 覚えないと、ほかの端末がこの再生を映すとき長さが 0 のままで、シークバーが動かない（項目の ID・出どころは保つ）。
    fn learn_duration(&self) {
        if self.restored_position.get().is_some() || self.player.is_loading() {
            return;
        }
        let Some(ms) = self.player.duration_ms().filter(|d| *d >= 1000) else { return };
        let learned = {
            let mut queue = self.queue.borrow_mut();
            let Some(item) = self.index.get().and_then(|i| queue.get_mut(i)) else { return };
            if item.song.is_live || item.song.duration_seconds.is_some() {
                return;
            }
            item.song.duration_seconds = Some(((ms + 500) / 1000) as u32);
            true
        };
        if learned {
            self.changed();
        }
    }

    pub fn player(&self) -> &Player {
        &self.player
    }

    pub fn on_change(&self, listener: impl Fn() + 'static) {
        self.listeners.borrow_mut().push(Box::new(listener));
    }

    /// widget がある間だけ、変わったら f を呼ぶ（曲の行の印・ページの再生ボタンなど）。
    pub fn watch<W: glib::prelude::ObjectType>(&self, widget: &W, f: impl Fn(&W) + 'static) {
        let weak = glib::object::WeakRef::new();
        weak.set(Some(widget));
        f(widget);
        self.watchers.borrow_mut().push(Box::new(move || match weak.upgrade() {
            Some(widget) => {
                f(&widget);
                true
            }
            None => false,
        }));
    }

    /// 本人の手元の操作（曲を選んだ・再開した・止めた）を聞く。
    pub fn on_user(&self, listener: impl Fn(UserAction) + 'static) {
        self.user_listeners.borrow_mut().push(Box::new(listener));
    }

    pub fn set_interceptor(&self, interceptor: Option<Interceptor>) {
        *self.interceptor.borrow_mut() = interceptor;
    }

    pub fn set_queue_interceptor(&self, interceptor: Option<QueueInterceptor>) {
        *self.queue_interceptor.borrow_mut() = interceptor;
    }

    fn queue_intercepted(&self, song: &Song, next: bool) -> bool {
        self.queue_interceptor.borrow().as_ref().is_some_and(|f| f(song, next))
    }

    fn intercepted(&self, transport: Transport) -> bool {
        self.interceptor.borrow().as_ref().is_some_and(|f| f(transport))
    }

    /// 本人に知らせる文を受け取る（画面の下の短い知らせに出す）。
    pub fn on_notice(&self, listener: impl Fn(&str) + 'static) {
        self.notices.borrow_mut().push(Box::new(listener));
    }

    fn notice(&self, text: &str) {
        for listener in self.notices.borrow().iter() {
            listener(text);
        }
    }

    /// 通信できないかを返す関数を渡す（取っていない曲を飛ばす・再生ボタンが中継を待たないのに使う）。
    pub fn set_offline_check(&self, check: impl Fn() -> bool + 'static) {
        *self.offline_check.borrow_mut() = Some(Box::new(check));
    }

    /// 今は通信できないか。
    pub fn is_offline(&self) -> bool {
        self.offline_check.borrow().as_ref().is_some_and(|f| f())
    }

    /// 通信できないとき、キューのこの先（全体の繰り返しなら頭から）で取り終えた曲を探す（ADR-0016 の 18）。
    fn next_downloaded_index(&self) -> Option<usize> {
        let queue = self.queue.borrow();
        let current = self.index.get()?;
        let after = (current + 1)..queue.len();
        let wrapped = if self.repeat.get() == Repeat::All { 0..current } else { 0..0 };
        after.chain(wrapped).find(|&i| self.player.is_downloaded(&queue[i].song.video_id))
    }

    /// 通信できないときに、取り終えた曲へ進む。進んだら true（取った曲が無ければ今までどおり）。
    fn skip_to_downloaded(self: &Rc<Self>) -> bool {
        let Some(i) = self.next_downloaded_index() else { return false };
        eprintln!("offline skip to downloaded from={:?} to={i}", self.index.get());
        self.notice(crate::s::playback_youre_offline_skipping_to_a());
        self.start_at(i, 0, true);
        true
    }

    /// 今の曲を鳴らせなかったので次へ進む。続けて失敗したら止める（Windows の SkipFailed と同じ）。
    fn skip_failed(self: &Rc<Self>, message: Option<&str>) {
        let failures = self.failures.get() + 1;
        if failures >= MAX_CONSECUTIVE_FAILURES {
            self.failures.set(0);
            self.abandon_load();
            self.notice(crate::s::playback_stopped_after_several_songs_failed());
            self.changed();
            return;
        }
        self.failures.set(failures);
        // 次の曲が無ければ、進むとは知らせない
        let has_next = self.index.get().is_some_and(|i| i + 1 < self.queue.borrow().len());
        if !has_next {
            self.abandon_load();
            self.changed();
            return;
        }
        self.notice(message.unwrap_or(crate::s::playback_couldnt_play_this_song_skipping()));
        self.advance();
    }

    /// 今の曲を鳴らせなかったとき、前の曲の音を残さない。位置は 0 に戻り、再生ボタンはこの曲を読み直す。
    fn abandon_load(&self) {
        self.player.abandon();
        self.restored_position.set(Some(0));
    }

    fn user(&self, action: UserAction) {
        for listener in self.user_listeners.borrow().iter() {
            listener(action);
        }
    }

    fn changed(&self) {
        for listener in self.listeners.borrow().iter() {
            listener();
        }
        // 呼んでいる間に見張りが足されてもよいよう、取り出してから呼ぶ
        let watchers = std::mem::take(&mut *self.watchers.borrow_mut());
        let kept: Vec<_> = watchers.into_iter().filter(|w| w()).collect();
        let mut current = self.watchers.borrow_mut();
        let added = std::mem::take(&mut *current);
        *current = kept;
        current.extend(added);
        drop(current);
        // 次に再生・シャッフル・ラジオの継ぎ足しなどで次の曲が替わったら、その曲の頭を先に取る（取ってある・取っている途中なら何もしない）
        self.warm_next();
    }

    fn warm_next(&self) {
        let next = self.index.get().and_then(|i| self.queue.borrow().get(i + 1).map(|item| item.song.clone()));
        if let Some(next) = next.filter(|s| !s.is_live && !wave_core::music::feed::is_external(&s.video_id)) {
            self.player.warm(&next.video_id);
        }
    }

    pub fn current(&self) -> Option<Song> {
        self.current_item().map(|i| i.song)
    }

    pub fn current_item(&self) -> Option<QueueItem> {
        self.index.get().and_then(|i| self.queue.borrow().get(i).cloned())
    }

    pub fn upcoming(&self) -> Vec<Song> {
        let start = self.index.get().map_or(0, |i| i + 1);
        self.queue.borrow().iter().skip(start).map(|i| i.song.clone()).collect()
    }

    /// 今の曲のすぐ後に入れる（何も鳴っていなければ、その曲から流す）。
    pub fn play_next(self: &Rc<Self>, song: Song) {
        if self.queue_intercepted(&song, true) {
            return;
        }
        match self.index.get() {
            Some(i) => {
                self.queue.borrow_mut().insert(i + 1, QueueItem::new(song, Origin::UserAdded));
                self.changed();
            }
            None => self.play_list(vec![song], 0),
        }
    }

    /// 自分で足した曲のかたまり（今の曲のすぐ後ろに続く、足した曲）の最後に入れる。元の流れ（「次に流れる曲」）より前に来る（Mac と同じ）。
    /// 何も鳴っていなければ、その曲から流す。
    pub fn add_to_queue(self: &Rc<Self>, song: Song) {
        if self.queue_intercepted(&song, false) {
            return;
        }
        if self.index.get().is_none() {
            self.play_list(vec![song], 0);
            return;
        }
        let at = {
            let queue = self.queue.borrow();
            user_added_end(&queue, self.index.get().unwrap_or(0))
        };
        self.queue.borrow_mut().insert(at, QueueItem::new(song, Origin::UserAdded));
        self.changed();
    }

    /// キューの全部と、今の曲の位置。
    pub fn queue(&self) -> (Vec<Song>, Option<usize>) {
        (self.queue.borrow().iter().map(|i| i.song.clone()).collect(), self.index.get())
    }

    /// キューの項目（ID つき）と、今の曲の位置。
    pub fn queue_items(&self) -> (Vec<QueueItem>, Option<usize>) {
        (self.queue.borrow().clone(), self.index.get())
    }

    /// 選んだ一覧（プレイリスト・アルバム・アーティスト・番組）を流しているか（ページの再生ボタンが一時停止になる）。
    pub fn is_playing_source(&self, source_id: &str) -> bool {
        self.source_id.borrow().as_deref() == Some(source_id) && self.current_item().is_some()
    }

    pub fn source(&self) -> QueueSource {
        let radio = self.radio.borrow().clone();
        QueueSource {
            playlist_id: self.source_id.borrow().clone(),
            radio: radio.is_some(),
            radio_playlist_id: radio.as_ref().and_then(|r| r.0.clone()),
            continuation: radio.and_then(|r| r.1),
        }
    }

    /// ログアウトしたときなど: 止めてキューを空にする。
    pub fn clear(&self) {
        self.request.set(self.request.get() + 1);
        self.player.stop();
        self.queue.borrow_mut().clear();
        self.index.set(None);
        *self.radio.borrow_mut() = None;
        *self.source_id.borrow_mut() = None;
        self.rest_pending.set(false);
        self.flow_stopped.set(false);
        self.ended_at_last.set(false);
        self.unshuffled.borrow_mut().take();
        self.restored_position.set(None);
        self.changed();
    }

    pub fn has_next(&self) -> bool {
        self.index.get().is_some_and(|i| i + 1 < self.queue.borrow().len() || (self.repeat.get() == Repeat::All && !self.queue.borrow().is_empty()))
    }

    pub fn repeat(&self) -> Repeat {
        self.repeat.get()
    }

    pub fn set_repeat(&self, repeat: Repeat) {
        if self.repeat.replace(repeat) != repeat {
            self.changed();
        }
    }

    /// 繰り返しのボタン: 切 → 全体 → 1曲 → 切。
    pub fn cycle_repeat(&self) {
        self.set_repeat(match self.repeat.get() {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        });
    }

    pub fn shuffled(&self) -> bool {
        self.unshuffled.borrow().is_some()
    }

    /// シャッフルを入れると今の曲より後ろを混ぜ、切ると残りを入れる前の並びに戻す（後から足した曲は後ろのまま）。同じなら何もしない。
    pub fn set_shuffle(&self, on: bool) {
        if on == self.shuffled() {
            return;
        }
        let start = self.index.get().map_or(0, |i| i + 1);
        let mut queue = self.queue.borrow_mut();
        if on {
            *self.unshuffled.borrow_mut() = Some(queue.iter().map(|q| q.item_id.clone()).collect());
            if start < queue.len() {
                shuffle(&mut queue[start..]);
            }
        } else {
            let order = self.unshuffled.borrow_mut().take().unwrap_or_default();
            if start < queue.len() {
                let rank = |item: &QueueItem| order.iter().position(|id| *id == item.item_id).unwrap_or(usize::MAX);
                queue[start..].sort_by_key(rank);
            }
        }
        drop(queue);
        self.changed();
    }

    /// songs を新しいキューにして、index の曲から鳴らす。1曲だけなら、その曲のラジオを続ける（Android・Windows と同じ）。
    pub fn play_list(self: &Rc<Self>, songs: Vec<Song>, index: usize) {
        self.play_list_from(songs, index, None);
    }

    /// 一覧（プレイリスト・アルバム）から鳴らす。source_id はほかの端末に渡す出どころ。
    pub fn play_list_from(self: &Rc<Self>, songs: Vec<Song>, index: usize, source_id: Option<String>) {
        self.play_list_pending(songs, index, source_id, false);
    }

    /// 一覧から鳴らす。出どころの無い一覧（検索の結果など）と1曲だけのときは、初めから最後の曲のラジオを続きにする。
    /// 出どころがあれば、終わりが近づいたときに最後の曲のラジオへ切り替える。
    /// rest_pending は、長い一覧を最初のページから鳴らし始め、残りをあとで append_from で足すとき（読み終えるまでラジオへ切り替えない）。
    pub fn play_list_pending(self: &Rc<Self>, songs: Vec<Song>, index: usize, source_id: Option<String>, rest_pending: bool) {
        if songs.is_empty() {
            return;
        }
        self.failures.set(0);
        let seed = queue_radio::initial_seed(&songs, source_id.is_some());
        let single = songs.len() == 1;
        *self.radio.borrow_mut() = seed.map(|seed| (Some(queue_radio::playlist_id(&seed)), None));
        *self.source_id.borrow_mut() = source_id;
        self.rest_pending.set(rest_pending);
        self.flow_stopped.set(false);
        self.ended_at_last.set(false);
        *self.queue.borrow_mut() = songs.into_iter().map(|s| QueueItem::new(s, Origin::Source)).collect();
        // 新しい一覧はその並びで流す（シャッフルは切る）
        self.unshuffled.borrow_mut().take();
        let index = index.min(self.queue.borrow().len() - 1);
        self.start_at(index, 0, true);
        self.user(UserAction::Selected);
        if single {
            self.refill();
        }
    }

    /// あとから読めた一覧の残りを、まだキューに無い分だけ後ろに足す（長いプレイリスト・アーティストの「すべての曲」）。
    /// 読めなかったときも空で呼ぶ（読み終えたことにして、一覧の終わりでラジオへ切り替えられるようにする）。
    pub fn append_from(self: &Rc<Self>, songs: Vec<Song>) {
        self.rest_pending.set(false);
        if self.flow_stopped.get() {
            return;
        }
        let mut queue = self.queue.borrow_mut();
        let mut known: std::collections::HashSet<String> = queue.iter().map(|q| q.song.video_id.clone()).collect();
        let mut fresh: Vec<QueueItem> = songs.into_iter().filter(|s| known.insert(s.video_id.clone())).map(|s| QueueItem::new(s, Origin::Source)).collect();
        if let Some(order) = self.unshuffled.borrow_mut().as_mut() {
            // シャッフル中に一覧の残りが読めた: 混ぜて足し、戻す並びには届いた順で加える
            order.extend(fresh.iter().map(|q| q.item_id.clone()));
            shuffle(&mut fresh);
        }
        let added = !fresh.is_empty();
        queue.extend(fresh);
        drop(queue);
        if added {
            self.changed();
            self.continue_after_end();
        }
        self.extend_if_needed();
    }

    /// アーティストを流す: 人気の曲からすぐ鳴らし始め、「すべての曲」が読めたら残りを後ろに足す（Mac・Android と同じ）。
    /// 人気の曲だけだと、終わったところで最後の曲のラジオに切り替わり、ほかのアーティストの曲が混ざってしまう。
    pub fn play_artist(self: &Rc<Self>, browse_id: &str, top_songs: Vec<Song>, index: usize, shuffle: bool, all_songs_playlist: Option<String>) {
        if top_songs.is_empty() {
            return;
        }
        self.play_list_pending(top_songs, index, Some(browse_id.to_string()), all_songs_playlist.is_some());
        if shuffle {
            self.set_shuffle(true);
        }
        let Some(playlist) = all_songs_playlist else { return };
        let (this, repo, browse_id) = (self.clone(), self.repo.clone(), browse_id.to_string());
        glib::spawn_future_local(async move {
            let songs = runtime::run(async move { full_playlist(&repo, &playlist).await }).await;
            eprintln!("artist all songs={}", songs.len());
            // 読んでいる間にほかのものを流し始めていたら足さない
            if this.source_id.borrow().as_deref() == Some(browse_id.as_str()) {
                this.append_from(songs);
            }
        });
    }

    /// 一覧をシャッフルで流す（どこかの曲から始め、シャッフルを入れる）。
    pub fn play_shuffled(self: &Rc<Self>, songs: Vec<Song>, source_id: Option<String>) {
        if songs.is_empty() {
            return;
        }
        let mut b = [0u8; 8];
        getrandom::fill(&mut b).expect("the OS random source");
        let start = (u64::from_le_bytes(b) % songs.len() as u64) as usize;
        self.play_list_from(songs, start, source_id);
        self.set_shuffle(true);
    }

    /// 本人がキューの曲を選んだ。
    pub fn play_at(self: &Rc<Self>, index: usize) {
        self.failures.set(0);
        self.start_at(index, 0, true);
        self.user(UserAction::Selected);
    }

    /// ほかの端末から引き取ったキューを、position_ms から鳴らす（playing でなければ止めたまま用意する）。本人の操作としては知らせない。
    pub fn adopt(self: &Rc<Self>, items: Vec<QueueItem>, index: usize, position_ms: u64, playing: bool, source: QueueSource) {
        if items.get(index).is_none() {
            return;
        }
        *self.queue.borrow_mut() = items;
        self.unshuffled.borrow_mut().take();
        self.rest_pending.set(false);
        self.flow_stopped.set(false);
        self.ended_at_last.set(false);
        *self.source_id.borrow_mut() = source.playlist_id;
        *self.radio.borrow_mut() = source.radio.then_some((source.radio_playlist_id, source.continuation));
        self.start_at(index, position_ms, playing);
    }

    fn start_at(self: &Rc<Self>, index: usize, position_ms: u64, playing: bool) {
        let Some(song) = self.queue.borrow().get(index).map(|i| i.song.clone()) else { return };
        self.restored_position.set(None);
        self.ended_at_last.set(false);
        self.index.set(Some(index));
        let request = self.request.get() + 1;
        self.request.set(request);
        self.changed();
        let this = self.clone();
        glib::spawn_future_local(async move {
            use wave_core::stream::resolver::StreamFailure;
            let generation = this.player.login_generation();
            // 少し前に拒まれた曲は、解き直さずに飛ばす（取った曲・RSS のエピソードは通信しないので除く）
            let external = wave_core::music::feed::is_external(&song.video_id);
            if !external && !this.player.is_downloaded(&song.video_id) && this.rejected.borrow_mut().recently_rejected(&song.video_id, generation, now_ms()) {
                this.skip_failed(None);
                return;
            }
            // 通信できないとき: 取っていない曲は飛ばして、取った曲へ進む（ライブ・取った曲自身は除く）
            if !external && playing && !this.player.is_downloaded(&song.video_id) && this.is_offline() && this.skip_to_downloaded() {
                return;
            }
            let mut result = this.player.play_from(&song.video_id, position_ms, playing).await;
            // 拒まれたら、解読の準備から取り直して1回だけやり直す
            if result == Err(StreamFailure::RejectedUrl) && this.request.get() == request {
                this.player.on_stream_rejected().await;
                result = this.player.play_from(&song.video_id, position_ms, playing).await;
                if result == Err(StreamFailure::RejectedUrl) {
                    eprintln!("stream rejected again; cooling down");
                    this.rejected.borrow_mut().mark_rejected(&song.video_id, generation, now_ms());
                }
            }
            if this.request.get() != request {
                return;
            }
            if let Err(e) = result {
                eprintln!("play failed: {e}");
                // その曲だけの失敗なら知らせて次へ。どの曲でも起きる失敗では理由を知らせて止める（飛ばし続けない）
                if e.is_this_song_only() || e == StreamFailure::RejectedUrl {
                    this.skip_failed(None);
                    return;
                }
                // 通信の失敗: 取った曲がこの先にあれば、そこへ進む（ADR-0016 の 18）
                if e == StreamFailure::Network && playing && this.skip_to_downloaded() {
                    return;
                }
                this.abandon_load();
                this.notice(match e {
                    StreamFailure::NotLoggedIn => crate::s::playback_sign_in_to_play_songs(),
                    StreamFailure::Network => crate::s::playback_couldnt_play_because_youre_offline(),
                    _ => crate::s::playback_couldnt_play_this_song(),
                });
            }
            this.changed();
            // 次の曲の頭を先に取っておく（曲送りですぐ鳴らす。ライブと RSS のエピソードは残さない）
            this.warm_next();
            this.extend_if_needed();
        });
    }

    /// 次へ（本人の操作。ほかの端末を操作している間は、その端末への命令になる）。
    pub fn next(self: &Rc<Self>) {
        if self.intercepted(Transport::Next) {
            return;
        }
        self.advance();
        if self.index.get().is_some() {
            self.user(UserAction::Selected);
        }
    }

    /// 曲の終わり・失敗・遠隔の「次へ」。
    pub fn advance(self: &Rc<Self>) {
        match self.index.get() {
            Some(i) if i + 1 < self.queue.borrow().len() => self.start_at(i + 1, 0, true),
            // 全体の繰り返しは、最後の曲の次は最初の曲
            Some(_) if self.repeat.get() == Repeat::All && !self.queue.borrow().is_empty() => self.start_at(0, 0, true),
            Some(_) => {
                // 最後まで流し終えた: ラジオの続きを取れていなければもう一度取ってみる（足せたらそのまま続きを鳴らす）
                self.player.stop();
                self.ended_at_last.set(true);
                self.changed();
                self.extend_if_needed();
            }
            None => {
                self.player.stop();
                self.changed();
            }
        }
    }

    /// 最後の曲を流し終えて止まっていたところへ曲が足されたら、続きを鳴らす。
    fn continue_after_end(self: &Rc<Self>) {
        if !self.ended_at_last.get() {
            return;
        }
        let Some(i) = self.index.get() else { return };
        if i + 1 < self.queue.borrow().len() && !self.player.is_playing() {
            self.start_at(i + 1, 0, true);
        }
    }

    /// 残りが少なくなったら続きを足す。ラジオなら続きのページを、一覧なら最後の曲から始まるラジオに切り替えて、その最初のページを足す。
    fn extend_if_needed(self: &Rc<Self>) {
        let Some(index) = self.index.get() else { return };
        if self.flow_stopped.get() || !queue_radio::near_end(self.queue.borrow().len(), index) {
            return;
        }
        let songs: Vec<Song> = self.queue.borrow().iter().map(|q| q.song.clone()).collect();
        let radio = self.radio.borrow().is_some();
        if let Some(seed) = queue_radio::switch_seed(&songs, index, radio, self.repeat.get() == Repeat::All, self.rest_pending.get(), false) {
            // 出どころ（source_id）は「再生中」の表示のために残す
            eprintln!("queue switched to radio items={} index={index}", songs.len());
            *self.radio.borrow_mut() = Some((Some(queue_radio::playlist_id(&seed)), None));
        }
        // 全体の繰り返し中は今のキューを繰り返すので、ラジオの続きは取らない
        if self.repeat.get() == Repeat::All {
            return;
        }
        self.refill();
    }

    pub fn previous(self: &Rc<Self>) {
        if self.intercepted(Transport::Previous) {
            return;
        }
        self.back();
    }

    /// 前へ（遠隔の「前へ」もここ）。
    pub fn back(self: &Rc<Self>) {
        if self.player.position_ms().unwrap_or(0) > RESTART_THRESHOLD_MS {
            self.player.seek_ms(0);
            self.changed();
            return;
        }
        match self.index.get() {
            Some(i) if i > 0 => self.start_at(i - 1, 0, true),
            _ => {
                self.player.seek_ms(0);
                self.changed();
            }
        }
    }

    pub fn toggle(self: &Rc<Self>) {
        if self.intercepted(Transport::Toggle) {
            return;
        }
        // 前回のキューを戻しただけなら、ここで読み込んで続きから鳴らす
        if let (Some(position), Some(index)) = (self.restored_position.get(), self.index.get()) {
            self.start_at(index, position, true);
            self.user(UserAction::Resumed);
            return;
        }
        // 読み込み中なら、読み込み終わったときに鳴らすかを切り替える
        let playing = self.player.toggle();
        self.changed();
        if self.current_item().is_some() {
            self.user(if playing { UserAction::Resumed } else { UserAction::Paused });
        }
    }

    /// 本人のシーク（画面・MPRIS・歌詞・Claude）。印を立てて、グループの最新に合わせる処理に位置を戻させない。
    pub fn seek_ms(&self, position_ms: u64) {
        self.user_seeked.set(true);
        self.seek_ms_quietly(position_ms);
    }

    /// 本人がシークした印（ほかの端末を映し始めたら clear_user_seeked で外す）。
    pub fn user_seeked(&self) -> bool {
        self.user_seeked.get()
    }

    pub fn clear_user_seeked(&self) {
        self.user_seeked.set(false);
    }

    /// 遠隔のシーク（印を立てない）。戻したキューを読み込む前はその位置を覚え（再生を押すとそこから鳴る）、読み込み中は読み込み後に飛ぶ。
    pub fn seek_ms_quietly(&self, position_ms: u64) {
        if self.restored_position.get().is_some() {
            self.restored_position.set(Some(position_ms));
        } else {
            self.player.seek_ms(position_ms);
        }
        self.changed();
    }

    /// 遠隔の再生・一時停止（本人の操作としては知らせない）。
    pub fn set_playing(self: &Rc<Self>, playing: bool) {
        if let (true, Some(position), Some(index)) = (playing, self.restored_position.get(), self.index.get()) {
            self.start_at(index, position, true);
            return;
        }
        if self.current_item().is_some() && self.player.wants_to_play() != playing {
            self.player.set_playing(playing);
            self.changed();
        }
    }

    /// 前回のキューを戻す（読み込まずに、今の曲と位置だけ置く。再生を押すと続きから鳴らす）。
    pub fn restore(&self, items: Vec<QueueItem>, index: usize, position_ms: u64, source: QueueSource, repeat: Repeat, unshuffled: Option<Vec<String>>) {
        if items.get(index).is_none() {
            return;
        }
        *self.queue.borrow_mut() = items;
        self.index.set(Some(index));
        *self.source_id.borrow_mut() = source.playlist_id;
        *self.radio.borrow_mut() = source.radio.then_some((source.radio_playlist_id, source.continuation));
        self.repeat.set(repeat);
        *self.unshuffled.borrow_mut() = unshuffled;
        self.restored_position.set(Some(position_ms));
        self.changed();
    }

    /// 次の起動に持ち越す位置（読み込む前なら戻した位置）。
    pub fn position_ms(&self) -> u64 {
        self.restored_position.get().unwrap_or_else(|| self.player.shown_position_ms().unwrap_or(0))
    }

    /// 今の曲の長さ（読み込んだ流れの長さ、まだ読み込んでいなければ曲の情報の長さ）。シークバーはこれで動かす。
    pub fn length_ms(&self) -> Option<u64> {
        let stream = if self.restored_position.get().is_some() || self.player.is_loading() { None } else { self.player.duration_ms() };
        wave_core::music::models::shown_length_ms(stream, self.current().and_then(|s| s.duration_seconds))
    }

    /// シャッフルを入れる前の並び（保存用）。
    pub fn unshuffled_order(&self) -> Option<Vec<String>> {
        self.unshuffled.borrow().clone()
    }

    /// 遠隔のキューへの追加: after_item_id の曲の直後、無ければ next なら今の曲の直後、そうでなければ自分で足した曲のかたまりの最後へ。同じ ID がもうあれば入れない。
    pub fn insert_items(&self, items: Vec<QueueItem>, next: bool, after_item_id: Option<&str>) -> bool {
        let Some(current) = self.index.get() else { return false };
        let mut queue = self.queue.borrow_mut();
        let fresh: Vec<QueueItem> = items.into_iter().filter(|i| !queue.iter().any(|q| q.item_id == i.item_id)).collect();
        if fresh.is_empty() {
            return false;
        }
        let after = after_item_id.and_then(|id| queue.iter().position(|q| q.item_id == id)).filter(|&p| p >= current);
        let at = match after {
            Some(p) => p + 1,
            None if next => current + 1,
            // 今の曲の後ろに続く、足した曲のかたまりの最後
            None => user_added_end(&queue, current),
        };
        let at = at.min(queue.len());
        for (offset, item) in fresh.into_iter().enumerate() {
            queue.insert(at + offset, item);
        }
        drop(queue);
        self.changed();
        true
    }

    /// 遠隔の並べ替え: item_id の曲（今の曲より後ろ）を after_item_id の曲の直後（無ければ今の曲の直後）へ。
    pub fn move_item(&self, item_id: &str, after_item_id: Option<&str>) -> bool {
        let Some(current) = self.index.get() else { return false };
        let mut queue = self.queue.borrow_mut();
        let Some(from) = queue.iter().position(|q| q.item_id == item_id).filter(|&p| p > current) else { return false };
        let item = queue.remove(from);
        let at = match after_item_id {
            Some(id) => match queue.iter().position(|q| q.item_id == id).filter(|&p| p >= current) {
                Some(p) => p + 1,
                None => {
                    queue.insert(from, item);
                    return false;
                }
            },
            None => current + 1,
        };
        queue.insert(at, item);
        drop(queue);
        self.changed();
        true
    }

    /// 遠隔のキューから外す: 今の曲より後ろにある item_ids の曲だけ。
    pub fn remove_items(&self, item_ids: &[String]) -> bool {
        let Some(current) = self.index.get() else { return false };
        let mut queue = self.queue.borrow_mut();
        let before = queue.len();
        let mut position = 0;
        queue.retain(|q| {
            let keep = position <= current || !item_ids.contains(&q.item_id);
            position += 1;
            keep
        });
        let removed = queue.len() != before;
        drop(queue);
        if removed {
            self.changed();
        }
        removed
    }

    /// 遠隔の「次に流れる曲」の消去（今の曲が current_item_id のときだけ）。ラジオも止める。
    pub fn clear_flow(&self, current_item_id: &str) -> bool {
        let Some(current) = self.index.get() else { return false };
        if self.queue.borrow().get(current).map(|q| q.item_id.as_str()) != Some(current_item_id) {
            return false;
        }
        self.queue.borrow_mut().truncate(current + 1);
        *self.radio.borrow_mut() = None;
        self.flow_stopped.set(true);
        self.rest_pending.set(false);
        self.changed();
        true
    }

    /// ラジオの曲をキューの後ろに足す（ラジオを続けているときだけ）。
    fn refill(self: &Rc<Self>) {
        let Some((playlist, continuation)) = self.radio.borrow().clone() else { return };
        if self.refilling.replace(true) {
            return;
        }
        // 種の曲: ラジオの流れの ID から戻す（一覧の最後の曲）。無ければキューの最初の曲
        let seed = playlist.as_deref().and_then(queue_radio::seed_of).map(String::from).or_else(|| self.queue.borrow().first().map(|s| s.song.video_id.clone()));
        let repo = self.repo.clone();
        let this = self.clone();
        glib::spawn_future_local(async move {
            let playlist_id = playlist.clone().or_else(|| seed.as_ref().map(|v| format!("RDAMVM{v}")));
            let video = if continuation.is_none() { seed.clone() } else { None };
            let page = runtime::run(async move { repo.up_next(video.as_deref(), playlist_id.as_deref(), continuation.as_deref()).await }).await;
            this.refilling.set(false);
            let Ok(page) = page else { return };
            // ラジオをやめていたら（ほかのキューに替えていたら・流れを止めていたら）足さない
            if this.radio.borrow().is_none() || this.flow_stopped.get() {
                return;
            }
            let mut queue = this.queue.borrow_mut();
            let fresh: Vec<QueueItem> =
                page.songs.into_iter().filter(|s| !queue.iter().any(|q| q.song.video_id == s.video_id)).map(|s| QueueItem::new(s, Origin::Suggestion)).collect();
            queue.extend(fresh);
            drop(queue);
            *this.radio.borrow_mut() = Some((page.playlist_id.or(playlist), page.continuation));
            this.changed();
            this.continue_after_end();
        });
    }
}

/// 今の曲（current）の後ろに続く、自分で足した曲のかたまりの次の位置。
fn user_added_end(queue: &[QueueItem], current: usize) -> usize {
    let mut p = (current + 1).min(queue.len());
    while queue.get(p).is_some_and(|q| q.origin == Origin::UserAdded) {
        p += 1;
    }
    p
}

/// プレイリストの曲を最後のページまで読む（読めなかったらそこまで）。
pub async fn full_playlist(repo: &MusicRepository, id: &str) -> Vec<Song> {
    let Ok(first) = repo.playlist(id, None).await else { return Vec::new() };
    let mut songs = first.songs;
    let mut token = first.continuation;
    for _ in 0..50 {
        let Some(t) = token.clone() else { break };
        let Ok(next) = repo.playlist(id, Some(&t)).await else { break };
        songs.extend(next.songs);
        token = next.continuation.filter(|n| *n != t);
    }
    songs
}

/// 並びを混ぜる（Fisher–Yates）。
fn shuffle<T>(items: &mut [T]) {
    for i in (1..items.len()).rev() {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).expect("the OS random source");
        let j = (u64::from_le_bytes(bytes) % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_ids_look_like_uuid_v4() {
        let id = new_item_id();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert_ne!(id, new_item_id());
    }

    #[test]
    fn added_songs_go_after_the_added_block_and_before_the_flow() {
        let song = |id: &str| Song { video_id: id.into(), title: id.into(), artists: vec![], album: None, duration_seconds: None, thumbnail_url: None, kind: None, is_live: false };
        let queue = vec![QueueItem::new(song("now"), Origin::Source), QueueItem::new(song("u1"), Origin::UserAdded), QueueItem::new(song("u2"), Origin::UserAdded), QueueItem::new(song("next"), Origin::Source)];
        assert_eq!(user_added_end(&queue, 0), 3);
        assert_eq!(user_added_end(&queue[..1], 0), 1);
        assert_eq!(user_added_end(&queue, 3), 4);
    }

    #[test]
    fn seeking_a_restored_queue_before_loading_moves_the_resume_position() {
        // Playback は見張り（バスとタイマー）を置くので、この試験の糸で持つ文脈の中で作る
        glib::MainContext::new()
            .with_thread_default(|| {
                let client = wave_core::innertube::InnerTube::new("ja", "JP");
                let player = Player::new(wave_core::stream::resolver::StreamResolver::new(client.clone(), wave_core::stream::player::PlayerCipherProvider::default()), None);
                let playback = Playback::new(player, MusicRepository::new(client));
                let song = Song { video_id: "a".into(), title: "a".into(), artists: vec![], album: None, duration_seconds: Some(200), thumbnail_url: None, kind: None, is_live: false };
                playback.restore(vec![QueueItem::new(song, Origin::Source)], 0, 10_000, QueueSource::default(), Repeat::Off, None);
                // 読み込む前は流れの長さが無いので、曲の情報の長さでシークバーを動かす
                assert_eq!(playback.length_ms(), Some(200_000));
                playback.seek_ms(120_000);
                assert_eq!(playback.position_ms(), 120_000);
            })
            .unwrap();
    }

    #[test]
    fn shuffle_keeps_every_item() {
        let mut items: Vec<u32> = (0..50).collect();
        shuffle(&mut items);
        let mut sorted = items.clone();
        sorted.sort();
        assert_eq!(sorted, (0..50).collect::<Vec<_>>());
    }
}
