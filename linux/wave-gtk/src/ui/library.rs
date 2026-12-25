//! 左の欄のマイライブラリ（Mac の LibraryPane・LibraryEntry と同じ）。見出しは「マイライブラリ」と「＋」（プレイリストを作る。ログイン中だけ）、
//! 種類のチップ（プレイリスト・アーティスト・アルバム・ポッドキャスト。もう一度押すと外す）、検索の欄と、その右に今の並べ方を文字で出す並べ替え
//! （最近・最近追加した順・アルファベット順）とリスト・グリッドの切り替え。先頭は高く評価した曲（ジャケットの絵）→ ダウンロード
//! （「プレイリスト • 自動 • N 曲」）。ポッドキャストで絞ったときだけ「新しいエピソード」を一番上に。読み込み中は進み具合のバー。
//! 各行の右クリックで「再生」。グリッドは名前だけ。中の検索は大文字・小文字、全角・半角、ひらがな・カタカナを区別しない。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use wave_core::lyrics::search::normalize;
use wave_core::music::models::{AlbumSummary, ArtistSummary, HomeItem, PlaylistSummary};
use wave_core::connect::models::LibraryGroup;
use wave_core::music::podcast::PodcastSummary;
use wave_core::music::repository::LIKED_SONGS;

use super::images;
use super::shell::App;
use super::track;
use crate::lang;
use crate::s;
use crate::runtime;

thread_local! {
    /// 今のマイライブラリ（プレイリストを作った・番組を保存したあとに読み直す）。
    static CURRENT: RefCell<Weak<View>> = const { RefCell::new(Weak::new()) };
}

/// 一覧の1行の行き先。
#[derive(Clone)]
enum Target {
    Liked,
    Downloads,
    NewEpisodes,
    Item(HomeItem),
    Podcast(PodcastSummary),
    /// グループ（ID）。押すと中身の一覧。
    Group(String),
    /// グループの中の一覧の先頭の行（一覧へ戻る）。
    Back,
}

#[derive(Clone)]
struct Entry {
    title: String,
    subtitle: String,
    thumbnail: Option<String>,
    round: bool,
    target: Target,
    /// 「最近」で並べるときの目印（Windows の LibraryState.KeyOf と同じ形）。
    key: Option<String>,
    /// グループに入れるときの鍵（`pl:`・`al:`・`ar:`・`rss:`・`yt:`。固定の行・グループには無い）。
    item_key: Option<String>,
    /// RSS とまとめた番組が持つ、もう一方（YouTube の番組）の鍵。グループへは両方を一緒に移す。
    also_keys: Vec<String>,
}

#[derive(Default)]
struct Data {
    playlists: Vec<Entry>,
    artists: Vec<Entry>,
    albums: Vec<Entry>,
    podcasts: Vec<Entry>,
    recent: Vec<String>,
    /// 読み終えていない種類の数（進み具合のバー）。
    pending: usize,
}

struct View {
    app: Rc<App>,
    data: RefCell<Data>,
    kind: RefCell<Option<&'static str>>,
    query: RefCell<String>,
    list: gtk::ListBox,
    grid: gtk::FlowBox,
    stack: gtk::Stack,
    progress: gtk::ProgressBar,
    shown: RefCell<Vec<Entry>>,
    /// 中身を開いているグループ（ID）。
    group: RefCell<Option<String>>,
    /// グリッドのタイルの一辺（区画の幅から決める）。
    tile: std::cell::Cell<i32>,
}

/// 種類の絞り込み。ポッドキャストはソースの「ポッドキャスト」で出す（ADR-0019）。
fn kinds() -> [(&'static str, &'static str); 3] {
    [("playlist", s::library_playlists()), ("artist", s::common_artists()), ("album", s::common_albums())]
}

/// ソース。保存する値は前のまま（"rss" がポッドキャスト）。
fn sources() -> [(&'static str, &'static str); 2] {
    [("ytm", "YouTube Music"), ("rss", s::common_podcasts())]
}

fn tile_sizes() -> [(&'static str, &'static str); 3] {
    [("large", s::library_large_tiles()), ("medium", s::library_medium_tiles()), ("small", s::library_small_tiles())]
}

/// グリッドの列の間（FlowBox の column_spacing）と、1 枚の内側の余白（flowboxchild の左右）。
const GRID_GAP: f64 = 8.0;
const GRID_CHILD_PADDING: i32 = 6;

fn sorts() -> [(&'static str, &'static str); 3] {
    [("recent", s::library_recents()), ("added", s::library_recently_added()), ("alpha", s::library_alphabetical())]
}

/// マイライブラリを読み直す（プレイリストを作った・番組を保存したあと）。
pub fn reload(_app: &Rc<App>) {
    if let Some(view) = CURRENT.with(|c| c.borrow().upgrade()) {
        view.load();
    }
}

/// プレイリストを作ったあと。作ったものは YouTube の一覧に出てくるまで先頭に足して出し（MusicRepository が覚えている）、
/// ジャケットの絵が付くころにもう一度読み直す。
pub fn reload_after_create(app: &Rc<App>) {
    // 読み直しを待たず、作ったものをすぐ先頭に出す
    if let Some(view) = CURRENT.with(|c| c.borrow().upgrade()) {
        {
            let mut data = view.data.borrow_mut();
            for p in app.repo.recently_created().into_iter().rev() {
                let key = format!("p-{}", p.playlist_id);
                if !data.playlists.iter().any(|e| e.key.as_deref() == Some(key.as_str())) {
                    data.playlists.insert(0, playlist_entry(p));
                }
                if !data.recent.contains(&key) {
                    data.recent.insert(0, key);
                }
            }
        }
        view.render();
    }
    reload(app);
    let app = app.clone();
    gtk::glib::timeout_add_seconds_local_once(8, move || reload(&app));
}

