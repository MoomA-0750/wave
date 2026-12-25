//! 中央に積むページ（Mac の Pages と同じ並び）: ホーム・気分・ジャンル・プレイリストとアルバム・アーティスト・最近再生した曲・ダウンロード。
//! 検索のページは search.rs、ポッドキャストは podcasts.rs、曲の行・棚・カードは track.rs。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use wave_core::music::collection::{self, SortKey};
use wave_core::music::models::{HomeChip, HomeItem, HomeShelf, Song};
use wave_core::music::repository::LIKED_SONGS;

use super::images;
use super::shell::App;
use super::track::{self, Columns, Row};
use crate::lang;
use crate::s;
use crate::runtime;

/// 読み込み中のページの中身。
fn spinner() -> gtk::Widget {
    adw::Spinner::builder().width_request(32).height_request(32).halign(gtk::Align::Center).valign(gtk::Align::Center).vexpand(true).build().upcast()
}

fn failure(text: &str) -> gtk::Widget {
    adw::StatusPage::builder().icon_name("network-error-symbolic").title(text).vexpand(true).build().upcast()
}

fn page(title: &str, tag: &str, child: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    adw::NavigationPage::builder().title(title).tag(tag).child(child).build()
}

/// 中身を後から差し替える入れ物（読み込みの間は回る印を出す）。
fn holder() -> adw::Bin {
    adw::Bin::builder().child(&spinner()).build()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

pub fn format_seconds(seconds: u32) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// 縦に流れるページの入れ物（余白と幅の上限）。
pub(super) fn scrolling_column(column: &gtk::Box) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().child(&clamp(column)).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build()
}

pub(super) fn page_column() -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(16).margin_top(20).margin_bottom(24).margin_start(20).margin_end(20).build()
}

/// 広い窓で一覧が横に伸びすぎないようにする。
fn clamp(child: &impl IsA<gtk::Widget>) -> adw::Clamp {
    adw::Clamp::builder().maximum_size(1200).tightening_threshold(900).child(child).build()
}

fn section_title(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).margin_top(12).css_classes(["title-2"]).build()
}

// MARK: ホーム

/// ホームの状態（Mac の HomeModel と同じ読み方）。
struct Home {
    app: Rc<App>,
    chip_scroller: gtk::ScrolledWindow,
    chips: gtk::Box,
    /// 登録した番組（Podcast のホームだけ。新しいエピソードの下）。
    subscribed: adw::Bin,
    /// おすすめの番組（Podcast のホームだけ。Apple の人気ランキング。登録した番組の下）。
    recommended: adw::Bin,
    recent: adw::Bin,
    releases: adw::Bin,
    /// 新しいエピソード（登録したアーティストの新作の下、YouTube Music の棚の上。ADR-0019）。
    new_episodes: adw::Bin,
    new_releases: adw::Bin,
    shelves: gtk::Box,
    footer: adw::Bin,
    state: RefCell<HomeState>,
}

#[derive(Default)]
struct HomeState {
    chips: Vec<HomeChip>,
    selected: Option<HomeChip>,
    continuation: Option<String>,
    seen: std::collections::HashSet<String>,
    count: usize,
    loading: bool,
    request: u64,
    /// YouTube Music の新作（「すべて」のときだけ読む。ホームに同じ新作の棚が来ていれば出さない）。
    new_releases: Vec<wave_core::music::models::AlbumSummary>,
    /// 最初のページの棚（YouTube Music の新作の棚と重なるかを見る）。
    first_shelves: Vec<HomeShelf>,
    /// 読んだ新しいエピソード（最大10件）と読んだ時刻。RSS のフィードを番組の数だけ読むので、10 分の間はチップを外して戻ったときに読み直さない。
    new_episodes: Rc<Vec<wave_core::music::podcast::PodcastEpisode>>,
    new_episodes_at: Option<std::time::Instant>,
    failed: bool,
    /// ログインを受け付けてもらえず、アカウントの確かめでも同じだった（「ログインし直す」を出す）。
    expired: bool,
}

thread_local! {
    /// 開いているホーム（モードが変わったら読み直す）。
    static HOME: RefCell<std::rc::Weak<Home>> = RefCell::new(std::rc::Weak::new());
}

/// モード（YouTube Music／Podcast）が変わった: ホームを読み直す（音楽の絞り込み・最近聴いたもの・新作は Podcast には出さない）。
pub fn mode_changed() {
    super::search::mode_changed();
    if let Some(home) = HOME.with(|h| h.borrow().upgrade()) {
        home.state.borrow_mut().selected = None;
        home.render_chips();
        home.state.borrow_mut().new_episodes_at = None;
        home.reload();
    }
}

/// ホーム: 一番上にチップ（すべて／各チップ。もう一度押すと外れ、棚を読み直す）、ログイン中かつ「すべて」なら最近聴いたもの（4列で最大8件）、
/// 登録したアーティストの新作、YouTube Music の新作、ホームの棚。最初に棚が8つになるまで読み、下の端に近づくとさらに読む。
pub fn home(app: &Rc<App>) -> adw::NavigationPage {
    track::ensure_style();
    let (chip_scroller, chips) = track::chip_row();
    chip_scroller.set_margin_start(8);
    chip_scroller.set_margin_end(8);
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).margin_top(16).margin_bottom(32).margin_start(8).margin_end(8).build();
    column.append(&chip_scroller);
    let home = Rc::new(Home {
        app: app.clone(),
        chip_scroller: chip_scroller.clone(),
        chips,
        subscribed: adw::Bin::new(),
        recommended: adw::Bin::new(),
        recent: adw::Bin::new(),
        releases: adw::Bin::new(),
        new_episodes: adw::Bin::new(),
        new_releases: adw::Bin::new(),
        shelves: gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).build(),
        footer: adw::Bin::new(),
        state: RefCell::default(),
    });
    for widget in [home.recent.upcast_ref::<gtk::Widget>(), home.releases.upcast_ref(), home.new_episodes.upcast_ref(), home.subscribed.upcast_ref(), home.recommended.upcast_ref(), home.new_releases.upcast_ref(), home.shelves.upcast_ref(), home.footer.upcast_ref()] {
        column.append(widget);
    }
    let scroller = gtk::ScrolledWindow::builder().child(&column).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    {
        let weak = Rc::downgrade(&home);
        track::on_near_bottom(&scroller, move || {
            if let Some(home) = weak.upgrade() {
                home.load_more();
            }
        });
    }
    home.render_chips();
    home.reload();
    HOME.with(|h| *h.borrow_mut() = Rc::downgrade(&home));
    // ページが消えるまで状態を持つ
    let keep = home.clone();
    let page = page(s::common_home(), "home", &scroller);
    page.connect_destroy(move |_| {
        let _ = &keep;
    });
    page
}

impl Home {
    /// Podcast のモードか（ホームを音楽と Podcast で分ける）。
    fn podcast(&self) -> bool {
        self.app.downloads.settings.borrow().library_source == "rss"
    }