pub fn sidebar(app: &Rc<App>) -> gtk::Widget {
    track::ensure_style();
    // ログインし直したら（窓の中身を作り直したら）、前のアカウントの評価を忘れる
    track::forget_liked();
    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let header = gtk::Box::builder().spacing(8).margin_top(12).margin_bottom(4).margin_start(16).margin_end(8).build();
    header.append(&gtk::Image::from_icon_name("folder-music-symbolic"));
    header.append(&gtk::Label::builder().label(s::library_library()).xalign(0.0).css_classes(["heading"]).build());
    // モード（YouTube Music / ポッドキャスト）のプルダウンは窓の上の帯にある（shell.rs の header が作って app.parts に置く）
    let source_label = gtk::Label::builder().css_classes(["caption-heading"]).build();
    let source_button = app.mode_button();
    {
        let inner = gtk::Box::builder().spacing(4).build();
        inner.append(&source_label);
        inner.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
        source_button.set_child(Some(&inner));
    }
    let create = gtk::Button::builder().hexpand(true).halign(gtk::Align::End).icon_name("list-add-symbolic").tooltip_text(s::podcast_add_button()).css_classes(["flat", "circular"]).build();
    header.append(&create);
    column.append(&header);

    let (chip_scroller, chips) = track::chip_row();
    chip_scroller.set_margin_start(12);
    chip_scroller.set_margin_end(12);
    chip_scroller.set_margin_top(4);
    chip_scroller.set_margin_bottom(4);
    column.append(&chip_scroller);
    let tools = gtk::Box::builder().spacing(4).margin_start(12).margin_end(8).margin_top(4).margin_bottom(4).build();
    let search = gtk::SearchEntry::builder().placeholder_text(s::library_search_library()).hexpand(true).build();
    tools.append(&search);
    let sort_label = gtk::Label::builder().css_classes(["caption"]).build();
    let sort = gtk::MenuButton::builder().child(&sort_label).tooltip_text(s::common_sort()).css_classes(["flat"]).build();
    tools.append(&sort);
    let layout = gtk::Button::builder().css_classes(["flat", "circular"]).build();
    tools.append(&layout);
    column.append(&tools);

    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(2)
        .max_children_per_line(2)
        .column_spacing(8)
        .row_spacing(8)
        .margin_start(12)
        .margin_end(12)
        .valign(gtk::Align::Start)
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build(), Some("list"));
    let grid_scroller = gtk::ScrolledWindow::builder().child(&grid).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    stack.add_named(&grid_scroller, Some("grid"));
    let empty = gtk::Label::builder().label(s::library_sign_in_to_see_your()).wrap(true).xalign(0.0).valign(gtk::Align::Start).margin_start(16).margin_end(16).margin_top(12).build();
    stack.add_named(&empty, Some("logged-out"));
    let progress = gtk::ProgressBar::builder().margin_start(12).margin_end(12).visible(false).build();
    column.append(&progress);
    column.append(&stack);

    let view = Rc::new(View { app: app.clone(), data: RefCell::default(), kind: RefCell::default(), query: RefCell::default(), list: list.clone(), grid: grid.clone(), stack, progress, shown: RefCell::default(), group: RefCell::default(), tile: std::cell::Cell::new(96) });
    CURRENT.with(|c| *c.borrow_mut() = Rc::downgrade(&view));
    // 区画の幅が変わったら（スクロールの横の page-size が動く）、列の数とタイルの大きさを決め直し、幅いっぱいに並べる
    {
        let weak = Rc::downgrade(&view);
        grid_scroller.hadjustment().connect_page_size_notify(move |adj| {
            if let Some(view) = weak.upgrade() {
                view.layout_grid(adj.page_size());
            }
        });
    }
    {
        let app = app.clone();
        // 押すとメニュー（ポッドキャストでは RSS の URL で追加、プレイリストを作成（ログイン中だけ）、グループを作成）。開くたびに作り直す
        let menu = gtk::Popover::builder().css_classes(["menu"]).build();
        menu.set_parent(&create);
        create.connect_clicked(move |_| {
            let rss = app.downloads.settings.borrow().library_source == "rss";
            let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
            let mut items: Vec<(&str, u8)> = Vec::new();
            if rss {
                items.push((s::library_add_podcast(), 0));
            }
            if rss || app.repo.client().is_logged_in() {
                items.push((s::common_create_playlist(), 1));
            }
            items.push((s::library_group_create(), 2));
            for (label, what) in items {
                let item = gtk::Button::builder().label(label).css_classes(["flat"]).halign(gtk::Align::Fill).build();
                if let Some(child) = item.child().and_downcast::<gtk::Label>() {
                    child.set_xalign(0.0);
                }
                let (app, menu) = (app.clone(), menu.clone());
                item.connect_clicked(move |_| {
                    menu.popdown();
                    match what {
                        0 => super::song_menu::add_podcast_by_url(&app),
                        1 => super::song_menu::create_playlist(&app, None),
                        _ => create_group(&app, |_| {}),
                    }
                });
                list.append(&item);
            }
            menu.set_child(Some(&list));
            menu.popup();
        });
    }

    // 種類の絞り込み（もう一度押すと外す）
    let buttons: Rc<Vec<(gtk::Button, &'static str)>> = Rc::new(
        kinds()
            .iter()
            .map(|(kind, title)| {
                let button = track::chip(title, false);
                chips.append(&button);
                (button, *kind)
            })
            .collect(),
    );
    for (button, kind) in buttons.iter() {
        let (view, buttons, kind) = (view.clone(), buttons.clone(), *kind);
        button.connect_clicked(move |_| {
            let next = if *view.kind.borrow() == Some(kind) { None } else { Some(kind) };
            *view.kind.borrow_mut() = next;
            for (b, k) in buttons.iter() {
                track::set_chip(b, next == Some(*k));
            }
            view.render();
        });
    }
    {
        let view = view.clone();
        search.connect_search_changed(move |entry| {
            *view.query.borrow_mut() = entry.text().to_string();
            view.render();
        });
    }

    // 並べ替え（今の並べ方を文字で出す）
    // グリッドのときは、タイルの大きさも選べる（Windows と同じ置き場）
    let set_menu = {
        let sort = sort.clone();
        move |grid: bool| {
            let menu = gtk::gio::Menu::new();
            let sorts_section = gtk::gio::Menu::new();
            for (key, label) in sorts() {
                sorts_section.append(Some(label), Some(&format!("library.sort::{key}")));
            }
            menu.append_section(None, &sorts_section);
            if grid {
                let tiles = gtk::gio::Menu::new();
                for (key, label) in tile_sizes() {
                    tiles.append(Some(label), Some(&format!("library.tile::{key}")));
                }
                menu.append_section(None, &tiles);
            }
            sort.set_menu_model(Some(&menu));
        }
    };
    set_menu(app.downloads.settings.borrow().library_grid);
    let show_sort = {
        let (view, sort_label) = (view.clone(), sort_label.clone());
        move || {
            let current = view.app.downloads.settings.borrow().library_sort.clone();
            sort_label.set_label(sorts().iter().find(|(k, _)| *k == current).map_or(s::library_recents(), |(_, l)| *l));
        }
    };
    show_sort();
    let actions = gtk::gio::SimpleActionGroup::new();
    let current = app.downloads.settings.borrow().library_sort.clone();
    let sort_action = gtk::gio::SimpleAction::new_stateful("sort", Some(gtk::glib::VariantTy::STRING), &current.to_variant());
    {
        let view = view.clone();
        sort_action.connect_activate(move |action, value| {
            let Some(value) = value.and_then(|v| v.get::<String>()) else { return };
            action.set_state(&value.to_variant());
            view.app.downloads.update_settings(|s| s.library_sort = value.clone());
            show_sort();
            view.render();
        });
    }
    actions.add_action(&sort_action);
    let tile_action = gtk::gio::SimpleAction::new_stateful("tile", Some(gtk::glib::VariantTy::STRING), &app.downloads.settings.borrow().library_tile_size.to_variant());
    {
        let (view, scroller) = (view.clone(), grid_scroller.clone());
        tile_action.connect_activate(move |action, value| {
            let Some(value) = value.and_then(|v| v.get::<String>()) else { return };
            action.set_state(&value.to_variant());
            view.app.downloads.update_settings(|s| s.library_tile_size = value.clone());
            view.layout_grid(scroller.hadjustment().page_size());
        });
    }
    actions.add_action(&tile_action);
    // ソース（選んだものは設定に残す。RSS は種類のチップを出さず、RSS で登録した番組だけを出す）
    let source_menu = gtk::gio::Menu::new();
    for (key, label) in sources() {
        source_menu.append(Some(label), Some(&format!("library.source::{key}")));
    }
    source_button.set_menu_model(Some(&source_menu));
    let show_source = {
        let (view, source_label, chip_scroller) = (view.clone(), source_label.clone(), chip_scroller.clone());
        move || {
            let current = view.app.downloads.settings.borrow().library_source.clone();
            source_label.set_label(sources().iter().find(|(k, _)| *k == current).map_or("YouTube Music", |(_, l)| *l));
            chip_scroller.set_visible(current != "rss");
            // 「+」は YouTube Music ではプレイリストを作り（ログイン中だけ）、ポッドキャストでは RSS の URL で番組を足す
            let rss = current == "rss";
            create.set_tooltip_text(Some(s::podcast_add_button()));
            super::search::set_placeholder(rss);
        }
    };
    show_source();
    let source_action = gtk::gio::SimpleAction::new_stateful("source", Some(gtk::glib::VariantTy::STRING), &app.downloads.settings.borrow().library_source.to_variant());
    {
        let (view, show_source, buttons) = (view.clone(), show_source.clone(), buttons.clone());
        source_action.connect_activate(move |action, value| {
            let Some(value) = value.and_then(|v| v.get::<String>()) else { return };
            action.set_state(&value.to_variant());
            view.app.downloads.update_settings(|s| s.library_source = value.clone());
            // RSS は番組だけなので、種類の絞り込みは外す
            *view.kind.borrow_mut() = None;
            for (b, _) in buttons.iter() {
                track::set_chip(b, false);
            }
            show_source();
            view.render();
            super::pages::mode_changed();
        });
    }
    actions.add_action(&source_action);
    column.insert_action_group("library", Some(&actions));
    source_button.insert_action_group("library", Some(&actions));

    // リストとグリッド（押すと切り替わる先の絵）
    let show_layout = {
        let (view, layout) = (view.clone(), layout.clone());
        move || {
            let grid = view.app.downloads.settings.borrow().library_grid;
            layout.set_icon_name(if grid { "view-list-symbolic" } else { "view-grid-symbolic" });
            layout.set_tooltip_text(Some(if grid { s::library_list_view() } else { s::library_grid_view() }));
            set_menu(grid);
            view.show_stack();
        }
    };
    show_layout();
    {
        let (view, show_layout) = (view.clone(), show_layout.clone());
        layout.connect_clicked(move |_| {
            view.app.downloads.update_settings(|s| s.library_grid = !s.library_grid);
            show_layout();
        });
    }

    {
        let view = view.clone();
        list.connect_row_activated(move |_, row| view.open(row.index() as usize));
    }
    {
        let view = view.clone();
        grid.connect_child_activated(move |_, child| view.open(child.index() as usize));
    }
    // RSS の登録が変わったら（ほかの端末から届いたときも）出し直す（変わったかを数秒おきに見る）
    {
        let weak = Rc::downgrade(&view);
        let seen = RefCell::new(feeds_signature(app));
        gtk::glib::timeout_add_local(std::time::Duration::from_secs(3), move || {
            let Some(view) = weak.upgrade() else { return gtk::glib::ControlFlow::Break };
            let now = feeds_signature(&view.app);
            if *seen.borrow() != now {
                *seen.borrow_mut() = now;
                view.render();
            }
            gtk::glib::ControlFlow::Continue
        });
    }
    // ダウンロードの曲数が変わったら出し直す
    {
        let weak = Rc::downgrade(&view);
        let count = std::cell::Cell::new(usize::MAX);
        app.downloads.watch(&column, move |_| {
            let Some(view) = weak.upgrade() else { return };
            let now = downloaded_count(&view.app);
            if count.replace(now) != now {
                view.render();
            }
        });
    }
    view.render();
    view.load();
    // 読み込み中は進み具合のバーを動かす
    {
        let weak = Rc::downgrade(&view);
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
            let Some(view) = weak.upgrade() else { return gtk::glib::ControlFlow::Break };
            let loading = view.data.borrow().pending > 0;
            view.progress.set_visible(loading);
            if loading {
                view.progress.pulse();
            }
            gtk::glib::ControlFlow::Continue
        });
    }
    column.upcast()
}

/// 取り終えた曲の数（「ダウンロード」の行の補足）。
fn downloaded_count(app: &App) -> usize {
    app.downloads.manifest().wanted_songs().iter().filter(|s| app.downloads.state(&s.video_id) == crate::downloads::SongState::Done).count()
}

impl View {
    fn show_stack(&self) {
        let rss = self.app.downloads.settings.borrow().library_source == "rss";
        let name = if !self.app.repo.client().is_logged_in() && !rss {
            "logged-out"
        } else if self.app.downloads.settings.borrow().library_grid {
            "grid"
        } else {
            "list"
        };
        self.stack.set_visible_child_name(name);
    }

    /// 読み直す（届いた種類から出す）。
    fn load(self: &Rc<Self>) {
        if !self.app.repo.client().is_logged_in() {
            return;
        }
        self.data.borrow_mut().pending = 5;
        let repo = self.app.repo.clone();
        let this = self.clone();
        gtk::glib::spawn_future_local(async move {
            let done = |this: &Rc<View>| {
                let mut data = this.data.borrow_mut();
                data.pending = data.pending.saturating_sub(1);
            };
            let r = repo.clone();
            if let Ok(playlists) = runtime::run(async move { r.library_playlists().await }).await {
                *this.app.editable_playlists.borrow_mut() = playlists.iter().filter(|p| p.editable).cloned().collect();
                this.data.borrow_mut().playlists = playlists.into_iter().filter(|p| p.playlist_id != LIKED_SONGS).map(playlist_entry).collect();
            }
            done(&this);
            this.render();
            let r = repo.clone();
            if let Ok(artists) = runtime::run(async move { r.library_artists().await }).await {
                this.data.borrow_mut().artists = artists.into_iter().map(artist_entry).collect();
            }
            done(&this);
            this.render();
            let r = repo.clone();
            if let Ok(albums) = runtime::run(async move { r.library_albums().await }).await {
                this.data.borrow_mut().albums = albums.into_iter().map(album_entry).collect();
            }
            done(&this);
            this.render();
            let r = repo.clone();
            if let Ok(shows) = runtime::run(async move { r.library_podcasts().await }).await {
                this.data.borrow_mut().podcasts = shows.into_iter().map(podcast_entry).collect();
            }
            done(&this);
            this.render();
            let r = repo.clone();
            if let Ok(recent) = runtime::run(async move { r.recent_activity().await }).await {
                this.data.borrow_mut().recent = recent.iter().filter_map(key_of).collect();
            }
            done(&this);
            this.render();
        });
    }