    fn render_chips(self: &Rc<Self>) {
        // 気分のチップは音楽のホームだけ
        self.chip_scroller.set_visible(!self.podcast());
        while let Some(child) = self.chips.first_child() {
            self.chips.remove(&child);
        }
        let (chips, selected) = {
            let st = self.state.borrow();
            (st.chips.clone(), st.selected.clone())
        };
        let all = track::chip(s::common_all(), selected.is_none());
        {
            let weak = Rc::downgrade(self);
            all.connect_clicked(move |_| {
                if let Some(home) = weak.upgrade() {
                    home.select(None);
                }
            });
        }
        self.chips.append(&all);
        for chip in chips {
            let button = track::chip(&chip.title, selected.as_ref() == Some(&chip));
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(home) = weak.upgrade() {
                    home.select(Some(chip.clone()));
                }
            });
            self.chips.append(&button);
        }
    }

    /// チップを選ぶ（同じものをもう一度押すと外す）。
    fn select(self: &Rc<Self>, chip: Option<HomeChip>) {
        {
            let mut st = self.state.borrow_mut();
            st.selected = if st.selected == chip { None } else { chip };
        }
        self.render_chips();
        self.reload();
    }

    fn reload(self: &Rc<Self>) {
        let (request, selected) = {
            let mut st = self.state.borrow_mut();
            st.request += 1;
            st.continuation = None;
            st.seen.clear();
            st.count = 0;
            st.loading = false;
            st.failed = false;
            st.expired = false;
            st.new_releases.clear();
            st.first_shelves.clear();
            (st.request, st.selected.clone())
        };
        while let Some(child) = self.shelves.first_child() {
            self.shelves.remove(&child);
        }
        self.recent.set_child(None::<&gtk::Widget>);
        self.new_releases.set_child(None::<&gtk::Widget>);
        self.subscribed.set_child(None::<&gtk::Widget>);
        self.recommended.set_child(None::<&gtk::Widget>);
        self.footer.set_child(Some(&spinner()));
        let podcast = self.podcast();
        // 登録したアーティストの新作（「すべて」のときだけ。アーティストごとに2件まで交互に、見つけて7日は NEW）
        self.releases.set_child(None::<&gtk::Widget>);
        if podcast {
            // Podcast のホーム: 新しいエピソード・登録した番組・おすすめ（YouTube Music のホームに来るポッドキャストの棚）
            self.releases.set_child(None::<&gtk::Widget>);
            self.load_new_episodes(request);
            self.load_subscribed(request);
            self.load_recommended(request);
        } else if selected.is_none() {
            let now = now_ms();
            let items: Vec<HomeItem> = wave_core::music::releases::diversified(&self.app.releases.recent(), 2)
                .into_iter()
                .take(wave_core::music::releases::NEW_RELEASES_COUNT)
                .filter_map(|r| wave_core::music::releases::release_item(&r, now, s::home_suspicious_source()))
                .collect();
            if !items.is_empty() {
                self.releases.set_child(Some(&track::shelf(&self.app, s::pages_new_from_artists_you_subscribe(), None, items)));
            }
            self.load_recent(request);
            self.load_new_releases(request);
            self.new_episodes.set_child(None::<&gtk::Widget>);
        } else {
            self.new_episodes.set_child(None::<&gtk::Widget>);
        }
        let min_shelves = if podcast { 2 } else { 8 };
        let this = self.clone();
        gtk::glib::spawn_future_local(async move {
            // 最初は棚が8つ以上になるまで続きを読む（Mac・Android と同じ）
            for _ in 0..4 {
                if !this.load_page(request).await {
                    break;
                }
                let st = this.state.borrow();
                if st.request != request || st.count >= min_shelves || st.continuation.is_none() {
                    break;
                }
            }
            this.update_footer(request);
        });
    }

    /// 「登録した番組」の棚（YouTube Music で保存した番組と RSS で登録した番組。同じ番組は RSS を表にして 1 つ。ライブラリと同じまとめ方）。
    fn load_subscribed(self: &Rc<Self>, request: u64) {
        let home = self.clone();
        gtk::glib::spawn_future_local(async move {
            let youtube = super::library::saved_youtube_shows(&home.app).await;
            if home.state.borrow().request != request {
                return;
            }
            let feeds: Vec<wave_core::music::podcast::PodcastSummary> = home.app.podcasts.library.state().subscriptions.iter().map(|s| s.summary()).collect();
            let items: Vec<HomeItem> = wave_core::music::podcast_merge::combine(&youtube, &feeds).into_iter().map(|c| HomeItem::Podcast(c.show)).collect();
            if !items.is_empty() {
                home.subscribed.set_child(Some(&track::shelf(&home.app, s::home_your_shows(), None, items)));
            }
            home.update_footer(request);
        });
    }

    /// 「おすすめの番組」の棚（Apple の人気ランキング。登録した番組は除く。読めなければ出さない。1 時間は使い回す）。
    fn load_recommended(self: &Rc<Self>, request: u64) {
        thread_local! {
            static CACHE: RefCell<Option<(std::time::Instant, Vec<wave_core::music::podcast::PodcastSummary>)>> = const { RefCell::new(None) };
        }
        let home = self.clone();
        gtk::glib::spawn_future_local(async move {
            let cached = CACHE.with(|c| c.borrow().as_ref().filter(|(at, _)| at.elapsed() < std::time::Duration::from_secs(3600)).map(|(_, shows)| shows.clone()));
            let shows = match cached {
                Some(shows) => shows,
                None => {
                    let client = home.app.podcasts.client.clone();
                    let Some(shows) = runtime::run(async move { client.recommended(20).await }).await else { return };
                    CACHE.with(|c| *c.borrow_mut() = Some((std::time::Instant::now(), shows.clone())));
                    shows
                }
            };
            if home.state.borrow().request != request {
                return;
            }
            let youtube = super::library::saved_youtube_shows(&home.app).await;
            let feeds: Vec<wave_core::music::podcast::PodcastSummary> = home.app.podcasts.library.state().subscriptions.iter().map(|s| s.summary()).collect();
            let subscribed: std::collections::HashSet<String> = wave_core::music::podcast_merge::combine(&youtube, &feeds).into_iter().map(|c| c.show.browse_id).collect();
            let items: Vec<HomeItem> = shows.into_iter().filter(|p| !subscribed.contains(&p.browse_id)).map(HomeItem::Podcast).collect();
            if home.state.borrow().request != request {
                return;
            }
            if !items.is_empty() {
                home.recommended.set_child(Some(&track::shelf(&home.app, s::home_recommended_shows(), None, items)));
            }
            home.update_footer(request);
        });
    }

    /// 「新しいエピソード」の棚（Podcast のホームだけ。0 件なら出さない。ほかの棚を待たせずに読む）。
    fn load_new_episodes(self: &Rc<Self>, request: u64) {
        let fresh = self.state.borrow().new_episodes_at.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(600));
        if fresh {
            self.show_new_episodes();
            return;
        }
        self.new_episodes.set_child(None::<&gtk::Widget>);
        let home = self.clone();
        gtk::glib::spawn_future_local(async move {
            let episodes = super::podcasts::load_new_episodes(&home.app).await;
            eprintln!("home newEpisodes={}", episodes.len());
            {
                let mut st = home.state.borrow_mut();
                if st.request != request {
                    return;
                }
                st.new_episodes = Rc::new(episodes.into_iter().take(10).collect());
                st.new_episodes_at = Some(std::time::Instant::now());
            }
            home.show_new_episodes();
            home.update_footer(request);
        });
    }

    fn show_new_episodes(self: &Rc<Self>) {
        let episodes = self.state.borrow().new_episodes.clone();
        if episodes.is_empty() {
            self.new_episodes.set_child(None::<&gtk::Widget>);
            return;
        }
        let cards = episodes
            .iter()
            .enumerate()
            .map(|(index, episode)| {
                // 札の補足は「番組名 • 出た日」。札の曲は表示のためだけの写しで、流すのは元の回
                let mut song = episode.song.clone();
                let show = song.artists.first().map(|a| a.name.clone()).unwrap_or_default();
                let subtitle = [Some(show), episode.published_text.clone()].into_iter().flatten().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" • ");
                song.artists = vec![wave_core::music::models::ArtistRef { name: subtitle, browse_id: None }];
                let (app, episodes) = (self.app.clone(), episodes.clone());
                // 押した回から、棚の回を続けて流す（番組の画面と同じ）
                track::card_activating(&self.app, HomeItem::Song(song), Rc::new(move || app.playback.play_list_from(episodes.iter().map(|e| e.song.clone()).collect(), index, None)))
            })
            .collect();
        let app = self.app.clone();
        self.new_episodes.set_child(Some(&track::shelf_with_all(&self.app, s::common_new_episodes(), cards, Rc::new(move || app.push(super::podcasts::new_episodes(&app))))));
    }

    fn load_recent(self: &Rc<Self>, request: u64) {
        if !self.app.repo.client().is_logged_in() {
            return;
        }
        let (repo, weak) = (self.app.repo.clone(), Rc::downgrade(self));
        gtk::glib::spawn_future_local(async move {
            let items = runtime::run(async move { repo.recent_activity().await }).await.unwrap_or_default();
            let Some(home) = weak.upgrade() else { return };
            if home.state.borrow().request != request || items.is_empty() {
                return;
            }
            // 幅が足りなければ列を減らす（4列に決め打つと、右の欄を開いた 1280 の窓で窓より広くなり、右端が切れていた）
            let grid = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).homogeneous(true).min_children_per_line(2).max_children_per_line(4).column_spacing(8).row_spacing(8).build();
            for item in items.into_iter().take(8) {
                grid.append(&recent_tile(&home.app, item));
            }
            home.recent.set_child(Some(&grid));
        });
    }

    fn load_new_releases(self: &Rc<Self>, request: u64) {
        let (repo, weak) = (self.app.repo.clone(), Rc::downgrade(self));
        gtk::glib::spawn_future_local(async move {
            let releases = runtime::run(async move { repo.new_releases().await }).await.unwrap_or_default();
            let Some(home) = weak.upgrade() else { return };
            if home.state.borrow().request != request {
                return;
            }
            home.state.borrow_mut().new_releases = releases;
            home.show_new_releases();
            home.update_footer(request);
        });
    }

    /// 新作の棚（ホームに同じ新作の棚が来ていれば出さない）。
    fn show_new_releases(&self) {
        let st = self.state.borrow();
        if st.new_releases.is_empty() || st.selected.is_some() || self.podcast() || wave_core::music::releases::duplicates_new_releases(&st.new_releases, &st.first_shelves) {
            self.new_releases.set_child(None::<&gtk::Widget>);
            return;
        }
        if let Some(shelf) = wave_core::music::releases::new_releases_shelf(s::pages_new_releases(), st.new_releases.clone()) {
            self.new_releases.set_child(Some(&track::shelf(&self.app, &shelf.title, None, shelf.items)));
        }
    }

    /// 下の端に近づいた: 続きの棚を読む。
    fn load_more(self: &Rc<Self>) {
        let (request, ready) = {
            let st = self.state.borrow();
            (st.request, st.continuation.is_some() && !st.loading)
        };
        if !ready {
            return;
        }
        let this = self.clone();
        gtk::glib::spawn_future_local(async move {
            this.load_page(request).await;
            this.update_footer(request);
        });
    }

    /// 1ページ読んで棚を足す。読めたら true。
    async fn load_page(self: &Rc<Self>, request: u64) -> bool {
        let (continuation, params) = {
            let mut st = self.state.borrow_mut();
            if st.loading {
                return false;
            }
            st.loading = true;
            let params = if st.continuation.is_none() { st.selected.as_ref().map(|c| c.params.clone()) } else { None };
            (st.continuation.clone(), params)
        };
        if continuation.is_some() {
            self.footer.set_child(Some(&spinner()));
        }
        let repo = self.app.repo.clone();
        let (c, p) = (continuation.clone(), params.clone());
        let mut result = runtime::run(async move { repo.home(c.as_deref(), p.as_deref()).await }).await;
        // 起動直後はほかの読み込みと重なって時間切れになることがあるので、通信の失敗は1回だけやり直す
        if matches!(result, Err(wave_core::innertube::Failure::Network)) && self.state.borrow().request == request {
            let repo = self.app.repo.clone();
            let (c, p) = (continuation.clone(), params.clone());
            result = runtime::run(async move { repo.home(c.as_deref(), p.as_deref()).await }).await;
        }
        // ログインを受け付けてもらえなかったら、アカウントでも確かめてから「切れた」とする（ADR-0004）
        // ブラウザのログインなら、ブラウザが新しくした cookie に追いついてから1回だけ読み直す
        if matches!(result, Err(wave_core::innertube::Failure::NotLoggedIn))
            && self.app.repo.client().is_logged_in()
            && wave_desktop::browser_login::sync(self.app.repo.client()).await
            && self.state.borrow().request == request
        {
            let repo = self.app.repo.clone();
            let (c, p) = (continuation.clone(), params.clone());
            result = runtime::run(async move { repo.home(c.as_deref(), p.as_deref()).await }).await;
        }
        // 確かめ用: WAVE_DEMO_EXPIRED で、ログインが切れたときの画面を出す
        let demo_expired = std::env::var_os("WAVE_DEMO_EXPIRED").is_some();
        if demo_expired {
            result = Err(wave_core::innertube::Failure::NotLoggedIn);
        }
        let expired = demo_expired || if matches!(result, Err(wave_core::innertube::Failure::NotLoggedIn)) && self.app.repo.client().is_logged_in() {
            let repo = self.app.repo.clone();
            matches!(runtime::run(async move { repo.account().await }).await, Err(wave_core::innertube::Failure::NotLoggedIn))
        } else {
            false
        };
        let mut st = self.state.borrow_mut();
        st.loading = false;
        if st.request != request {
            return false;
        }
        let page = match result {
            Ok(page) => page,
            Err(e) => {
                eprintln!("home failed: {}", if expired { "login expired".to_string() } else { e.to_string() });
                if st.count == 0 {
                    st.failed = true;
                    st.expired = expired;
                }
                return false;
            }
        };
        let first = continuation.is_none();
        let podcast = self.podcast();
        if first && st.selected.is_none() && !podcast && !page.chips.is_empty() && st.chips != page.chips {
            st.chips = page.chips.clone();
            drop(st);
            self.render_chips();
            st = self.state.borrow_mut();
        }
        if first {
            st.first_shelves = page.shelves.clone();
        }
        let mut fresh = Vec::new();
        for shelf in page.shelves {
            // 音楽のホームにはポッドキャストの棚を、Podcast のホームにはポッドキャストの棚だけを出す
            if wave_core::music::releases::is_podcast_shelf(&shelf) != podcast {
                continue;
            }
            if st.seen.insert(wave_core::music::releases::shelf_key(&shelf)) {
                fresh.push(shelf);
            }
        }
        st.count += fresh.len();
        st.continuation = page.continuation;
        drop(st);
        for shelf in fresh {
            self.shelves.append(&track::shelf(&self.app, &shelf.title, shelf.strapline.as_deref(), shelf.items));
        }
        self.show_new_releases();
        true
    }

    /// 下の端: 読み込み中の印、読めなかったとき（新作も無いとき）は「もう一度読み込む」。
    fn update_footer(self: &Rc<Self>, request: u64) {
        let st = self.state.borrow();
        if st.request != request {
            return;
        }
        if st.loading {
            self.footer.set_child(Some(&spinner()));
        } else if st.failed && (st.expired || st.new_releases.is_empty()) {
            let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).halign(gtk::Align::Center).margin_top(24).build();
            column.append(&gtk::Label::builder().label(if st.expired { s::pages_your_sign_in_has_expired() } else { s::pages_couldnt_load_home() }).css_classes(["title-3"]).build());
            if st.expired {
                column.append(&gtk::Label::builder().label(s::pages_youtube_music_didnt_accept_your()).wrap(true).justify(gtk::Justification::Center).max_width_chars(40).css_classes(["dim-label"]).build());
                let relogin = gtk::Button::builder().label(s::pages_sign_in_again()).halign(gtk::Align::Center).css_classes(["suggested-action", "pill"]).build();
                relogin.connect_clicked(|_| crate::relogin());
                column.append(&relogin);
            }
            let retry = gtk::Button::builder().label(s::common_retry()).halign(gtk::Align::Center).css_classes(["pill"]).build();
            let weak = Rc::downgrade(self);
            retry.connect_clicked(move |_| {
                if let Some(home) = weak.upgrade() {
                    home.reload();
                }
            });
            column.append(&retry);
            self.footer.set_child(Some(&column));
        } else if self.podcast() && st.count == 0 && st.continuation.is_none() && self.new_episodes.child().is_none() && self.subscribed.child().is_none() && self.recommended.child().is_none() {
            // Podcast のホームに出すものが何も無い
            self.footer.set_child(Some(&gtk::Label::builder().label(s::home_podcast_empty()).wrap(true).justify(gtk::Justification::Center).margin_top(24).css_classes(["dim-label"]).build()));
        } else {
            self.footer.set_child(None::<&gtk::Widget>);
        }
    }
}