    /// YouTube Music で保存した番組と RSS で登録した番組をまとめた行（同じ番組は RSS を表にして 1 行。ADR-0019）。
    fn podcast_entries(&self, data: &Data) -> Vec<Entry> {
        let feeds: Vec<PodcastSummary> = self.app.podcasts.library.state().subscriptions.iter().map(|s| s.summary()).collect();
        let youtube = youtube_of(&data.podcasts);
        wave_core::music::podcast_merge::combine(&youtube, &feeds)
            .into_iter()
            .map(|c| {
                let also = c.youtube.as_ref().map(|y| podcast_item_key(&y.browse_id));
                let mut entry = podcast_entry(c.show);
                entry.also_keys.extend(also.filter(|k| Some(k) != entry.item_key.as_ref()));
                entry
            })
            .collect()
    }

    /// グループの中の一覧（グループの並びのまま。モードや種類の絞り込みは掛けない。ライブラリに無い鍵は黙って飛ばす）。
    fn group_entries(&self, id: &str, g: &LibraryGroup) -> Vec<Entry> {
        let data = self.data.borrow();
        let mut pool: Vec<Entry> = self.podcast_entries(&data);
        pool.extend(data.playlists.iter().chain(&data.artists).chain(&data.albums).cloned());
        let query = normalize(&self.query.borrow());
        let mut list = vec![Entry { title: g.title.clone(), subtitle: if g.items.is_empty() { s::library_group_empty() } else { s::library_group_back() }.into(), thumbnail: None, round: false, target: Target::Back, key: None, item_key: None, also_keys: Vec::new() }];
        let state = self.app.podcasts.library.state();
        let mut seen: Vec<&Entry> = Vec::new();
        for key in g.items.iter().filter(|k| state.group_of(k) == Some(id)) {
            if let Some(e) = pool.iter().find(|e| keys_of(e).contains(key))
                && !seen.iter().any(|s| std::ptr::eq(*s, e))
            {
                seen.push(e);
                if query.is_empty() || normalize(&e.title).contains(&query) {
                    list.push(e.clone());
                }
            }
        }
        list
    }

    fn entries(&self) -> Vec<Entry> {
        let state = self.app.podcasts.library.state();
        // 開いているグループがほかの端末で削除されたら、一覧へ戻る
        let open = self.group.borrow().clone();
        if let Some(id) = open {
            match state.groups.get(&id).filter(|g| !g.removed) {
                Some(g) => return self.group_entries(&id, g),
                None => *self.group.borrow_mut() = None,
            }
        }
        let data = self.data.borrow();
        let rss = self.app.downloads.settings.borrow().library_source == "rss";
        let kind = if rss { None } else { *self.kind.borrow() };
        let wants = |k: &str| kind.is_none_or(|w| w == k);
        let mut entries: Vec<Entry> = Vec::new();
        if rss {
            // ポッドキャストは YouTube Music で保存した番組と RSS で登録した番組をまとめる
            // （種類の絞り込み・高く評価した曲・ダウンロードは出さない）
            entries.extend(self.podcast_entries(&data));
        }
        if wants("playlist") && !rss {
            entries.extend(data.playlists.iter().cloned());
        }
        if wants("artist") && !rss {
            entries.extend(data.artists.iter().cloned());
        }
        if wants("album") && !rss {
            entries.extend(data.albums.iter().cloned());
        }
        let query = normalize(&self.query.borrow());
        let matches = |title: &str| query.is_empty() || normalize(title).contains(&query);
        entries.retain(|e| matches(&e.title));
        // グループに入った項目は一覧の外側からは隠す
        let grouped: std::collections::HashSet<&str> = state.live_groups().iter().flat_map(|(_, g)| g.items.iter().map(String::as_str)).collect();
        entries.retain(|e| !keys_of(e).iter().any(|k| grouped.contains(k.as_str())));
        match self.app.downloads.settings.borrow().library_sort.as_str() {
            "alpha" => entries.sort_by_key(|e| e.title.to_lowercase()),
            "added" => {}
            // 最近再生したものを先に、残りは追加した順のまま
            _ => {
                let rank: HashMap<&str, usize> = data.recent.iter().enumerate().rev().map(|(i, k)| (k.as_str(), i)).collect();
                entries.sort_by_key(|e| e.key.as_deref().and_then(|k| rank.get(k).copied()).unwrap_or(usize::MAX));
            }
        }
        // グループの行はいちばん上（モードや絞り込みでは隠さない）
        let mut head: Vec<Entry> = state
            .live_groups()
            .into_iter()
            .filter(|(_, g)| matches(&g.title))
            .map(|(id, g)| Entry { title: g.title.clone(), subtitle: s::library_group_items(g.items.len()), thumbnail: None, round: false, target: Target::Group(id.clone()), key: None, item_key: None, also_keys: Vec::new() })
            .collect();
        // ポッドキャストは先頭に「新しいエピソード」（YouTube Music と RSS の回を混ぜた一覧）。番組を探す・追加は検索バーと「+」から
        if rss && matches(s::common_new_episodes()) {
            head.push(fixed(s::common_new_episodes(), s::common_playlist_auto().into(), Target::NewEpisodes));
        }
        // 高く評価した曲はいつも先頭、ダウンロードはその次
        if !rss && wants("playlist") && matches(s::common_liked_music()) {
            head.push(fixed(s::common_liked_music(), s::common_playlist_auto().into(), Target::Liked));
        }
        if !rss && wants("playlist") && matches(s::common_downloads()) {
            head.push(fixed(s::common_downloads(), format!("{} • {}", s::common_playlist_auto(), lang::songs(downloaded_count(&self.app))), Target::Downloads));
        }
        head.extend(entries);
        head
    }

    /// 幅 width に、設定の大きさ以上のタイルを何列置けるかを決め、列の幅いっぱいにタイルを広げる。
    fn layout_grid(&self, width: f64) {
        if width <= 0.0 {
            return;
        }
        let min = wave_desktop::layout::min_tile(&self.app.downloads.settings.borrow().library_tile_size);
        // FlowBox の左右の余白（12×2）を除き、列の間は GRID_GAP。列の幅＝タイル＋内側の余白＋間
        let available = width - 24.0 + GRID_GAP;
        let (columns, slot) = wave_desktop::layout::grid(available, min + GRID_CHILD_PADDING as f64, GRID_GAP);
        let tile = (slot - GRID_GAP).floor() as i32 - GRID_CHILD_PADDING;
        self.grid.set_min_children_per_line(columns as u32);
        self.grid.set_max_children_per_line(columns as u32);
        if self.tile.replace(tile) == tile {
            return;
        }
        let mut index = 0;
        while let Some(child) = self.grid.child_at_index(index) {
            if let Some(art) = child.child().and_then(|c| c.first_child()) {
                resize_artwork(&art, tile);
            }
            index += 1;
        }
    }

    fn render(self: &Rc<Self>) {
        self.show_stack();
        let entries = self.entries();
        while let Some(row) = self.list.row_at_index(0) {
            self.list.remove(&row);
        }
        while let Some(child) = self.grid.child_at_index(0) {
            self.grid.remove(&child);
        }
        for entry in &entries {
            let row = row(entry);
            self.add_menu(row.upcast_ref(), entry);
            self.list.append(&row);
            let card = card(entry, self.tile.get());
            self.add_menu(card.upcast_ref(), entry);
            self.grid.append(&card);
        }
        *self.shown.borrow_mut() = entries;
    }

    /// 次の描き直しで出し直す（押した行の中で、押された行を消さないよう、手が空いてから）。
    fn render_later(&self) {
        gtk::glib::idle_add_local_once(refresh);
    }