/// 最近聴いたものの格子の1枚（画像と名前。押すと開く）。
fn recent_tile(app: &Rc<App>, item: HomeItem) -> gtk::Widget {
    let row = gtk::Box::builder().spacing(12).height_request(56).css_classes(["recent-tile"]).build();
    row.set_overflow(gtk::Overflow::Hidden);
    row.append(&track::item_art(&item, 56));
    row.append(&gtk::Label::builder().label(track::item_title(&item)).xalign(0.0).wrap(true).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(1).hexpand(true).margin_end(12).css_classes(["heading"]).build());
    row.set_cursor_from_name(Some("pointer"));
    super::song_menu::add_card_menu(app, &row, item.clone(), true, None);
    let click = gtk::GestureClick::builder().button(1).build();
    let app = app.clone();
    click.connect_released(move |_, _, _, _| track::open_item(&app, &item));
    row.add_controller(click);
    row.upcast()
}

// MARK: 気分・ジャンル

/// 気分・ジャンルのタイルは、検索のページの「すべてをブラウズ」にある（Mac と同じ）。
pub fn moods(app: &Rc<App>) -> adw::NavigationPage {
    super::search::page(app, None)
}

/// 気分・ジャンルの1つのページ（ホームと同じ棚の並び）。
pub fn mood_category(app: &Rc<App>, title: &str, params: &str) -> adw::NavigationPage {
    let bin = holder();
    let app = app.clone();
    let target = bin.clone();
    let params = params.to_string();
    let heading = title.to_string();
    gtk::glib::spawn_future_local(async move {
        let repo = app.repo.clone();
        let lofi_titles = wave_desktop::lang::lofi_titles();
        let result = runtime::run(async move { repo.mood_category(&params, &lofi_titles).await }).await;
        let content: gtk::Widget = match result {
            Ok(home) if !home.shelves.is_empty() => {
                let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).margin_top(16).margin_bottom(32).margin_start(8).margin_end(8).build();
                let title = track::page_title(&heading);
                title.set_margin_start(8);
                column.append(&title);
                for shelf in home.shelves {
                    column.append(&track::shelf(&app, &shelf.title, shelf.strapline.as_deref(), shelf.items));
                }
                gtk::ScrolledWindow::builder().child(&column).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build().upcast()
            }
            Ok(_) => failure(s::pages_there_was_nothing_on_this()),
            Err(e) => failure(&s::pages_couldnt_load_it(&e)),
        };
        target.set_child(Some(&content));
    });
    page(title, "mood", &bin)
}

// MARK: 曲の一覧（ほかの画面から）

/// 曲の一覧（Claude の答えなど）。ダブルクリックで、その一覧をキューにしてその曲から鳴らす。
pub fn song_list(app: &Rc<App>, songs: Vec<Song>) -> gtk::ListBox {
    let shown = songs.clone();
    let app_c = app.clone();
    track::list(app, Row::numbered(songs), Columns::FULL, Rc::new(move |i| app_c.playback.play_list(shown.clone(), i)))
}

/// 検索のページ（search.rs）。
pub fn search(app: &Rc<App>, query: &str) -> adw::NavigationPage {
    super::search::page(app, Some(query))
}

// MARK: プレイリスト・アルバム

/// 何の一覧か。
#[derive(Clone)]
enum Source {
    Album,
    Playlist,
    /// 高く評価した曲のうち、そのアーティストのもの（名前）。
    LikedBy(String),
}

/// プレイリスト・アルバムのページの状態（Mac の CollectionModel と同じ）。
struct Collection {
    app: Rc<App>,
    id: String,
    source: Source,
    title: RefCell<String>,
    thumbnail: RefCell<Option<String>>,
    /// 読み込んだ全部の曲（元の並び）と、プレイリストの中の項目の ID。
    all: RefCell<Vec<(Song, Option<String>)>>,
    filter: RefCell<String>,
    kind: RefCell<Option<String>>,
    sort: Cell<(SortKey, bool)>,
    sortable: Cell<bool>,
    editable: Cell<bool>,
    loading: Cell<bool>,
    /// 一覧の「シャッフル再生」の指定。この一覧を流しているときは、キューのシャッフルの入り切りになる。
    generation: Cell<u64>,
    /// 今出している行（all の位置）。
    shown: RefCell<Vec<usize>>,
    error: RefCell<Option<String>>,
    /// アルバムの保存先（OLAK5uy_…）とライブラリに保存しているか。ログインしていなければ None で、保存のボタンを出さない。
    album_saved: Rc<RefCell<Option<(String, bool)>>>,
    // 部品
    header: adw::Bin,
    controls: gtk::Box,
    /// 操作の行の、アルバムの保存のボタンの場所（シャッフルの隣。読めてから入れる）。
    save_slot: adw::Bin,
    list_holder: gtk::Box,
    sort_label: gtk::Label,
    sort_list: gtk::ListBox,
    kind_chips: gtk::Box,
    spinner: adw::Spinner,
    play: gtk::Button,
    /// 一番下の「おすすめの曲」（自分のプレイリストだけ。YouTube Music の候補）。
    suggestions: gtk::Box,
}

/// 「ライブラリに保存」のアイコンのボタン（しおり。再生の列のシャッフル・ダウンロードと同じ丸い形。アルバムとポッドキャストの番組で使う）。
pub(super) fn save_icon_button() -> gtk::Button {
    gtk::Button::builder().valign(gtk::Align::Center).css_classes(["circular", "flat"]).build()
}

/// 保存のボタンの絵とツールチップを、保存しているかに合わせる（保存していればしおり、していなければ「＋」付きのしおり）。
pub(super) fn show_saved(button: &gtk::Button, saved: bool, save: &str, remove: &str) {
    button.set_icon_name(if saved { "user-bookmarks-symbolic" } else { "bookmark-new-symbolic" });
    button.set_tooltip_text(Some(if saved { remove } else { save }));
}

/// アルバムの「ライブラリに保存」のボタン。押すとすぐ表示を切り替え、書けなければ戻す（書いている間は押せない）。
fn album_save_button(app: &Rc<App>, state: Rc<RefCell<Option<(String, bool)>>>) -> gtk::Button {
    let button = save_icon_button();
    let show = {
        let (button, state) = (button.clone(), state.clone());
        move || {
            let saved = state.borrow().as_ref().is_some_and(|(_, saved)| *saved);
            show_saved(&button, saved, s::common_save_to_library(), s::common_remove_from_library());
        }
    };
    show();
    let app = app.clone();
    button.connect_clicked(move |button| {
        let Some((playlist_id, saved)) = state.borrow().clone() else { return };
        let target = !saved;
        *state.borrow_mut() = Some((playlist_id.clone(), target));
        show();
        button.set_sensitive(false);
        let (app, state, show, button) = (app.clone(), state.clone(), show.clone(), button.clone());
        gtk::glib::spawn_future_local(async move {
            let repo = app.repo.clone();
            let ok = runtime::run(async move { repo.set_playlist_saved(&playlist_id, target).await }).await.is_ok();
            button.set_sensitive(true);
            if ok {
                super::library::reload(&app);
            } else {
                if let Some((_, saved)) = state.borrow_mut().as_mut() {
                    *saved = !target;
                }
                show();
                app.toast(s::common_couldnt_change_your_library());
            }
        });
    });
    button
}

/// プレイリストのページ（LM は高く評価した曲）。
pub fn playlist(app: &Rc<App>, playlist_id: &str, title: &str) -> adw::NavigationPage {
    collection_page(app, playlist_id, title, Source::Playlist, None)
}

/// アルバムのページ。
pub fn album(app: &Rc<App>, browse_id: &str, title: &str) -> adw::NavigationPage {
    collection_page(app, browse_id, title, Source::Album, None)
}

fn collection_page(app: &Rc<App>, id: &str, title: &str, source: Source, songs: Option<Vec<Song>>) -> adw::NavigationPage {
    track::ensure_style();
    let sort_label = gtk::Label::builder().css_classes(["dim-label"]).build();
    let sort_list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["navigation-sidebar"]).build();
    let (_, kind_chips) = track::chip_row();
    let collection = Rc::new(Collection {
        app: app.clone(),
        id: id.to_string(),
        source,
        title: RefCell::new(title.to_string()),
        thumbnail: RefCell::default(),
        all: RefCell::default(),
        filter: RefCell::default(),
        kind: RefCell::default(),
        sort: Cell::new((SortKey::Custom, false)),
        sortable: Cell::new(false),
        editable: Cell::new(false),
        loading: Cell::new(true),
        generation: Cell::new(0),
        shown: RefCell::default(),
        error: RefCell::default(),
        album_saved: Rc::default(),
        header: adw::Bin::new(),
        controls: gtk::Box::builder().spacing(16).build(),
        save_slot: adw::Bin::builder().valign(gtk::Align::Center).build(),
        list_holder: gtk::Box::builder().orientation(gtk::Orientation::Vertical).build(),
        sort_label,
        sort_list,
        kind_chips,
        spinner: adw::Spinner::builder().width_request(18).height_request(18).build(),
        play: gtk::Button::builder().icon_name("media-playback-start-symbolic").tooltip_text(s::common_play()).valign(gtk::Align::Center).visible(false).css_classes(["circular", "suggested-action", "play-large"]).build(),
        suggestions: gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).margin_top(24).visible(false).build(),
    });
    collection.restore_order();
    let column = page_column();
    column.append(&collection.header);
    collection.build_controls();
    column.append(&collection.controls);
    collection.build_kind_chips();
    column.append(&collection.kind_chips);
    column.append(&collection.list_holder);
    column.append(&collection.suggestions);
    collection.render_header(None, None);
    match songs {
        Some(songs) => {
            if let Source::LikedBy(name) = &collection.source {
                collection.render_header(None, Some(format!("{name} • {}", lang::count_and_length(&songs))));
            }
            *collection.all.borrow_mut() = songs.into_iter().map(|s| (s, None)).collect();
            collection.loaded();
        }
        None => collection.load(),
    }
    let scroller = scrolling_column(&column);
    // 確かめ用: WAVE_DEMO_COLLECTION_SCROLL の px だけ、読み終わるころに下へ送る（大きな数なら一番下）
    if let Some(px) = std::env::var("WAVE_DEMO_COLLECTION_SCROLL").ok().and_then(|v| v.parse::<f64>().ok()) {
        let scroller = scroller.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_secs(10), move || scroller.vadjustment().set_value(px));
    }
    // 選んだ行で Return を押すと、その行から（一覧の中の検索の欄の Return は欄が使う）
    let page = page(title, if matches!(collection.source, Source::Album) { "album" } else { "playlist" }, &scroller);
    let keep = collection.clone();
    page.connect_destroy(move |_| {
        let _ = &keep;
    });
    page
}