    /// 右クリックのメニュー（再生・グループに移す・グループから外す・並べ替え。グループの行は名前を変更・削除・並べ替え）。
    fn add_menu(self: &Rc<Self>, widget: &gtk::Widget, entry: &Entry) {
        let menu = gtk::gio::Menu::new();
        let actions = gtk::gio::SimpleActionGroup::new();
        let add = |section: &gtk::gio::Menu, label: &str, name: &str, f: Box<dyn Fn()>| {
            section.append(Some(label), Some(&format!("entry.{name}")));
            let action = gtk::gio::SimpleAction::new(name, None);
            action.connect_activate(move |_, _| f());
            actions.add_action(&action);
        };
        let play_item = match &entry.target {
            Target::Item(item) => Some(item.clone()),
            Target::Liked => Some(HomeItem::Playlist(PlaylistSummary { playlist_id: LIKED_SONGS.into(), title: entry.title.clone(), subtitle: None, thumbnail_url: None, editable: false })),
            _ => None,
        };
        if let Some(item) = play_item {
            let section = gtk::gio::Menu::new();
            let app = self.app.clone();
            add(&section, s::common_play(), "play", Box::new(move || track::play_item(&app, &item)));
            menu.append_section(None, &section);
        }
        let library = self.app.podcasts.library.clone();
        let open = self.group.borrow().clone();
        if entry.item_key.is_some() {
            let keys = keys_of(entry);
            let section = gtk::gio::Menu::new();
            let app = self.app.clone();
            let k = keys.clone();
            add(&section, s::library_group_move(), "to-group", Box::new(move || move_to_group(&app, &k)));
            if let Some(gid) = open.clone() {
                let l = library.clone();
                let k = keys.clone();
                add(&section, s::library_group_remove(), "out-of-group", Box::new(move || {
                    for key in &k {
                        l.move_item(key, None);
                    }
                    refresh();
                }));
                // 表示している行の並びから鍵の並びを組み直す（RSS とまとめた番組は 2 つの鍵が 1 行。一覧に無い鍵は後ろへ残す）
                let rows: Vec<Vec<String>> = self.shown.borrow().iter().filter(|e| e.item_key.is_some()).map(keys_of).collect();
                let rest: Vec<String> = library.state().groups.get(&gid).map(|g| g.items.iter().filter(|k| !rows.iter().flatten().any(|r| r == *k)).cloned().collect()).unwrap_or_default();
                for (label, name, delta) in [(s::library_group_move_up(), "up", -1), (s::library_group_move_down(), "down", 1)] {
                    let (l, gid, k, rows, rest) = (library.clone(), gid.clone(), keys.clone(), rows.clone(), rest.clone());
                    add(&section, label, name, Box::new(move || {
                        let Some(i) = rows.iter().position(|r| *r == k) else { return };
                        let Some(j) = i.checked_add_signed(delta).filter(|j| *j < rows.len()) else { return };
                        let mut next = rows.clone();
                        next.swap(i, j);
                        let flat: Vec<String> = next.into_iter().flatten().chain(rest.iter().cloned()).collect();
                        l.reorder_items(&gid, &flat);
                        refresh();
                    }));
                }
            }
            menu.append_section(None, &section);
        }
        if let Target::Group(id) = &entry.target {
            let section = gtk::gio::Menu::new();
            let (app, gid, title) = (self.app.clone(), id.clone(), entry.title.clone());
            add(&section, s::library_group_rename(), "rename", Box::new(move || rename_group(&app, &gid, &title)));
            let (app, gid, title) = (self.app.clone(), id.clone(), entry.title.clone());
            add(&section, s::library_group_delete(), "delete", Box::new(move || delete_group(&app, &gid, &title)));
            let ids: Vec<String> = library.state().live_groups().into_iter().map(|(id, _)| id.clone()).collect();
            for (label, name, delta) in [(s::library_group_move_up(), "up", -1), (s::library_group_move_down(), "down", 1)] {
                let (l, gid, ids) = (library.clone(), id.clone(), ids.clone());
                add(&section, label, name, Box::new(move || {
                    if let Some(next) = shifted(&ids, &gid, delta) {
                        l.reorder_groups(&next);
                        refresh();
                    }
                }));
            }
            menu.append_section(None, &section);
        }
        if menu.n_items() == 0 {
            return;
        }
        widget.insert_action_group("entry", Some(&actions));
        let right = gtk::GestureClick::builder().button(3).build();
        let weak = widget.downgrade();
        right.connect_pressed(move |gesture, _, x, y| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let Some(widget) = weak.upgrade() else { return };
            let popover = gtk::PopoverMenu::from_model(Some(&menu));
            popover.set_parent(&widget);
            popover.set_has_arrow(false);
            popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover.connect_closed(|p| {
                let p = p.clone();
                gtk::glib::idle_add_local_once(move || p.unparent());
            });
            popover.popup();
        });
        widget.add_controller(right);
    }

    fn open(&self, index: usize) {
        let Some(entry) = self.shown.borrow().get(index).cloned() else { return };
        let app = &self.app;
        match entry.target {
            Target::Liked => app.push(super::pages::playlist(app, LIKED_SONGS, s::common_liked_music())),
            Target::Downloads => app.push(super::pages::downloads(app)),
            Target::NewEpisodes => app.push(super::podcasts::new_episodes(app)),
            Target::Item(item) => track::open_item(app, &item),
            Target::Podcast(show) => app.push(super::podcasts::show(app, &show.browse_id, &show.title)),
            Target::Group(id) => {
                *self.group.borrow_mut() = Some(id);
                self.render_later();
            }
            Target::Back => {
                *self.group.borrow_mut() = None;
                self.render_later();
            }
        }
    }
}

/// 開いているマイライブラリを描き直す（グループを変えたあと）。
pub fn refresh() {
    if let Some(view) = CURRENT.with(|c| c.borrow().upgrade()) {
        view.render();
    }
}

/// list の中の key を delta（-1 で前・1 で後ろ）だけ動かした並び。動かせなければ None。
fn shifted(list: &[String], key: &str, delta: isize) -> Option<Vec<String>> {
    let i = list.iter().position(|k| k == key)?;
    let j = i.checked_add_signed(delta).filter(|j| *j < list.len())?;
    let mut next = list.to_vec();
    next.swap(i, j);
    Some(next)
}

/// 名前を入れるだけの小さなダイアログ（グループの作成・名前変更）。空のあいだは決定できない。
fn ask_name(app: &Rc<App>, heading: &str, response: &str, initial: &str, done: impl Fn(String) + 'static) {
    let entry = gtk::Entry::builder().placeholder_text(s::library_group_name()).text(initial).activates_default(true).build();
    let dialog = adw::AlertDialog::builder().heading(heading).extra_child(&entry).default_response("ok").close_response("cancel").build();
    dialog.add_response("cancel", s::common_cancel());
    dialog.add_response("ok", response);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    let sync = {
        let dialog = dialog.clone();
        move |entry: &gtk::Entry| dialog.set_response_enabled("ok", !entry.text().trim().is_empty())
    };
    sync(&entry);
    entry.connect_changed(sync);
    let entry_c = entry.clone();
    dialog.connect_response(None, move |_, r| {
        let title = entry_c.text().trim().to_string();
        if r == "ok" && !title.is_empty() {
            done(title);
        }
    });
    dialog.present(app.window().as_ref());
    entry.grab_focus();
}

/// グループを作る（作ったら then に ID を渡す）。
pub fn create_group(app: &Rc<App>, then: impl Fn(String) + 'static) {
    let a = app.clone();
    ask_name(app, s::library_group_create(), s::song_menu_create(), "", move |title| {
        let id = a.podcasts.library.create_group(&title);
        a.toast(&s::library_group_created(&title));
        then(id);
        refresh();
    });
}

fn rename_group(app: &Rc<App>, id: &str, title: &str) {
    let (a, id) = (app.clone(), id.to_string());
    ask_name(app, s::library_group_rename_title(), s::library_group_save(), title, move |title| {
        a.podcasts.library.rename_group(&id, &title);
        refresh();
    });
}

fn delete_group(app: &Rc<App>, id: &str, title: &str) {
    let dialog = adw::AlertDialog::builder().heading(s::library_group_delete_title(title)).body(s::library_group_delete_body()).default_response("cancel").close_response("cancel").build();
    dialog.add_response("cancel", s::common_cancel());
    dialog.add_response("delete", s::library_group_delete());
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    let (a, id) = (app.clone(), id.to_string());
    dialog.connect_response(None, move |_, r| {
        if r == "delete" {
            a.podcasts.library.delete_group(&id);
            refresh();
        }
    });
    dialog.present(app.window().as_ref());
}

/// 「グループに移す」: 今あるグループの一覧と「新しいグループ」から選ぶ。
fn move_to_group(app: &Rc<App>, keys: &[String]) {
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
    let dialog = adw::AlertDialog::builder().heading(s::library_group_move()).extra_child(&list).close_response("cancel").build();
    dialog.add_response("cancel", s::common_cancel());
    let library = app.podcasts.library.clone();
    let current = keys.first().and_then(|k| library.state().group_of(k).map(String::from));
    for (id, g) in library.state().live_groups() {
        let button = gtk::Button::builder().label(&g.title).css_classes(["flat"]).sensitive(current.as_deref() != Some(id.as_str())).build();
        if let Some(label) = button.child().and_downcast::<gtk::Label>() {
            label.set_xalign(0.0);
        }
        let (a, keys, id, title, dialog) = (app.clone(), keys.to_vec(), id.clone(), g.title.clone(), dialog.clone());
        button.connect_clicked(move |_| {
            for key in &keys {
                a.podcasts.library.move_item(key, Some(&id));
            }
            a.toast(&s::library_group_moved(&title));
            dialog.close();
            refresh();
        });
        list.append(&button);
    }
    let new = gtk::Button::builder().label(s::library_group_new()).css_classes(["flat"]).build();
    if let Some(label) = new.child().and_downcast::<gtk::Label>() {
        label.set_xalign(0.0);
    }
    {
        let (a, keys, dialog) = (app.clone(), keys.to_vec(), dialog.clone());
        new.connect_clicked(move |_| {
            dialog.close();
            let (a2, keys) = (a.clone(), keys.clone());
            create_group(&a, move |id| {
                for key in &keys {
                    a2.podcasts.library.move_item(key, Some(&id));
                }
            });
        });
    }
    list.append(&new);
    dialog.present(app.window().as_ref());
}

/// RSS で登録した番組の並び（変わったかを見るため）。
fn feeds_signature(app: &App) -> Vec<String> {
    let state = app.podcasts.library.state();
    let mut sig: Vec<String> = state.subscriptions.iter().map(|s| format!("{}\n{}", s.feed_url, s.title)).collect();
    sig.extend(state.groups.iter().map(|(id, g)| format!("g:{id}\n{}\n{}\n{}\n{}", g.title, g.order, g.removed, g.items.join("\n"))));
    sig
}

fn subtitle(kind: &str, rest: Option<&str>) -> String {
    match rest.filter(|r| !r.is_empty()) {
        Some(rest) => format!("{kind} • {rest}"),
        None => kind.to_string(),
    }
}

fn playlist_entry(p: PlaylistSummary) -> Entry {
    Entry { title: p.title.clone(), subtitle: subtitle(s::common_playlist(), p.subtitle.as_deref()), thumbnail: p.thumbnail_url.clone(), round: false, key: Some(format!("p-{}", p.playlist_id)), item_key: Some(format!("pl:{}", p.playlist_id)), also_keys: Vec::new(), target: Target::Item(HomeItem::Playlist(p)) }
}

fn artist_entry(a: ArtistSummary) -> Entry {
    Entry { title: a.name.clone(), subtitle: s::sort_artist().into(), thumbnail: a.thumbnail_url.clone(), round: true, key: Some(format!("ar-{}", a.browse_id)), item_key: Some(format!("ar:{}", a.browse_id)), also_keys: Vec::new(), target: Target::Item(HomeItem::Artist(a)) }
}

/// アルバムの補足。YouTube の補足が種類（Album・Single・EP・アルバム・シングル）で始まるときはそのまま使う
/// （頭に「アルバム」を足すと「Album • Album • アーティスト」と二重になる。Windows の AlbumSubtitle と同じ）。
fn album_subtitle(sub: Option<&str>) -> String {
    match sub {
        Some(s) if ["Album", "Single", "EP", "アルバム", "シングル"].contains(&s.split('•').next().unwrap_or("").trim()) => s.to_string(),
        _ => subtitle(s::sort_album(), sub),
    }
}