impl Collection {
    fn is_album(&self) -> bool {
        matches!(self.source, Source::Album)
    }

    fn is_liked(&self) -> bool {
        self.id == LIKED_SONGS
    }

    fn restore_order(&self) {
        if self.is_album() {
            return;
        }
        if let Some(saved) = self.app.downloads.settings.borrow().playlist_orders.get(&self.id) {
            self.sort.set(collection::parse_order(saved));
        }
    }

    fn save_order(&self) {
        if self.is_album() || matches!(self.source, Source::LikedBy(_)) {
            return;
        }
        let (key, descending) = self.sort.get();
        let (id, value) = (self.id.clone(), collection::format_order(key, descending));
        self.app.downloads.update_settings(|s| {
            s.playlist_orders.insert(id, value);
        });
    }

    /// 頭（ジャケット・題・アルバムのアーティスト（押すとアーティストのページ）・補足）。
    fn render_header(&self, artists: Option<(String, Option<String>)>, detail: Option<String>) {
        let header = gtk::Box::builder().spacing(24).margin_top(12).build();
        if self.is_liked() || matches!(self.source, Source::LikedBy(_)) {
            header.append(&track::cover("liked", 220));
        } else {
            let art = images::square(220);
            art.load(self.thumbnail.borrow().as_deref(), 440);
            header.append(&art.root);
        }
        let info = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).valign(gtk::Align::End).hexpand(true).build();
        info.append(&gtk::Label::builder().label(if self.is_album() { s::sort_album() } else { s::common_playlist() }).xalign(0.0).build());
        info.append(&track::page_title(&self.title.borrow()));
        if let Some((names, id)) = artists {
            match id {
                Some(id) => {
                    let (app, name) = (self.app.clone(), names.clone());
                    info.append(&track::link(&names, move || app.push(artist(&app, &id, &name))));
                }
                None => info.append(&gtk::Label::builder().label(&names).xalign(0.0).css_classes(["heading"]).build()),
            }
        }
        if let Some(detail) = detail.filter(|d| !d.is_empty()) {
            info.append(&gtk::Label::builder().label(detail).xalign(0.0).wrap(true).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["dim-label"]).build());
        }
        // 保存のボタンは操作の行（シャッフルの隣）に置く
        if self.album_saved.borrow().is_some() {
            self.save_slot.set_child(Some(&album_save_button(&self.app, self.album_saved.clone())));
        } else {
            self.save_slot.set_child(None::<&gtk::Widget>);
        }
        header.append(&info);
        self.header.set_child(Some(&header));
    }

    /// 操作の行: 保存・ダウンロード・「…」（次に再生・キューに追加）、右に 🔍 と並べ替え、右端にシャッフル再生と再生（流しているときは一時停止）。
    /// 並びは iPhone・Android・Windows・Mac と同じ。シャッフルは押すとすぐ混ぜて頭から流す（入り切りではない）。
    fn build_controls(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        {
            let weak = weak.clone();
            self.play.connect_clicked(move |_| {
                let Some(c) = weak.upgrade() else { return };
                if c.app.playback.is_playing_source(&c.id) {
                    c.app.playback.toggle();
                } else {
                    c.play_from(0, false);
                }
            });
        }
        {
            let (playback, id) = (self.app.playback.clone(), self.id.clone());
            self.app.playback.watch(&self.play, move |play| track::set_play_icon(play, playback.is_playing_source(&id) && playback.player().is_playing()));
        }
        let shuffle = gtk::Button::builder().icon_name("media-playlist-shuffle-symbolic").tooltip_text(s::common_shuffle_play()).valign(gtk::Align::Center).css_classes(["circular", "flat"]).build();
        {
            let weak = weak.clone();
            shuffle.connect_clicked(move |_| {
                let Some(c) = weak.upgrade() else { return };
                c.play_from(0, true);
            });
        }
        self.controls.append(&self.save_slot);
        if !matches!(self.source, Source::LikedBy(_)) {
            self.controls.append(&self.download_button());
        }
        // 次に再生・キューに追加は「…」の中（Mac と同じ）
        let menu = gtk::gio::Menu::new();
        menu.append(Some(s::common_play_next()), Some("collection.next"));
        menu.append(Some(s::common_add_to_queue()), Some("collection.queue"));
        let actions = gtk::gio::SimpleActionGroup::new();
        for (name, next) in [("next", true), ("queue", false)] {
            let action = gtk::gio::SimpleAction::new(name, None);
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                let Some(c) = weak.upgrade() else { return };
                let songs = c.shown_songs();
                let count = songs.len();
                if next {
                    // 並びが保たれるよう、後ろから今の曲の直後へ入れる
                    for song in songs.into_iter().rev() {
                        c.app.playback.play_next(song);
                    }
                    c.app.toast(&s::pages_songs_will_play_next(count));
                } else {
                    for song in songs {
                        c.app.playback.add_to_queue(song);
                    }
                    c.app.toast(&s::common_added_songs_to_queue(count));
                }
            });
            actions.add_action(&action);
        }
        let more = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text(s::common_more()).menu_model(&menu).valign(gtk::Align::Center).css_classes(["circular", "flat"]).build();
        more.insert_action_group("collection", Some(&actions));
        self.controls.append(&more);
        self.spinner.set_valign(gtk::Align::Center);
        self.controls.append(&self.spinner);
        self.controls.append(&gtk::Box::builder().hexpand(true).build());
        // 一覧の中の検索（🔍 で開き、Esc で閉じる）
        let filter = gtk::SearchEntry::builder().placeholder_text(s::pages_search_in_this_list()).width_request(240).visible(false).valign(gtk::Align::Center).build();
        let find = gtk::Button::builder().icon_name("system-search-symbolic").tooltip_text(s::pages_search_in_this_list()).valign(gtk::Align::Center).css_classes(["flat", "circular"]).build();
        {
            let filter = filter.clone();
            let weak = weak.clone();
            find.connect_clicked(move |_| {
                let open = !filter.is_visible();
                filter.set_visible(open);
                if open {
                    filter.grab_focus();
                } else {
                    filter.set_text("");
                    if let Some(c) = weak.upgrade() {
                        *c.filter.borrow_mut() = String::new();
                        c.render();
                    }
                }
            });
        }
        {
            let weak = weak.clone();
            filter.connect_search_changed(move |entry| {
                if let Some(c) = weak.upgrade() {
                    *c.filter.borrow_mut() = entry.text().to_string();
                    c.render();
                }
            });
        }
        filter.connect_stop_search(|entry| {
            entry.set_text("");
            entry.set_visible(false);
        });
        self.controls.append(&find);
        self.controls.append(&filter);
        let popover = gtk::Popover::builder().child(&self.sort_list).build();
        let sort = gtk::MenuButton::builder().child(&self.sort_label).popover(&popover).tooltip_text(s::common_sort()).valign(gtk::Align::Center).css_classes(["flat"]).build();
        {
            let weak = weak.clone();
            self.sort_list.connect_row_activated(move |_, row| {
                popover.popdown();
                if let Some(c) = weak.upgrade() {
                    let choices = SortKey::choices(c.sortable.get());
                    if let Some(key) = choices.get(row.index().max(0) as usize) {
                        c.choose(*key);
                    }
                }
            });
        }
        self.controls.append(&sort);
        self.render_sort();
        // 右端にシャッフル再生と再生
        self.controls.append(&shuffle);
        self.controls.append(&self.play);
    }

    /// 曲の種類で絞るチップ（もう一度押すと外す）。
    fn build_kind_chips(self: &Rc<Self>) {
        while let Some(child) = self.kind_chips.first_child() {
            self.kind_chips.remove(&child);
        }
        let current = self.kind.borrow().clone();
        for (kind, label) in [(None, s::common_all()), (Some("MUSIC_VIDEO_TYPE_ATV"), s::common_songs()), (Some("MUSIC_VIDEO_TYPE_OMV"), "MV"), (Some("MUSIC_VIDEO_TYPE_UGC"), s::pages_other_videos_covers_live())] {
            let chip = track::chip(label, current.as_deref() == kind);
            let weak = Rc::downgrade(self);
            chip.connect_clicked(move |_| {
                let Some(c) = weak.upgrade() else { return };
                {
                    let mut k = c.kind.borrow_mut();
                    *k = if kind.is_none() || k.as_deref() == kind { None } else { kind.map(String::from) };
                }
                c.build_kind_chips();
                c.render();
            });
            self.kind_chips.append(&chip);
        }
    }

    fn render_sort(&self) {
        let (key, descending) = self.sort.get();
        self.sort_label.set_label(lang::sort_label(key));
        while let Some(row) = self.sort_list.row_at_index(0) {
            self.sort_list.remove(&row);
        }
        for choice in SortKey::choices(self.sortable.get()) {
            let row = adw::ActionRow::builder().title(lang::sort_label(choice)).activatable(true).build();
            if choice == key {
                let icon = if key == SortKey::Custom && !descending { "object-select-symbolic" } else if descending { "go-down-symbolic" } else { "go-up-symbolic" };
                row.add_suffix(&gtk::Image::from_icon_name(icon));
            }
            self.sort_list.append(&row);
        }
    }

    /// 同じ並べ方をもう一度選ぶと向きを変える。YouTube Music に並べてもらう並べ方に替えた・外したときは読み直す。
    fn choose(self: &Rc<Self>, key: SortKey) {
        let was_server = self.sort.get().0.server();
        let next = collection::choose(self.sort.get(), key);
        self.sort.set(next);
        self.save_order();
        self.render_sort();
        if matches!(self.source, Source::Playlist) && (was_server || next.0.server()) {
            self.load();
        } else {
            self.render();
        }
    }

    fn download_button(self: &Rc<Self>) -> gtk::Widget {
        let button = gtk::ToggleButton::builder().icon_name("folder-download-symbolic").tooltip_text(s::common_download()).valign(gtk::Align::Center).css_classes(["circular", "flat"]).build();
        let label = gtk::Label::builder().css_classes(["caption", "dim-label"]).valign(gtk::Align::Center).build();
        let row = gtk::Box::builder().spacing(6).build();
        row.append(&button);
        row.append(&label);
        let updating = Rc::new(Cell::new(false));
        {
            let (weak, button, updating) = (Rc::downgrade(self), button.clone(), updating.clone());
            self.app.downloads.watch(&label, move |label| {
                let Some(c) = weak.upgrade() else { return };
                let downloads = &c.app.downloads;
                let on = downloads.manifest().collection(&c.id).is_some();
                updating.set(true);
                button.set_active(on);
                updating.set(false);
                let ids: Vec<String> = c.all.borrow().iter().map(|(s, _)| s.video_id.clone()).collect();
                let done = ids.iter().filter(|v| downloads.state(v) == crate::downloads::SongState::Done).count();
                label.set_label(&if !on {
                    String::new()
                } else if done >= ids.len() {
                    s::common_downloaded().to_string()
                } else {
                    s::pages_of_songs(&done, &ids.len())
                });
                button.set_tooltip_text(Some(if on { s::common_remove_download() } else { s::common_download() }));
            });
        }
        let weak = Rc::downgrade(self);
        button.connect_toggled(move |b| {
            if updating.get() {
                return;
            }
            let Some(c) = weak.upgrade() else { return };
            if b.is_active() {
                if c.loading.get() || c.all.borrow().is_empty() {
                    updating.set(true);
                    b.set_active(false);
                    updating.set(false);
                    return;
                }
                let kind = if c.is_album() { wave_core::download::manifest::KIND_ALBUM } else if c.is_liked() { wave_core::download::manifest::KIND_LIKED } else { wave_core::download::manifest::KIND_PLAYLIST };
                let songs: Vec<Song> = c.all.borrow().iter().map(|(s, _)| s.clone()).collect();
                let thumbnail = if c.is_liked() { None } else { c.thumbnail.borrow().clone() };
                c.app.downloads.download_collection(kind, &c.id, &c.title.borrow(), thumbnail.as_deref(), songs);
            } else {
                // 解除は確かめてから（Mac と同じ）
                updating.set(true);
                b.set_active(true);
                updating.set(false);
                let dialog = adw::AlertDialog::builder().heading(s::pages_remove_download_question()).body(s::pages_this_removes_the_songs_from()).default_response("cancel").close_response("cancel").build();
                dialog.add_response("cancel", s::common_cancel());
                dialog.add_response("remove", s::pages_remove());
                dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
                let c2 = c.clone();
                dialog.connect_response(None, move |_, response| {
                    if response == "remove" {
                        c2.app.downloads.remove_collection(&c2.id);
                    }
                });
                dialog.present(c.app.window().as_ref());
            }
        });
        row.upcast()
    }

    /// 読み込む（プレイリストは届いたページから順に出す。読めなければ、取ってあれば取った曲を出す）。
    fn load(self: &Rc<Self>) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.all.borrow_mut().clear();
        *self.error.borrow_mut() = None;
        self.suggestions.set_visible(false);
        self.loading.set(true);
        self.spinner.set_visible(true);
        self.render();
        let this = self.clone();
        gtk::glib::spawn_future_local(async move {
            match this.source.clone() {
                Source::Album => this.load_album(generation).await,
                Source::Playlist => this.load_playlist(generation).await,
                Source::LikedBy(_) => {}
            }
            if this.generation.get() == generation {
                this.loaded();
            }
        });
    }

    fn loaded(self: &Rc<Self>) {
        self.loading.set(false);
        self.spinner.set_visible(false);
        if self.all.borrow().is_empty() && self.error.borrow().is_none() {
            *self.error.borrow_mut() = Some(s::pages_no_songs().into());
        }
        self.render();
        // 確かめ用: WAVE_DEMO_COLLECTION_FILTER の語で一覧の中を絞る
        if let Ok(text) = std::env::var("WAVE_DEMO_COLLECTION_FILTER") {
            *self.filter.borrow_mut() = text;
            self.render();
        }
    }

    async fn load_album(self: &Rc<Self>, generation: u64) {
        let (repo, id) = (self.app.repo.clone(), self.id.clone());
        let result = runtime::run(async move { repo.album(&id).await }).await;
        if self.generation.get() != generation {
            return;
        }
        match result {
            Ok(page) => {
                *self.title.borrow_mut() = page.title.clone();
                *self.thumbnail.borrow_mut() = page.thumbnail_url.clone();
                let detail = [page.subtitle.clone(), Some(lang::count_and_length(&page.songs))].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" • ");
                // アーティストは題の下に別の行で出す（押すとアーティストのページ）
                let artists = (!page.artists.is_empty()).then(|| {
                    let names = page.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
                    (names, page.artists.iter().find_map(|a| a.browse_id.clone()))
                });
                *self.album_saved.borrow_mut() = page.saved.zip(page.save_playlist_id.clone()).map(|(saved, id)| (id, saved));
                self.render_header(artists, Some(detail));
                *self.all.borrow_mut() = page.songs.into_iter().map(|s| (s, None)).collect();
            }
            Err(e) => {
                if !self.show_offline() {
                    *self.error.borrow_mut() = Some(s::pages_couldnt_load_the_album(&e));
                }
            }
        }
    }

    async fn load_playlist(self: &Rc<Self>, generation: u64) {
        let (key, descending) = self.sort.get();
        let order = match key {
            SortKey::Added => Some(wave_core::music::repository::order_params(wave_core::music::repository::ORDER_ADDED, descending)),
            SortKey::Published => Some(wave_core::music::repository::order_params(wave_core::music::repository::ORDER_PUBLISHED, descending)),
            _ => None,
        };
        let (repo, id) = (self.app.repo.clone(), self.id.clone());
        let o = order.clone();
        let first = runtime::run(async move { repo.playlist_in_order(&id, None, o.as_deref()).await }).await;
        if self.generation.get() != generation {
            return;
        }
        let first = match first {
            Ok(page) => page,
            Err(e) => {
                if !self.show_offline() {
                    *self.error.borrow_mut() = Some(match e {
                        wave_core::innertube::Failure::NotLoggedIn => s::pages_sign_in_to_see_this().into(),
                        e => s::pages_couldnt_load_the_playlist(&e),
                    });
                }
                return;
            }
        };
        self.editable.set(first.editable);
        self.sortable.set(first.sortable);
        // 並べ替えられないプレイリストでは、YouTube Music に並べてもらう並べ方は選べない
        if !first.sortable && self.sort.get().0.server() {
            self.sort.set((SortKey::Custom, false));
        }
        self.render_sort();
        // 高く評価した曲は、YouTube の題（「高く評価した音楽」）ではなく、ライブラリの行と同じアプリの名前のまま
        if let Some(title) = first.title.clone().filter(|t| !t.is_empty() && !self.is_liked()) {
            *self.title.borrow_mut() = title;
        }
        if first.thumbnail_url.is_some() {
            *self.thumbnail.borrow_mut() = first.thumbnail_url.clone();
        }
        let subtitle = first.subtitle.clone();
        let suggestions = first.suggestions_continuation.clone().filter(|_| first.editable && !self.is_liked());
        self.render_header(None, subtitle.clone());
        self.append_entries(first.songs.into_iter().zip(first.set_video_ids.into_iter().chain(std::iter::repeat(None))).collect());
        // 届いたページから順に出す
        let mut token = first.continuation;
        for _ in 0..100 {
            let Some(t) = token.clone() else { break };
            let (repo, id) = (self.app.repo.clone(), self.id.clone());
            let tok = t.clone();
            let Ok(next) = runtime::run(async move { repo.playlist(&id, Some(&tok)).await }).await else { break };
            if self.generation.get() != generation {
                return;
            }
            self.append_entries(next.songs.into_iter().zip(next.set_video_ids.into_iter().chain(std::iter::repeat(None))).collect());
            token = next.continuation.filter(|n| *n != t);
        }
        // サーバーの補足（曲数・時間を含む）があればそれを出す。無ければ読めた曲から数える
        if subtitle.is_none() {
            let songs: Vec<Song> = self.all.borrow().iter().map(|(s, _)| s.clone()).collect();
            self.render_header(None, Some(lang::count_and_length(&songs)));
        }
        // 最後のページまで読んでから、一番下におすすめの曲を出す
        if let Some(token) = suggestions {
            self.load_suggestions(token, generation);
        }
    }

    /// おすすめの曲（YouTube Music の候補）を読んで出す。token は最初のページの続きか、前の候補の「更新」。
    fn load_suggestions(self: &Rc<Self>, token: String, generation: u64) {
        let this = self.clone();
        gtk::glib::spawn_future_local(async move {
            let repo = this.app.repo.clone();
            let result = runtime::run(async move { repo.playlist_suggestions(&token).await }).await;
            if this.generation.get() != generation {
                return;
            }
            match result {
                Ok(Some(found)) if !found.songs.is_empty() => this.render_suggestions(found.songs, found.reload, generation),
                // 候補が無い・読めないときは出さない
                _ => this.suggestions.set_visible(false),
            }
        });
    }

    fn render_suggestions(self: &Rc<Self>, songs: Vec<Song>, reload: Option<String>, generation: u64) {
        while let Some(child) = self.suggestions.first_child() {
            self.suggestions.remove(&child);
        }
        let head = gtk::Box::builder().spacing(8).build();
        let titles = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        titles.append(&gtk::Label::builder().label(s::pages_recommended_songs()).xalign(0.0).css_classes(["title-3"]).build());
        titles.append(&gtk::Label::builder().label(s::pages_songs_that_fit_this_playlist()).xalign(0.0).css_classes(["caption", "dim-label"]).build());
        head.append(&titles);
        if let Some(token) = reload {
            let refresh = gtk::Button::builder().label(s::pages_refresh()).valign(gtk::Align::Center).css_classes(["pill"]).build();
            let weak = Rc::downgrade(self);
            refresh.connect_clicked(move |b| {
                b.set_sensitive(false);
                if let Some(c) = weak.upgrade() {
                    c.load_suggestions(token.clone(), generation);
                }
            });
            head.append(&refresh);
        }
        self.suggestions.append(&head);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list-separate", "suggestion-list"]).margin_top(8).build();
        for song in songs {
            let row = gtk::ListBoxRow::builder().activatable(true).build();
            let line = gtk::Box::builder().spacing(12).margin_top(6).margin_bottom(6).margin_start(8).margin_end(8).build();
            let art = images::square(44);
            art.load(song.thumbnail_url.as_deref(), 88);
            line.append(&art.root);
            let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).hexpand(true).build();
            text.append(&gtk::Label::builder().label(&song.title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build());
            text.append(&gtk::Label::builder().label(song.subtitle()).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["caption", "dim-label"]).build());
            line.append(&text);
            let add = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text(s::pages_add_to_this_playlist()).valign(gtk::Align::Center).css_classes(["flat", "circular"]).build();
            line.append(&add);
            row.set_child(Some(&line));
            {
                let (weak, song, row_c) = (Rc::downgrade(self), song.clone(), row.clone());
                add.connect_clicked(move |b| {
                    let Some(c) = weak.upgrade() else { return };
                    b.set_sensitive(false);
                    c.add_suggestion(song.clone(), row_c.clone(), b.clone());
                });
            }
            {
                let (app, song) = (self.app.clone(), song.clone());
                row.connect_activate(move |_| app.playback.play_list(vec![song.clone()], 0));
            }
            list.append(&row);
        }
        list.connect_row_activated(|_, row| row.emit_activate());
        self.suggestions.append(&list);
        self.suggestions.set_visible(true);
    }

    /// 候補の曲をこのプレイリストに足す（候補は入っていない曲なので重複は確かめない）。足したら候補から外し、曲の並びの最後に出す。
    fn add_suggestion(self: &Rc<Self>, song: Song, row: gtk::ListBoxRow, button: gtk::Button) {
        let this = self.clone();
        gtk::glib::spawn_future_local(async move {
            let (repo, id, video) = (this.app.repo.clone(), this.id.clone(), song.video_id.clone());
            let result = runtime::run(async move { repo.add_to_playlist(&id, &video, true).await }).await;
            if result == wave_core::music::models::AddToPlaylistResult::Added {
                if let Some(list) = row.parent().and_downcast::<gtk::ListBox>() {
                    list.remove(&row);
                }
                this.append_entries(vec![(song.clone(), None)]);
                this.app.toast(&s::common_added_to(&this.title.borrow()));
            } else {
                button.set_sensitive(true);
                this.app.toast(s::common_couldnt_add_it());
            }
        });
    }

    /// 届いた曲を足す。絞り込み・並べ替えをしていなければ、行を後ろに足すだけにする（長いプレイリストで出し直さない）。
    fn append_entries(self: &Rc<Self>, entries: Vec<(Song, Option<String>)>) {
        let plain = self.filter.borrow().trim().is_empty() && self.kind.borrow().is_none() && self.sort.get() == (SortKey::Custom, false) && !self.shown.borrow().is_empty();
        let start = self.all.borrow().len();
        self.all.borrow_mut().extend(entries);
        if !plain {
            self.render();
            return;
        }
        let end = self.all.borrow().len();
        let rows = self.rows_for(&(start..end).collect::<Vec<_>>());
        if let Some(list) = self.list_holder.last_child().and_downcast::<gtk::ListBox>() {
            track::append(&self.app, &list, rows, self.columns());
            self.shown.borrow_mut().extend(start..end);
        } else {
            self.render();
        }
    }

    /// 読めなかったとき、取ってあれば取った曲を出す（通信なしでも開ける）。出したら true。
    fn show_offline(&self) -> bool {
        let Some(c) = self.app.downloads.manifest().collection(&self.id).cloned() else { return false };
        if c.songs.is_empty() {
            return false;
        }
        *self.title.borrow_mut() = c.title.clone();
        *self.thumbnail.borrow_mut() = c.thumbnail_url.clone();
        self.render_header(None, Some(format!("{} • {}", s::common_downloaded(), lang::songs(c.songs.len()))));
        *self.all.borrow_mut() = c.songs.into_iter().map(|s| (s, None)).collect();
        true
    }

    fn columns(&self) -> Columns {
        if self.is_album() { Columns::ALBUM } else { Columns::FULL }
    }

    fn rows_for(self: &Rc<Self>, indices: &[usize]) -> Vec<Row> {
        let all = self.all.borrow();
        let editable = self.editable.get() && !self.is_liked();
        indices
            .iter()
            .filter_map(|&i| {
                let (song, set_id) = all.get(i)?.clone();
                // 自分のプレイリストなら、曲のメニューから外せる
                let removal = set_id.filter(|_| editable).map(|set_video_id| {
                    let weak = Rc::downgrade(self);
                    let removed = set_video_id.clone();
                    super::song_menu::Removal {
                        playlist_id: self.id.clone(),
                        set_video_id,
                        on_removed: Rc::new(move || {
                            if let Some(c) = weak.upgrade() {
                                c.all.borrow_mut().retain(|(_, s)| s.as_deref() != Some(removed.as_str()));
                                c.render();
                            }
                        }),
                    }
                });
                Some(Row { number: i + 1, song, removal })
            })
            .collect()
    }

    /// 絞り込みと並べ替えを当てて、一覧を出し直す。
    fn render(self: &Rc<Self>) {
        while let Some(child) = self.list_holder.first_child() {
            self.list_holder.remove(&child);
        }
        let songs: Vec<Song> = self.all.borrow().iter().map(|(s, _)| s.clone()).collect();
        let (key, descending) = self.sort.get();
        let shown = collection::arrange(&songs, &self.filter.borrow(), self.kind.borrow().as_deref(), key, descending);
        self.play.set_visible(!shown.is_empty());
        *self.shown.borrow_mut() = shown.clone();
        if songs.is_empty() {
            if let Some(error) = self.error.borrow().as_deref().filter(|_| !self.loading.get()) {
                self.list_holder.append(&gtk::Label::builder().label(error).xalign(0.0).margin_top(24).css_classes(["dim-label"]).build());
            }
            return;
        }
        self.list_holder.append(&track::header(self.columns()));
        if shown.is_empty() {
            self.list_holder.append(&gtk::Label::builder().label(s::pages_no_matching_songs()).margin_top(24).css_classes(["dim-label"]).build());
            return;
        }
        let rows = self.rows_for(&shown);
        let weak = Rc::downgrade(self);
        let list = track::list(&self.app, rows, self.columns(), Rc::new(move |position| {
            if let Some(c) = weak.upgrade() {
                c.play_from(position, false);
            }
        }));
        self.list_holder.append(&list);
    }

    fn shown_songs(&self) -> Vec<Song> {
        let all = self.all.borrow();
        self.shown.borrow().iter().filter_map(|&i| all.get(i).map(|(s, _)| s.clone())).collect()
    }

    /// 出ている並びで、position の行から流す（shuffle ならシャッフルを入れて）。
    fn play_from(&self, position: usize, shuffle: bool) {
        let songs = self.shown_songs();
        if songs.is_empty() {
            return;
        }
        if shuffle {
            self.app.playback.play_shuffled(songs, Some(self.id.clone()));
        } else {
            self.app.playback.play_list_from(songs, position, Some(self.id.clone()));
        }
    }
}

// MARK: アーティスト

/// アーティストのページ（Mac と同じ並び: 頭に写真・名前・登録、再生とシャッフル、ライブ・お知らせ、人気、すべての曲、高く評価した曲、
/// 新作（曲も含めて NEW の印）・アルバムの棚・動画の棚）。再生は人気の曲から流し、「すべての曲」を読めたら後ろに足す。
pub fn artist(app: &Rc<App>, browse_id: &str, name: &str) -> adw::NavigationPage {
    track::ensure_style();
    let bin = holder();
    let (app, target, id) = (app.clone(), bin.clone(), browse_id.to_string());
    let artist_id = id.clone();
    gtk::glib::spawn_future_local(async move {
        let repo = app.repo.clone();
        let content: gtk::Widget = match runtime::run(async move { repo.artist(&id).await }).await {
            Ok(page) => {
                let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(16).margin_top(20).margin_bottom(32).margin_start(12).margin_end(12).build();
                // 頭: 丸い写真・名前・登録
                let header = gtk::Box::builder().spacing(24).margin_start(12).build();
                let art = images::square(200);
                art.add_css_class("round");
                art.load(page.thumbnail_url.as_deref(), 400);
                header.append(&art.root);
                let info = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).valign(gtk::Align::End).hexpand(true).build();
                info.append(&gtk::Label::builder().label(s::sort_artist()).xalign(0.0).build());
                info.append(&track::page_title(&page.name));
                header.append(&info);
                if let Some(channel_id) = page.channel_id.clone().filter(|_| app.repo.client().is_logged_in()) {
                    header.append(&subscribe_button(&app, channel_id, page.subscribed));
                }
                column.append(&header);
                // 右端にシャッフル再生（押すとすぐ混ぜて流す）と再生（iPhone・Android・Windows・Mac と同じ並び）
                let controls = gtk::Box::builder().spacing(16).margin_end(12).halign(gtk::Align::End).build();
                let top = page.top_songs.clone();
                let all_songs = page.all_songs_playlist_id.clone();
                let play = gtk::Button::builder().icon_name("media-playback-start-symbolic").tooltip_text(s::common_play()).visible(!top.is_empty()).css_classes(["circular", "suggested-action", "play-large"]).build();
                {
                    let (app, id, top, all_songs) = (app.clone(), artist_id.clone(), top.clone(), all_songs.clone());
                    play.connect_clicked(move |_| {
                        if app.playback.is_playing_source(&id) {
                            app.playback.toggle();
                        } else {
                            app.playback.play_artist(&id, top.clone(), 0, false, all_songs.clone());
                        }
                    });
                }
                {
                    let (playback, id) = (app.playback.clone(), artist_id.clone());
                    app.playback.watch(&play, move |play| track::set_play_icon(play, playback.is_playing_source(&id) && playback.player().is_playing()));
                }
                let shuffle = gtk::Button::builder().icon_name("media-playlist-shuffle-symbolic").tooltip_text(s::common_shuffle_play()).visible(!top.is_empty()).valign(gtk::Align::Center).css_classes(["circular", "flat"]).build();
                {
                    let (app, id, top, all_songs) = (app.clone(), artist_id.clone(), top.clone(), all_songs.clone());
                    shuffle.connect_clicked(move |_| app.playback.play_artist(&id, top.clone(), 0, true, all_songs.clone()));
                }
                controls.append(&shuffle);
                controls.append(&play);
                column.append(&controls);
                // ライブ・お知らせ（チャンネルの投稿のうち、1年以内のライブ・ツアーの告知）。読めたら差し込む
                let live = gtk::Box::new(gtk::Orientation::Vertical, 0);
                column.append(&live);
                let channel_id = page.channel_id.clone().or_else(|| artist_id.starts_with("UC").then(|| artist_id.clone()));
                if let Some(channel_id) = channel_id {
                    show_live_posts(&app, channel_id, &live);
                }
                if !top.is_empty() {
                    let popular = gtk::Box::builder().orientation(gtk::Orientation::Vertical).margin_start(12).margin_end(12).build();
                    popular.append(&gtk::Label::builder().label(s::pages_popular()).xalign(0.0).margin_bottom(4).css_classes(["title-2"]).build());
                    let (app_c, id, top_c, all_c) = (app.clone(), artist_id.clone(), top.clone(), all_songs.clone());
                    popular.append(&track::list(&app, Row::numbered(top.clone()), Columns::FULL, Rc::new(move |i| app_c.playback.play_artist(&id, top_c.clone(), i, false, all_c.clone()))));
                    column.append(&popular);
                }
                if let Some(all) = all_songs.clone() {
                    let title = s::pages_all_songs(&page.name);
                    let app_c = app.clone();
                    let link = track::link(s::pages_see_all_songs(), move || app_c.push(playlist(&app_c, &all, &title)));
                    link.set_margin_start(12);
                    column.append(&link);
                }
                if app.repo.client().is_logged_in() {
                    column.append(&liked_by_artist(&app, &artist_id, &page.name));
                }
                // 新作（登録したアーティストの見張りで見つけたもの。今のページから消えたものは出さない。曲も含めて NEW の印）を先頭に
                let year = gtk::glib::DateTime::now_local().map(|d| d.year()).ok();
                let releases: Vec<HomeItem> = wave_core::music::releases::listed(&app.releases.recent(), &artist_id, &page, year, None)
                    .into_iter()
                    .filter(|r| r.artist_id == artist_id)
                    .filter_map(|r| wave_core::music::releases::release_item(&r, now_ms(), s::home_suspicious_source()))
                    .collect();
                if !releases.is_empty() {
                    column.append(&track::shelf(&app, s::pages_new_releases(), None, releases));
                }
                for shelf in page.album_shelves {
                    column.append(&track::shelf(&app, &shelf.title, None, shelf.albums.into_iter().map(HomeItem::Album).collect()));
                }
                if !page.videos.is_empty() {
                    column.append(&track::shelf(&app, s::pages_videos(), None, page.videos.into_iter().map(HomeItem::Song).collect()));
                }
                let scrolled = gtk::ScrolledWindow::builder().child(&clamp(&column)).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
                // 確かめ用: WAVE_DEMO_ARTIST_SCROLL の px だけ、読み終わるころに下へ送る
                if let Some(px) = std::env::var("WAVE_DEMO_ARTIST_SCROLL").ok().and_then(|v| v.parse::<f64>().ok()) {
                    let scrolled = scrolled.clone();
                    gtk::glib::timeout_add_local_once(std::time::Duration::from_secs(8), move || scrolled.vadjustment().set_value(px));
                }
                scrolled.upcast()
            }
            Err(e) => failure(&s::pages_couldnt_load_the_artist(&e)),
        };
        target.set_child(Some(&content));
    });
    page(name, "artist", &bin)
}