fn album_entry(a: AlbumSummary) -> Entry {
    Entry { title: a.title.clone(), subtitle: album_subtitle(a.subtitle.as_deref()), thumbnail: a.thumbnail_url.clone(), round: false, key: Some(format!("al-{}", a.browse_id)), item_key: Some(format!("al:{}", a.browse_id)), also_keys: Vec::new(), target: Target::Item(HomeItem::Album(a)) }
}

/// YouTube Music で保存した番組（RSS の番組を除く）。
fn youtube_of(podcasts: &[Entry]) -> Vec<PodcastSummary> {
    podcasts
        .iter()
        .filter_map(|e| match &e.target {
            Target::Podcast(p) if !wave_core::music::feed::is_feed_show(&p.browse_id) => Some(p.clone()),
            _ => None,
        })
        .collect()
}

/// YouTube Music で保存した番組（番組の画面の対の一行・新しいエピソードの重なりを除くのに使う）。
/// 開いているマイライブラリが読み終えていればそれを使い、無ければ読む。読めなければ空。
pub async fn saved_youtube_shows(app: &Rc<App>) -> Vec<PodcastSummary> {
    let cached = CURRENT.with(|c| c.borrow().upgrade()).and_then(|view| {
        let data = view.data.borrow();
        (data.pending == 0 && view.app.repo.client().is_logged_in()).then(|| youtube_of(&data.podcasts))
    });
    if let Some(shows) = cached {
        return shows;
    }
    if !app.repo.client().is_logged_in() {
        return Vec::new();
    }
    let repo = app.repo.clone();
    let shows = runtime::run(async move { repo.library_podcasts().await }).await.unwrap_or_default();
    shows.into_iter().filter(|p| !wave_core::music::feed::is_feed_show(&p.browse_id)).collect()
}

fn podcast_entry(c: PodcastSummary) -> Entry {
    // 作者の頭に種類の表示が付いて来ても二重にしない
    let author = c.author.as_deref().map(wave_core::music::podcast_merge::strip_kind_label);
    Entry { title: c.title.clone(), subtitle: subtitle(s::common_podcast(), author.as_deref()), thumbnail: c.thumbnail_url.clone(), round: false, key: Some(format!("c-{}", c.browse_id)), item_key: Some(podcast_item_key(&c.browse_id)), also_keys: Vec::new(), target: Target::Podcast(c) }
}

/// 番組の鍵（RSS は `rss:` + フィード URL、YouTube の番組は `yt:` + browseId）。
fn keys_of(e: &Entry) -> Vec<String> {
    e.item_key.iter().chain(&e.also_keys).cloned().collect()
}

fn podcast_item_key(browse_id: &str) -> String {
    match wave_core::music::feed::feed_url_of(browse_id) {
        Some(url) => format!("rss:{url}"),
        None => format!("yt:{browse_id}"),
    }
}

fn fixed(title: &str, subtitle: String, target: Target) -> Entry {
    Entry { title: title.into(), subtitle, thumbnail: None, round: false, target, key: None, item_key: None, also_keys: Vec::new() }
}

fn key_of(item: &HomeItem) -> Option<String> {
    match item {
        HomeItem::Playlist(p) => Some(format!("p-{}", p.playlist_id)),
        HomeItem::Artist(a) => Some(format!("ar-{}", a.browse_id)),
        HomeItem::Album(a) => Some(format!("al-{}", a.browse_id)),
        HomeItem::Song(_) => None,
        HomeItem::Podcast(p) => Some(format!("po-{}", p.browse_id)),
    }
}

fn artwork(entry: &Entry, size: i32) -> gtk::Widget {
    artwork_px(entry, size, (size * 2) as u32)
}

fn artwork_px(entry: &Entry, size: i32, px: u32) -> gtk::Widget {
    match entry.target {
        Target::Liked => return track::cover("liked", size),
        Target::Downloads => return track::cover("downloads", size),
        Target::NewEpisodes => return track::cover("episodes", size),
        Target::Group(_) => return track::cover("group", size),
        Target::Back => return track::cover("back", size),
        _ => {}
    }
    let picture = images::square(size);
    if entry.round {
        picture.add_css_class("round");
    }
    picture.load(entry.thumbnail.as_deref(), px);
    picture.root.clone().upcast()
}

/// artwork の大きさを変える（画像の枠は Overlay の下の Box、固定の絵は Box と中の絵）。
fn resize_artwork(widget: &gtk::Widget, size: i32) {
    let frame = if widget.is::<gtk::Overlay>() { widget.first_child() } else { Some(widget.clone()) };
    let Some(frame) = frame else { return };
    frame.set_size_request(size, size);
    if let Some(image) = frame.first_child().and_then(|c| c.downcast::<gtk::Image>().ok()) {
        image.set_pixel_size(size * 2 / 5);
    }
}

fn row(entry: &Entry) -> gtk::ListBoxRow {
    let row = gtk::Box::builder().spacing(12).margin_top(4).margin_bottom(4).build();
    row.append(&artwork(entry, 48));
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).build();
    text.append(&gtk::Label::builder().label(&entry.title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build());
    text.append(&gtk::Label::builder().label(&entry.subtitle).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["caption", "dim-label"]).build());
    row.append(&text);
    gtk::ListBoxRow::builder().child(&row).build()
}

/// グリッドの1枚（名前だけ）。画像は大きくしても粗くならないよう、いちばん大きいタイルに足りる解像度で読む。
fn card(entry: &Entry, size: i32) -> gtk::FlowBoxChild {
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
    column.append(&artwork_px(entry, size, 400));
    column.append(&gtk::Label::builder().label(&entry.title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(1).css_classes(["caption"]).build());
    gtk::FlowBoxChild::builder().child(&column).build()
}