/// 登録のボタン。登録していなければ色付き、登録済みなら控えめに。書けたら表示を変える（楽観的に変えない）。登録しているか分からなければ押せない。
fn subscribe_button(app: &Rc<App>, channel_id: String, subscribed: Option<bool>) -> gtk::Widget {
    let button = gtk::Button::builder().valign(gtk::Align::End).css_classes(["pill"]).build();
    let state = Rc::new(Cell::new(subscribed));
    let show = {
        let (button, state) = (button.clone(), state.clone());
        move |busy: bool| {
            let on = state.get() == Some(true);
            button.set_label(if on { s::pages_subscribed() } else { s::pages_subscribe() });
            if on { button.remove_css_class("suggested-action") } else { button.add_css_class("suggested-action") }
            button.set_sensitive(!busy && state.get().is_some());
        }
    };
    show(false);
    let app = app.clone();
    button.connect_clicked(move |_| {
        let Some(current) = state.get() else { return };
        let target = !current;
        show(true);
        let (app, state, show, channel_id) = (app.clone(), state.clone(), show.clone(), channel_id.clone());
        gtk::glib::spawn_future_local(async move {
            let repo = app.repo.clone();
            let result = runtime::run(async move { repo.set_subscribed(&channel_id, target).await }).await;
            eprintln!("artist subscribe target={target} ok={}", result.is_ok());
            match result {
                Ok(()) => state.set(Some(target)),
                Err(_) => app.toast(s::pages_couldnt_change_your_subscription()),
            }
            show(false);
        });
    });
    button.upcast()
}

/// チャンネルの投稿のうち、ライブ・ツアーの告知らしいものを横に並べて slot に入れる（押すと YouTube の投稿を開く。6件まで）。
fn show_live_posts(app: &Rc<App>, channel_id: String, slot: &gtk::Box) {
    let (repo, slot) = (app.repo.clone(), slot.clone());
    gtk::glib::spawn_future_local(async move {
        let result = runtime::run(async move { repo.artist_posts(&channel_id).await }).await;
        let count = result.as_ref().map(Vec::len).ok();
        let posts: Vec<_> = result.map(wave_core::music::artist::live_news).unwrap_or_default().into_iter().take(6).collect();
        eprintln!("artist posts ok={} posts={count:?} live={}", count.is_some(), posts.len());
        if posts.is_empty() {
            return;
        }
        let column = gtk::Box::new(gtk::Orientation::Vertical, 8);
        column.append(&gtk::Label::builder().label(s::pages_live_news()).xalign(0.0).margin_start(12).css_classes(["title-2"]).build());
        let row = gtk::Box::builder().spacing(12).margin_start(12).margin_end(12).valign(gtk::Align::Start).build();
        for post in posts {
            row.append(&live_post_card(post));
        }
        column.append(&gtk::ScrolledWindow::builder().child(&row).vscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).build());
        slot.append(&column);
    });
}

const POST_WIDTH: i32 = 260;

/// 告知のカード（画像・本文・投稿の時期）。
fn live_post_card(post: wave_core::music::models::ArtistPost) -> gtk::Widget {
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).width_request(POST_WIDTH - 24).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).build();
    if let Some(url) = post.image_url.as_deref().filter(|u| u.starts_with("https://")) {
        // 枠の大きさを決めて画像を重ね、横長・縦長でも枠は変えない
        let frame = gtk::Box::builder().width_request(POST_WIDTH - 24).height_request(140).css_classes(["artwork", "artwork-frame"]).build();
        let picture = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).css_classes(["artwork"]).build();
        picture.set_overflow(gtk::Overflow::Hidden);
        let overlay = gtk::Overlay::builder().child(&frame).build();
        overlay.add_overlay(&picture);
        overlay.set_clip_overlay(&picture, true);
        let target = picture.clone();
        images::texture(url, 520, move |texture| target.set_paintable(Some(&texture)));
        body.append(&overlay);
    }
    // 6行で切る。Pango の行の上限は段落ごとなので、改行を段落の中の改行（U+2028）にして本文全体を6行にする
    let text = post.text.trim().replace("\r\n", "\n").replace(['\r', '\n'], "\u{2028}");
    body.append(&gtk::Label::builder().label(&text).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(6).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(1).build());
    if let Some(published) = post.published_text.as_deref() {
        body.append(&gtk::Label::builder().label(published).xalign(0.0).css_classes(["caption", "dim-label"]).build());
    }
    // 長い本文でカードが横に伸びないよう、幅の上限を決める
    let clamp = adw::Clamp::builder().child(&body).maximum_size(POST_WIDTH).tightening_threshold(POST_WIDTH).build();
    let button = gtk::Button::builder().child(&clamp).css_classes(["card"]).halign(gtk::Align::Start).valign(gtk::Align::Start).tooltip_text(s::pages_open_in_youtube()).build();
    let url = post.url();
    button.connect_clicked(move |_| gtk::UriLauncher::new(&url).launch(None::<&gtk::Window>, None::<&gtk::gio::Cancellable>, |_| {}));
    button.upcast()
}

/// 高く評価した曲のうち、このアーティストのもの（数の行。押すとその曲の一覧）。読むまでは「確かめています…」、無ければ出さない。
fn liked_by_artist(app: &Rc<App>, browse_id: &str, name: &str) -> gtk::Widget {
    let row = gtk::Box::builder().spacing(16).margin_start(12).build();
    row.append(&track::cover("liked", 56));
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).spacing(2).build();
    text.append(&gtk::Label::builder().label(s::common_liked_music()).xalign(0.0).css_classes(["heading"]).build());
    let count = gtk::Label::builder().label(s::common_checking_ellipsis()).xalign(0.0).css_classes(["caption", "dim-label"]).build();
    text.append(&count);
    row.append(&text);
    row.set_cursor_from_name(Some("pointer"));
    let found: Rc<RefCell<Option<Vec<Song>>>> = Rc::default();
    {
        let (app, found, name) = (app.clone(), found.clone(), name.to_string());
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            if let Some(songs) = found.borrow().clone() {
                app.push(liked_songs_page(&app, &name, songs));
            }
        });
        row.add_controller(click);
    }
    let (app, browse_id, name, weak) = (app.clone(), browse_id.to_string(), name.to_string(), row.downgrade());
    gtk::glib::spawn_future_local(async move {
        let repo = app.repo.clone();
        let result = runtime::run(async move { repo.liked_songs().await }).await;
        let Some(row) = weak.upgrade() else { return };
        let Ok((songs, complete)) = result else {
            row.set_visible(false);
            return;
        };
        let mine = wave_core::music::artist::songs_by_artist(&songs, Some(&browse_id), &name);
        eprintln!("artist liked songs={} mine={} complete={complete}", songs.len(), mine.len());
        row.set_visible(!mine.is_empty());
        count.set_label(&if complete { s::pages_artist_song_count(mine.len(), &name) } else { s::pages_artist_song_count_more(&mine.len(), &name) });
        *found.borrow_mut() = Some(mine);
    });
    row.upcast()
}

/// 高く評価した曲のうち、そのアーティストのもの（プレイリストのページと同じ形）。
fn liked_songs_page(app: &Rc<App>, name: &str, songs: Vec<Song>) -> adw::NavigationPage {
    let page = collection_page(app, &format!("liked-by:{name}"), s::common_liked_music(), Source::LikedBy(name.to_string()), Some(songs.clone()));
    page.set_title(&s::pages_liked_music(&name));
    page.set_tag(Some("liked-by-artist"));
    page
}

// MARK: ダウンロード

/// ダウンロードのページ（Mac と同じ並び）: 頭（使っている容量・進み具合・すべて削除）→ スマートダウンロード（入り切り・曲数・分類のチップ・
/// まとめて再生・シャッフル再生・曲）→ プレイリスト・アルバム → 曲 → エピソード。取り終えていない曲は薄く出す。
pub fn downloads(app: &Rc<App>) -> adw::NavigationPage {
    track::ensure_style();
    let column = page_column();
    let header = gtk::Box::builder().spacing(24).build();
    header.append(&track::cover("downloads", 160));
    let info = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).valign(gtk::Align::End).hexpand(true).build();
    info.append(&track::page_title(s::common_downloads()));
    let status = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label"]).build();
    info.append(&status);
    let progress = gtk::ProgressBar::builder().width_request(320).halign(gtk::Align::Start).visible(false).build();
    info.append(&progress);
    let clear = gtk::Button::builder().label(s::common_delete_all()).halign(gtk::Align::Start).margin_top(4).css_classes(["destructive-action", "pill"]).build();
    info.append(&clear);
    header.append(&info);
    column.append(&header);
    {
        let app = app.clone();
        clear.connect_clicked(move |_| {
            let dialog = adw::AlertDialog::builder().heading(s::common_delete_all_downloads_question()).body(s::common_this_removes_all_songs_and()).default_response("cancel").close_response("cancel").build();
            dialog.add_response("cancel", s::common_cancel());
            dialog.add_response("remove", s::common_delete_all());
            dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
            let app_c = app.clone();
            dialog.connect_response(None, move |_, response| {
                if response == "remove" {
                    app_c.downloads.clear();
                    app_c.toast(s::pages_all_downloads_deleted());
                }
            });
            dialog.present(app.window().as_ref());
        });
    }
    // 頭の行は変わるたびに、中身は目録が変わったときだけ出し直す
    {
        let (app, progress) = (app.clone(), progress.clone());
        app.downloads.clone().watch(&status, move |status| {
            let downloads = &app.downloads;
            let wanted = downloads.manifest().wanted_songs();
            let pending: Vec<&Song> = wanted.iter().filter(|s| downloads.state(&s.video_id) != crate::downloads::SongState::Done).collect();
            let mut text = format!("{}{}", s::common_storage_used_label(), crate::downloads::format_bytes(downloads.total_bytes()));
            let active = downloads.progress.lock().unwrap().clone();
            progress.set_visible(false);
            if !pending.is_empty() {
                text.push_str(&s::pages_left(&pending.len()));
                if !downloads.network_allows() {
                    text.push_str(if downloads.online() { s::common_waiting_for_wi_fi_or() } else { s::common_waiting_for_a_network() });
                } else if let Some((id, got, total)) = active {
                    let title = wanted.iter().find(|s| s.video_id == id).map(|s| s.title.clone()).unwrap_or_default();
                    let percent = if total > 0 { got * 100 / total } else { 0 };
                    text.push_str(&s::common_downloading(&title, &percent));
                    progress.set_visible(true);
                    progress.set_fraction(if total > 0 { got as f64 / total as f64 } else { 0.0 });
                } else {
                    text.push_str(s::common_waiting());
                }
            }
            status.set_label(&text);
        });
    }
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).build();
    column.append(&body);
    let category: Rc<Cell<Option<wave_core::download::smart::SmartCategory>>> = Rc::default();
    let signature: Rc<RefCell<String>> = Rc::default();
    let render: Rc<RefCell<Option<Rc<dyn Fn(bool)>>>> = Rc::default();
    let render_fn: Rc<dyn Fn(bool)> = {
        let (app, body, category, signature, render) = (app.clone(), body.clone(), category.clone(), signature.clone(), Rc::downgrade(&render));
        Rc::new(move |force: bool| {
            let downloads = &app.downloads;
            let manifest = downloads.manifest();
            let settings = downloads.settings.borrow().clone();
            let done = |id: &str| downloads.state(id) == crate::downloads::SongState::Done;
            let sig = format!(
                "{}|{}|{}|{:?}|{}|{}|{}",
                settings.smart_downloads,
                settings.smart_download_count,
                manifest.collections.iter().map(|c| format!("{}:{}", c.id, c.songs.iter().filter(|s| done(&s.video_id)).count())).collect::<Vec<_>>().join(","),
                category.get(),
                manifest.singles.iter().map(|s| format!("{}{}", s.song.video_id, done(&s.song.video_id))).collect::<String>(),
                manifest.smart.iter().map(|t| format!("{}{}", t.song.video_id, done(&t.song.video_id))).collect::<String>(),
                manifest.collections.len()
            );
            if !force && *signature.borrow() == sig {
                return;
            }
            *signature.borrow_mut() = sig;
            while let Some(child) = body.first_child() {
                body.remove(&child);
            }
            // スマートダウンロード
            body.append(&section_title(s::common_smart_downloads()));
            let smart_row = gtk::Box::builder().spacing(16).build();
            let texts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).spacing(2).build();
            texts.append(&gtk::Label::builder().label(s::pages_automatically_download_songs_youre_likely()).xalign(0.0).build());
            texts.append(&gtk::Label::builder().label(s::pages_picks_from_songs_you_play()).xalign(0.0).wrap(true).css_classes(["caption", "dim-label"]).build());
            smart_row.append(&texts);
            if settings.smart_downloads {
                let labels: Vec<String> = wave_core::download::smart::COUNTS.iter().map(|c| lang::songs(*c as usize)).collect();
                let model = gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>());
                let count = gtk::DropDown::builder().model(&model).valign(gtk::Align::Center).selected(wave_core::download::smart::COUNTS.iter().position(|c| *c == settings.smart_download_count).unwrap_or(1) as u32).build();
                let app_c = app.clone();
                count.connect_selected_notify(move |d| {
                    if let Some(value) = wave_core::download::smart::COUNTS.get(d.selected() as usize).copied() {
                        app_c.downloads.update_settings(|s| s.smart_download_count = value);
                    }
                });
                smart_row.append(&count);
            }
            let switch = gtk::Switch::builder().active(settings.smart_downloads).valign(gtk::Align::Center).build();
            {
                let app_c = app.clone();
                switch.connect_active_notify(move |s| {
                    let on = s.is_active();
                    app_c.downloads.update_settings(|st| st.smart_downloads = on);
                });
            }
            smart_row.append(&switch);
            body.append(&smart_row);
            if settings.smart_downloads {
                use wave_core::download::smart::SmartCategory;
                let chips_row = gtk::Box::builder().spacing(8).build();
                for (value, label) in [(None, s::common_all()), (Some(SmartCategory::Frequent), s::pages_played_often()), (Some(SmartCategory::Likely), s::pages_you_might_like()), (Some(SmartCategory::Recommended), s::pages_recommended())] {
                    let chip = track::chip(label, category.get() == value);
                    let (category, render) = (category.clone(), render.clone());
                    chip.connect_clicked(move |_| {
                        category.set(value);
                        if let Some(render) = render.upgrade().and_then(|r| r.borrow().clone()) {
                            render(true);
                        }
                    });
                    chips_row.append(&chip);
                }
                chips_row.append(&gtk::Box::builder().hexpand(true).build());
                let songs: Vec<Song> = manifest.smart.iter().filter(|t| category.get().is_none_or(|c| t.category == c)).map(|t| t.song.clone()).collect();
                let shuffle = gtk::Button::builder().icon_name("media-playlist-shuffle-symbolic").tooltip_text(s::common_shuffle_play()).sensitive(!songs.is_empty()).valign(gtk::Align::Center).css_classes(["flat", "circular"]).build();
                let play = gtk::Button::builder().icon_name("media-playback-start-symbolic").tooltip_text(s::common_play()).sensitive(!songs.is_empty()).css_classes(["circular", "suggested-action", "play-fab"]).build();
                {
                    let (app, songs) = (app.clone(), songs.clone());
                    shuffle.connect_clicked(move |_| app.playback.play_shuffled(songs.clone(), Some("downloads".into())));
                }
                {
                    let (app, songs) = (app.clone(), songs.clone());
                    play.connect_clicked(move |_| app.playback.play_list_from(songs.clone(), 0, Some("downloads".into())));
                }
                chips_row.append(&shuffle);
                chips_row.append(&play);
                body.append(&chips_row);
                if songs.is_empty() {
                    body.append(&gtk::Label::builder().label(s::pages_no_songs_chosen_yet()).xalign(0.0).css_classes(["dim-label"]).build());
                } else {
                    body.append(&download_rows(&app, songs));
                }
            }
            // 丸ごと取ったもの（新しい順。右クリックで「ダウンロードを削除」）
            let mut collections = manifest.collections.clone();
            collections.sort_by_key(|c| std::cmp::Reverse(c.added_at_ms));
            if !collections.is_empty() {
                body.append(&section_title(s::pages_playlists_and_albums()));
                let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["track-list"]).build();
                for c in collections {
                    list.append(&collection_row(&app, c));
                }
                body.append(&list);
            }
            let singles: Vec<Song> = manifest.singles.iter().map(|s| s.song.clone()).collect();
            let (episodes, songs): (Vec<Song>, Vec<Song>) = singles.into_iter().partition(|s| wave_core::music::feed::is_external(&s.video_id));
            if !songs.is_empty() {
                body.append(&section_title(s::common_songs()));
                body.append(&download_rows(&app, songs));
            }
            if !episodes.is_empty() {
                body.append(&section_title(s::common_episodes()));
                body.append(&download_rows(&app, episodes));
            }
            if manifest.collections.is_empty() && manifest.singles.is_empty() && manifest.smart.is_empty() {
                body.append(&gtk::Label::builder().label(s::pages_download_songs_playlists_and_albums()).xalign(0.0).wrap(true).margin_top(16).css_classes(["dim-label"]).build());
            }
        })
    };
    *render.borrow_mut() = Some(render_fn.clone());
    {
        let render = render.clone();
        app.downloads.watch(&body, move |_| {
            if let Some(f) = render.borrow().clone() {
                f(false);
            }
        });
    }
    let page = adw::NavigationPage::builder().title(s::common_downloads()).tag("downloads").child(&scrolling_column(&column)).build();
    page.connect_destroy(move |_| {
        render.borrow_mut().take();
    });
    page
}

/// ダウンロードのページの曲の一覧（取り終えていない曲は薄く）。ダブルクリックで、その一覧をその曲から流す。
fn download_rows(app: &Rc<App>, songs: Vec<Song>) -> gtk::ListBox {
    let shown = songs.clone();
    let app_c = app.clone();
    let list = track::list(app, Row::numbered(songs.clone()), Columns::FULL, Rc::new(move |i| app_c.playback.play_list_from(shown.clone(), i, Some("downloads".into()))));
    for (i, song) in songs.iter().enumerate() {
        if let Some(row) = list.row_at_index(i as i32) {
            let (downloads, id) = (app.downloads.clone(), song.video_id.clone());
            app.downloads.watch(&row, move |row| {
                if downloads.state(&id) == crate::downloads::SongState::Done { row.remove_css_class("dim-row") } else { row.add_css_class("dim-row") }
            });
        }
    }
    list
}

/// 丸ごと取ったものの行（「種類 • 何曲（途中なら N / M 曲）」）。押すと開き、右クリックで「ダウンロードを削除」。
fn collection_row(app: &Rc<App>, c: wave_core::download::manifest::DownloadCollection) -> gtk::ListBoxRow {
    use wave_core::download::manifest::{KIND_ALBUM, KIND_LIKED};
    let line = gtk::Box::builder().spacing(12).height_request(60).build();
    if c.kind == KIND_LIKED {
        line.append(&track::cover("liked", 48));
    } else {
        let art = images::square(48);
        art.load(c.thumbnail_url.as_deref(), 96);
        line.append(&art.root);
    }
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).hexpand(true).build();
    text.append(&gtk::Label::builder().label(&c.title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build());
    let kind = if c.kind == KIND_ALBUM { s::sort_album() } else if c.kind == KIND_LIKED { s::common_playlist_auto() } else { s::common_playlist() };
    let done = c.songs.iter().filter(|s| app.downloads.state(&s.video_id) == crate::downloads::SongState::Done).count();
    let count = if done >= c.songs.len() {
        lang::songs(c.songs.len())
    } else {
        s::pages_of_songs_2(&done, &c.songs.len())
    };
    text.append(&gtk::Label::builder().label(format!("{kind} • {count}")).xalign(0.0).css_classes(["caption", "dim-label"]).build());
    line.append(&text);
    let row = gtk::ListBoxRow::builder().child(&line).activatable(true).build();
    let click = gtk::GestureClick::builder().button(1).build();
    {
        let (app, c) = (app.clone(), c.clone());
        click.connect_released(move |_, _, _, _| {
            if c.kind == KIND_ALBUM {
                app.push(album(&app, &c.id, &c.title));
            } else if c.kind == KIND_LIKED {
                app.push(playlist(&app, LIKED_SONGS, s::common_liked_music()));
            } else {
                app.push(playlist(&app, &c.id, &c.title));
            }
        });
    }
    line.add_controller(click);
    let menu = gtk::gio::Menu::new();
    menu.append(Some(s::common_remove_download()), Some("download.remove"));
    let actions = gtk::gio::SimpleActionGroup::new();
    let remove = gtk::gio::SimpleAction::new("remove", None);
    {
        let (app, id) = (app.clone(), c.id.clone());
        remove.connect_activate(move |_, _| app.downloads.remove_collection(&id));
    }
    actions.add_action(&remove);
    row.insert_action_group("download", Some(&actions));
    let right = gtk::GestureClick::builder().button(3).build();
    let weak = row.downgrade();
    right.connect_pressed(move |gesture, _, x, y| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        let Some(row) = weak.upgrade() else { return };
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.set_parent(&row);
        popover.set_has_arrow(false);
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.connect_closed(|p| {
            let p = p.clone();
            gtk::glib::idle_add_local_once(move || p.unparent());
        });
        popover.popup();
    });
    row.add_controller(right);
    row
}
