//! 統計と再生履歴のページ（ADR-0018。Windows の StatsPage と同じ）。期間（7日・30日・1年・すべて・日付の範囲）で、
//! 回数・時間・曲数・連続日数・よく聴く曲とアーティスト・端末別を出し、下に同じ期間の聴いた順の履歴を並べる。
//! 曲の行は、アルバムなどの曲の一覧と同じ行（track::track_row）。行はまず覚えてある分だけで出し、アートワークの無い行は
//! 裏で YouTube Music を探して、見つかった行から差し替える。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;
use wave_core::music::models::Song;
use wave_core::stats::summary::{self, StatsPeriod};
use wave_core::stats::{Day, ListenEntry, Ranked, SOURCE_SPOTIFY_IMPORT, Zone, history_import, spotify_import, takeout_import};
use wave_desktop::listen_store::LocalZone;
use wave_desktop::stats_import;

use super::images;
use super::shell::App;
use super::song_menu::Extras;
use super::track::{self, Columns, Row, RowExtras};
use crate::lang;
use crate::runtime;

const HISTORY_STEP: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Week,
    Month,
    Year,
    All,
    Custom,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn is_unmatched(song: &Song) -> bool {
    song.video_id.starts_with("spotify:")
}

/// 「2026-11-29」
fn date_text(day: Day) -> String {
    let (y, m, d) = day.ymd();
    format!("{y:04}-{m:02}-{d:02}")
}

fn day_title(day: Day) -> String {
    let today = LocalZone.day_of(now_ms());
    if day == today {
        lang::t("今日", "Today").into()
    } else if day == today.add(-1) {
        lang::t("昨日", "Yesterday").into()
    } else {
        let (y, m, d) = day.ymd();
        if lang::ja() { format!("{y}年{m}月{d}日") } else { format!("{} {d}, {y}", ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(m - 1) as usize]) }
    }
}

fn duration_text(seconds: i64) -> String {
    if seconds >= 3600 {
        if lang::ja() { format!("{} 時間 {} 分", seconds / 3600, seconds % 3600 / 60) } else { format!("{} h {} m", seconds / 3600, seconds % 3600 / 60) }
    } else if lang::ja() {
        format!("{} 分", seconds / 60)
    } else {
        format!("{} min", seconds / 60)
    }
}

fn plays_text(plays: u32) -> String {
    if lang::ja() { format!("{plays} 回") } else { format!("{plays} plays") }
}

fn clock_text(ms: i64) -> String {
    let local = (ms + LocalZone.offset_secs(ms) * 1000).div_euclid(1000).rem_euclid(86_400);
    format!("{:02}:{:02}", local / 3600, local % 3600 / 60)
}

fn device_name(app: &App, id: &str) -> String {
    if let Some(rest) = id.strip_prefix(spotify_import::DEVICE_PREFIX) {
        format!("Spotify（{rest}）")
    } else if id == takeout_import::DEVICE_ID {
        lang::t("Google のデータ（Takeout）", "Google data (Takeout)").into()
    } else if id == history_import::DEVICE_ID {
        lang::t("YouTube Music の履歴（全端末）", "YouTube Music history (all devices)").into()
    } else if id == app.listens.device_id() {
        lang::t("この端末", "This device").into()
    } else {
        format!("{}{}", lang::t("端末 ", "Device "), id.chars().take(6).collect::<String>())
    }
}

/// Spotify の曲のリンク。記録に曲の URI があればその曲、無ければ（通常版の書き出し）曲名とアーティストでの検索のリンク。
pub fn spotify_link(e: &ListenEntry) -> String {
    const MARKER: &str = "spotify:track:";
    if let Some(i) = e.video_id.find(MARKER) {
        let id = &e.video_id[i + MARKER.len()..];
        if !id.is_empty() {
            return format!("https://open.spotify.com/track/{id}");
        }
    }
    format!("https://open.spotify.com/search/{}", percent_encode(&format!("{} {}", e.title, e.artist)))
}

fn percent_encode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// 曲の行の並び（よく聴く曲・履歴）。行と同じ並びで、曲・記録・添える文・日を持つ。
struct SongList {
    list: gtk::ListBox,
    songs: RefCell<Vec<Song>>,
    entries: RefCell<Vec<ListenEntry>>,
    notes: RefCell<Vec<String>>,
    days: RefCell<Vec<Day>>,
}

impl SongList {
    fn new(grouped: bool) -> Rc<Self> {
        track::ensure_style();
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).activate_on_single_click(false).css_classes(["track-list"]).build();
        let this = Rc::new(Self { list, songs: RefCell::default(), entries: RefCell::default(), notes: RefCell::default(), days: RefCell::default() });
        if grouped {
            let weak = Rc::downgrade(&this);
            this.list.set_header_func(move |row, before| {
                let Some(this) = weak.upgrade() else { return };
                let days = this.days.borrow();
                let day = days.get(row.index().max(0) as usize).copied();
                let before_day = before.and_then(|b| days.get(b.index().max(0) as usize).copied());
                if day.is_some() && day != before_day {
                    row.set_header(Some(&gtk::Label::builder().label(day_title(day.unwrap())).xalign(0.0).margin_top(16).margin_bottom(4).margin_start(4).css_classes(["title-3"]).build()));
                } else {
                    row.set_header(None::<&gtk::Widget>);
                }
            });
        }
        this
    }

    fn clear(&self) {
        self.list.remove_all();
        self.songs.borrow_mut().clear();
        self.entries.borrow_mut().clear();
        self.notes.borrow_mut().clear();
        self.days.borrow_mut().clear();
    }

    fn len(&self) -> usize {
        self.songs.borrow().len()
    }
}

struct Stats {
    app: Rc<App>,
    mode: Cell<Mode>,
    from: Cell<Day>,
    to: Cell<Day>,
    chips: Vec<(Mode, gtk::Button)>,
    range_bar: gtk::Box,
    from_button: gtk::MenuButton,
    to_button: gtk::MenuButton,
    from_calendar: gtk::Calendar,
    to_calendar: gtk::Calendar,
    setting_pickers: Cell<bool>,
    body: gtk::Box,
    empty: gtk::Label,
    history_title: gtk::Label,
    history: Rc<SongList>,
    top: RefCell<Option<Rc<SongList>>>,
    more: gtk::Button,
    busy: adw::Spinner,
    version: Cell<u64>,
    recent: RefCell<Vec<ListenEntry>>,
    loading_more: Cell<bool>,
    pending_art: Cell<u32>,
    artist_ids: RefCell<HashMap<String, String>>,
}

/// 統計と再生履歴のページ。
pub fn page(app: &Rc<App>) -> adw::NavigationPage {
    track::ensure_style();
    let today = LocalZone.day_of(now_ms());
    let mut chips = Vec::new();
    let chip_row = gtk::Box::builder().spacing(8).build();
    for (mode, title) in [
        (Mode::Week, lang::t("7日", "7 days")),
        (Mode::Month, lang::t("30日", "30 days")),
        (Mode::Year, lang::t("1年", "1 year")),
        (Mode::All, lang::t("すべて", "All time")),
        (Mode::Custom, lang::t("期間を指定", "Custom range")),
    ] {
        let chip = track::chip(title, mode == Mode::Month);
        chip_row.append(&chip);
        chips.push((mode, chip));
    }
    let from_calendar = gtk::Calendar::new();
    let to_calendar = gtk::Calendar::new();
    let from_button = gtk::MenuButton::builder().popover(&gtk::Popover::builder().child(&from_calendar).build()).build();
    let to_button = gtk::MenuButton::builder().popover(&gtk::Popover::builder().child(&to_calendar).build()).build();
    let range_bar = gtk::Box::builder().spacing(8).visible(false).build();
    range_bar.append(&gtk::Label::builder().label(lang::t("開始日", "From")).css_classes(["dim-label"]).build());
    range_bar.append(&from_button);
    range_bar.append(&gtk::Label::builder().label(lang::t("から", "to")).css_classes(["dim-label"]).build());
    range_bar.append(&to_button);
    range_bar.append(&gtk::Label::builder().label(lang::t("まで（この日を含む）", "(inclusive)")).css_classes(["dim-label"]).build());

    let import = gtk::Button::builder().label(lang::t("履歴を取り込む（Google・Spotify）", "Import history (Google, Spotify)")).build();
    let busy = adw::Spinner::builder().width_request(20).height_request(20).visible(false).build();
    let import_row = gtk::Box::builder().spacing(12).build();
    import_row.append(&import);
    import_row.append(&busy);

    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(20).margin_top(12).build();
    let empty = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label"]).visible(false).build();
    let history_title = gtk::Label::builder().label(lang::t("再生履歴", "History")).xalign(0.0).margin_top(8).css_classes(["title-2"]).visible(false).build();
    let history = SongList::new(true);
    let more = gtk::Button::builder().label(lang::t("もっと見る", "Show more")).halign(gtk::Align::Start).visible(false).build();

    let column = super::pages::page_column();
    column.append(&track::page_title(lang::t("統計・再生履歴", "Stats & history")));
    column.append(&chip_row);
    column.append(&range_bar);
    column.append(&import_row);
    column.append(&empty);
    column.append(&body);
    column.append(&history_title);
    column.append(&history.list);
    column.append(&more);
    let scroller = super::pages::scrolling_column(&column);

    let stats = Rc::new(Stats {
        app: app.clone(),
        mode: Cell::new(Mode::Month),
        from: Cell::new(today.add(-30)),
        to: Cell::new(today),
        chips,
        range_bar,
        from_button,
        to_button,
        from_calendar,
        to_calendar,
        setting_pickers: Cell::new(false),
        body,
        empty,
        history_title,
        history,
        top: RefCell::default(),
        more: more.clone(),
        busy,
        version: Cell::new(0),
        recent: RefCell::default(),
        loading_more: Cell::new(false),
        pending_art: Cell::new(0),
        artist_ids: RefCell::default(),
    });
    stats.sync_pickers();
    for (mode, chip) in stats.chips.clone() {
        let stats = stats.clone();
        chip.connect_clicked(move |_| {
            stats.mode.set(mode);
            stats.render();
        });
    }
    for (calendar, is_from) in [(stats.from_calendar.clone(), true), (stats.to_calendar.clone(), false)] {
        let stats = stats.clone();
        calendar.connect_day_selected(move |calendar| stats.picked(calendar, is_from));
    }
    {
        let stats = stats.clone();
        import.connect_clicked(move |_| {
            let again = stats.clone();
            import_dialog(&stats.app, Rc::new(move || again.render()));
        });
    }
    {
        let stats = stats.clone();
        more.connect_clicked(move |_| stats.append_history());
    }
    {
        let stats = stats.clone();
        track::on_near_bottom(&scroller, move || {
            if stats.more.is_visible() {
                stats.append_history();
            }
        });
    }
    stats.history.list.connect_row_activated({
        let stats = stats.clone();
        move |_, row| stats.play_from(&stats.history, row.index().max(0) as usize)
    });
    stats.render();
    // ほかの端末の聴取ログが届いたら、開いている統計を読み直す（画面が無くなったら外れる）
    {
        let weak = Rc::downgrade(&stats);
        app.connect.on_stats_changed(move || match weak.upgrade() {
            Some(stats) => {
                stats.render();
                true
            }
            None => false,
        });
    }
    // 開いたときにも YouTube Music の履歴を取り込む（裏でも定期的に取り込んでいる）
    {
        let stats = stats.clone();
        gtk::glib::spawn_future_local(async move {
            let record = stats.app.downloads.settings.borrow().record_listens;
            if stats_import::sync_history(&stats.app.repo, &stats.app.listens, record).await > 0 {
                stats.render();
            }
        });
    }
    // 確かめ用: WAVE_DEMO_SCROLL=ピクセル で、開いて少ししたらそこまで送る
    if let Some(px) = std::env::var("WAVE_DEMO_SCROLL").ok().and_then(|v| v.parse::<f64>().ok()) {
        let scroller = scroller.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_secs(4), move || scroller.vadjustment().set_value(px));
    }
    adw::NavigationPage::builder().title(lang::t("統計・再生履歴", "Stats & history")).tag("stats").child(&scroller).build()
}

impl Stats {
    fn sync_pickers(&self) {
        self.setting_pickers.set(true);
        for (calendar, button, day) in [(&self.from_calendar, &self.from_button, self.from.get()), (&self.to_calendar, &self.to_button, self.to.get())] {
            let (y, m, d) = day.ymd();
            if let Ok(date) = gtk::glib::DateTime::from_local(y as i32, m as i32, d as i32, 0, 0, 0.0) {
                calendar.select_day(&date);
            }
            button.set_label(&date_text(day));
        }
        self.setting_pickers.set(false);
    }

    /// どの日も選べる。開始日を終了日より後にしたら終了日を同じ日に、終了日を開始日より前にしたら開始日を同じ日に、もう一方を合わせる。
    fn picked(self: &Rc<Self>, calendar: &gtk::Calendar, is_from: bool) {
        if self.setting_pickers.get() {
            return;
        }
        let date = calendar.date();
        let day = Day::from_ymd(date.year() as i64, date.month() as i64, date.day_of_month() as i64);
        if is_from {
            self.from.set(day);
            if day > self.to.get() {
                self.to.set(day);
            }
        } else {
            self.to.set(day);
            if day < self.from.get() {
                self.from.set(day);
            }
        }
        self.sync_pickers();
        self.from_button.popdown();
        self.to_button.popdown();
        if self.mode.get() == Mode::Custom {
            self.render();
        }
    }

    fn range(&self) -> (i64, i64) {
        let now = now_ms();
        match self.mode.get() {
            Mode::Week => summary::period_range(StatsPeriod::Week, now),
            Mode::Month => summary::period_range(StatsPeriod::Month, now),
            Mode::Year => summary::period_range(StatsPeriod::Year, now),
            Mode::All => summary::period_range(StatsPeriod::All, now),
            Mode::Custom => summary::range_ms(self.from.get(), self.to.get(), &LocalZone),
        }
    }

    fn render(self: &Rc<Self>) {
        let version = self.version.get() + 1;
        self.version.set(version);
        for (mode, chip) in &self.chips {
            track::set_chip(chip, *mode == self.mode.get());
        }
        self.range_bar.set_visible(self.mode.get() == Mode::Custom);
        while let Some(child) = self.body.first_child() {
            self.body.remove(&child);
        }
        self.history.clear();
        *self.top.borrow_mut() = None;
        self.recent.borrow_mut().clear();
        self.history_title.set_visible(false);
        self.more.set_visible(false);
        let total = self.app.listens.len();
        self.empty.set_visible(total == 0);
        self.empty.set_label(if self.app.downloads.settings.borrow().record_listens {
            lang::t("まだ記録がありません。曲を30秒（短い曲は半分）聴くと、ここに数えられます。", "Nothing recorded yet. A song counts once you've listened to 30 seconds (half for short ones).")
        } else {
            lang::t("聴いた記録は切ってあります（設定）。", "Listening history is turned off (Settings).")
        });
        if total == 0 {
            return;
        }
        let s = match self.mode.get() {
            Mode::Custom => self.app.listens.summarize_range(self.from.get(), self.to.get(), 10),
            Mode::Week => self.app.listens.summarize(StatsPeriod::Week, 10),
            Mode::Month => self.app.listens.summarize(StatsPeriod::Month, 10),
            Mode::Year => self.app.listens.summarize(StatsPeriod::Year, 10),
            Mode::All => self.app.listens.summarize(StatsPeriod::All, 10),
        };
        let tiles = gtk::Box::builder().spacing(32).build();
        tiles.append(&tile(&s.plays.to_string(), lang::t("回聴いた", "plays")));
        tiles.append(&tile(&duration_text(s.seconds), lang::t("聴いた時間", "listening time")));
        tiles.append(&tile(&s.distinct_songs.to_string(), lang::t("曲", "songs")));
        tiles.append(&tile(&format!("{} / {}", s.current_streak, s.longest_streak), lang::t("連続日数（今 / 最長）", "streak days (now / best)")));
        self.body.append(&tiles);
        if let (Some(from), Some(to)) = (s.longest_start, s.longest_end) {
            let (a, b) = (date_text(from), date_text(to));
            self.body.append(
                &gtk::Label::builder()
                    .label(if lang::ja() {
                        format!("最長の連続は {a} 〜 {b}（期間にかかわらず全記録から数えた日数。この間は毎日 1 曲以上）")
                    } else {
                        format!("Longest streak: {a} to {b} (counted over all records, regardless of the period above)")
                    })
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["dim-label"])
                    .build(),
            );
        }
        let (since, until) = self.range();
        let (first_of_song, first_of_artist) = self.app.listens.with_entries(|entries| {
            let mut recent: Vec<ListenEntry> = entries.iter().filter(|e| e.played_at_ms >= since && e.played_at_ms <= until).cloned().collect();
            recent.sort_by(|a, b| b.played_at_ms.cmp(&a.played_at_ms));
            *self.recent.borrow_mut() = recent;
            let (mut songs, mut artists) = (HashMap::new(), HashMap::new());
            let want_songs: std::collections::HashSet<&str> = s.top_songs.iter().map(|r| r.key.as_str()).collect();
            let want_artists: std::collections::HashSet<&str> = s.top_artists.iter().map(|r| r.key.as_str()).collect();
            for e in entries {
                if want_songs.contains(e.video_id.as_str()) {
                    songs.entry(e.video_id.clone()).or_insert_with(|| e.clone());
                }
                if want_artists.contains(e.artist.as_str()) {
                    artists.entry(e.artist.clone()).or_insert_with(|| e.clone());
                }
            }
            (songs, artists)
        });

        // 覚えてある分でまず全部出し、アートワークの無い行は裏で探して差し替える
        let top = SongList::new(false);
        for (i, r) in s.top_songs.iter().enumerate() {
            if let Some(entry) = first_of_song.get(&r.key) {
                self.push_row(&top, entry.clone(), i + 1, plays_text(r.plays), None, version);
            }
        }
        top.list.connect_row_activated({
            let (this, top) = (self.clone(), top.clone());
            move |_, row| this.play_from(&top, row.index().max(0) as usize)
        });
        self.body.append(&section(lang::t("よく聴く曲", "Top songs"), &top.list));
        *self.top.borrow_mut() = Some(top);
        self.body.append(&self.artist_section(&s.top_artists, &first_of_artist, version));
        if !s.by_device.is_empty() {
            self.body.append(&self.device_section(&s.by_device));
        }
        self.history_title.set_visible(!self.recent.borrow().is_empty());
        self.append_history();
    }

    /// 履歴を続けて出す。今の並びの下に足すだけで、上へ戻らない。
    fn append_history(self: &Rc<Self>) {
        if self.loading_more.replace(true) {
            return;
        }
        let version = self.version.get();
        let shown = self.history.len();
        let chunk: Vec<ListenEntry> = self.recent.borrow().iter().skip(shown).take(HISTORY_STEP).cloned().collect();
        for (i, e) in chunk.into_iter().enumerate() {
            let day = LocalZone.day_of(e.played_at_ms);
            let note = clock_text(e.played_at_ms);
            self.push_row(&self.history, e, shown + i + 1, note, Some(day), version);
        }
        self.more.set_visible(self.history.len() < self.recent.borrow().len());
        self.loading_more.set(false);
    }

    /// 1行を足す。覚えていない曲は、裏で探して差し替える。
    fn push_row(self: &Rc<Self>, list: &Rc<SongList>, entry: ListenEntry, number: usize, note: String, day: Option<Day>, version: u64) {
        let (song, known) = self.app.listen_art.quick(&entry);
        let index = list.len();
        list.songs.borrow_mut().push(song.clone());
        list.entries.borrow_mut().push(entry.clone());
        list.notes.borrow_mut().push(note.clone());
        list.days.borrow_mut().push(day.unwrap_or(Day(0)));
        let _ = number;
        list.list.append(&self.make_row(&song, &entry, index, &note));
        if !known {
            self.upgrade(list, index, entry, version);
        }
    }

    fn make_row(self: &Rc<Self>, song: &Song, entry: &ListenEntry, index: usize, note: &str) -> gtk::ListBoxRow {
        let mut items: Vec<(String, Rc<dyn Fn()>)> = Vec::new();
        let unmatched = is_unmatched(song);
        {
            let (this, entry) = (self.clone(), entry.clone());
            let label = if unmatched { lang::t("YouTube Music の曲に対応づける…", "Match to a YouTube Music song…") } else { lang::t("別の YouTube Music の曲に対応づける…", "Match to another YouTube Music song…") };
            items.push((label.into(), Rc::new(move || this.match_dialog(entry.clone()))));
        }
        if entry.source == SOURCE_SPOTIFY_IMPORT {
            let (app, entry) = (self.app.clone(), entry.clone());
            items.push((
                lang::t("Spotify のリンクをコピー", "Copy Spotify link").into(),
                Rc::new(move || {
                    if let Some(display) = gtk::gdk::Display::default() {
                        display.clipboard().set_text(&spotify_link(&entry));
                    }
                    app.toast(lang::t("リンクをコピーしました", "Link copied"));
                }),
            ));
        }
        track::track_row_with(&self.app, Row { number: index + 1, song: song.clone(), removal: None }, Columns::SHORT, RowExtras { note: Some(note.to_string()), menu: Extras { items, only: unmatched } })
    }

    /// 行を新しい曲に差し替える（スクロールはそのまま）。
    fn replace_row(self: &Rc<Self>, list: &Rc<SongList>, index: usize, song: Song) {
        let Some(old) = list.list.row_at_index(index as i32) else { return };
        let (Some(entry), Some(note)) = (list.entries.borrow().get(index).cloned(), list.notes.borrow().get(index).cloned()) else { return };
        list.songs.borrow_mut()[index] = song.clone();
        let row = self.make_row(&song, &entry, index, &note);
        list.list.remove(&old);
        list.list.insert(&row, index as i32);
    }

    fn upgrade(self: &Rc<Self>, list: &Rc<SongList>, index: usize, entry: ListenEntry, version: u64) {
        self.pending_art.set(self.pending_art.get() + 1);
        self.busy.set_visible(true);
        let (this, list) = (self.clone(), list.clone());
        gtk::glib::spawn_future_local(async move {
            let found = this.app.listen_art.song(&this.app.repo, &entry).await;
            if version == this.version.get() && let Some(found) = found {
                let same_entry = list.entries.borrow().get(index).is_some_and(|e| e.id == entry.id);
                if same_entry && list.songs.borrow().get(index) != Some(&found) {
                    this.replace_row(&list, index, found);
                }
            }
            this.finish_art();
        });
    }

    fn finish_art(&self) {
        let left = self.pending_art.get().saturating_sub(1);
        self.pending_art.set(left);
        if left == 0 {
            self.busy.set_visible(false);
            self.app.listen_art.save();
        }
    }

    /// 一覧に出ている順のまま、押した行から流す。YouTube Music に見つからなかった曲は再生できないので、キューに入れない。
    fn play_from(&self, list: &Rc<SongList>, index: usize) {
        let songs = list.songs.borrow();
        let Some(clicked) = songs.get(index) else { return };
        if is_unmatched(clicked) {
            self.app.toast(lang::t("YouTube Music に見つからなかった曲は再生できません", "This song wasn't found on YouTube Music, so it can't be played"));
            return;
        }
        let playable: Vec<(usize, Song)> = songs.iter().cloned().enumerate().filter(|(_, s)| !is_unmatched(s)).collect();
        let position = playable.iter().position(|(i, _)| *i == index).unwrap_or(0);
        drop(songs);
        self.app.playback.play_list(playable.into_iter().map(|(_, s)| s).collect(), position);
    }

    /// 対応づけた曲と同じ曲名・アーティストの行を、新しい曲に差し替える。
    fn refresh_matched(self: &Rc<Self>, changed: &ListenEntry) {
        let top = self.top.borrow().clone();
        for list in top.into_iter().chain(std::iter::once(self.history.clone())) {
            let hits: Vec<(usize, ListenEntry)> = list.entries.borrow().iter().enumerate().filter(|(_, e)| e.title == changed.title && e.artist == changed.artist).map(|(i, e)| (i, e.clone())).collect();
            for (i, e) in hits {
                let (song, _) = self.app.listen_art.quick(&e);
                self.replace_row(&list, i, song);
            }
        }
    }

    // MARK: アーティスト・端末

    fn artist_section(self: &Rc<Self>, rows: &[Ranked], firsts: &HashMap<String, ListenEntry>, version: u64) -> gtk::Widget {
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).activate_on_single_click(true).css_classes(["track-list"]).build();
        let names: Vec<String> = rows.iter().map(|r| r.name.clone()).collect();
        for (i, r) in rows.iter().enumerate() {
            let art = images::square(40);
            art.add_css_class("circular");
            let detail = format!("{} • {}", plays_text(r.plays), duration_text(r.seconds));
            let menu = self.artist_menu(&r.name);
            let row = plain_row(i + 1, Some(&art), None, &r.name, &detail, Some(&menu));
            list.append(&row);
            if let Some(entry) = firsts.get(&r.key) {
                let (song, known) = self.app.listen_art.quick(entry);
                art.load(song.thumbnail_url.as_deref(), 80);
                if !known {
                    self.pending_art.set(self.pending_art.get() + 1);
                    self.busy.set_visible(true);
                    let (this, entry, art) = (self.clone(), entry.clone(), art.clone());
                    gtk::glib::spawn_future_local(async move {
                        let found = this.app.listen_art.song(&this.app.repo, &entry).await;
                        if version == this.version.get() && let Some(url) = found.and_then(|s| s.thumbnail_url) {
                            art.load(Some(&url), 80);
                        }
                        this.finish_art();
                    });
                }
            }
        }
        let this = self.clone();
        list.connect_row_activated(move |_, row| {
            if let Some(name) = names.get(row.index().max(0) as usize) {
                this.play_artist(name.clone(), false);
            }
        });
        section(lang::t("よく聴くアーティスト", "Top artists"), &list)
    }

    fn device_section(&self, rows: &[Ranked]) -> gtk::Widget {
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["track-list"]).build();
        for (i, r) in rows.iter().enumerate() {
            let detail = format!("{} • {}", plays_text(r.plays), duration_text(r.seconds));
            list.append(&plain_row(i + 1, None, Some("computer-symbolic"), &device_name(&self.app, &r.name), &detail, None));
        }
        section(lang::t("端末別", "By device"), &list)
    }

    fn artist_menu(self: &Rc<Self>, name: &str) -> gtk::MenuButton {
        let button = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text(lang::t("その他", "More")).valign(gtk::Align::Center).css_classes(["flat", "circular"]).build();
        let actions = gio::SimpleActionGroup::new();
        let menu = gio::Menu::new();
        for (id, label, shuffle, open) in [("play", lang::t("再生", "Play"), false, false), ("shuffle", lang::t("シャッフル再生", "Shuffle play"), true, false), ("open", lang::t("アーティストのページを開く", "Open artist page"), false, true)] {
            menu.append(Some(label), Some(&format!("artist.{id}")));
            let (this, name) = (self.clone(), name.to_string());
            let action = gio::SimpleAction::new(id, None);
            action.connect_activate(move |_, _| if open { this.open_artist(name.clone()) } else { this.play_artist(name.clone(), shuffle) });
            actions.add_action(&action);
        }
        button.insert_action_group("artist", Some(&actions));
        button.set_menu_model(Some(&menu));
        button
    }

    /// 名前から YouTube Music のアーティストを探す（同じ名前を優先し、無ければ最初の候補）。見つけた ID は覚える。
    async fn artist_id(self: &Rc<Self>, name: &str) -> Option<String> {
        if let Some(id) = self.artist_ids.borrow().get(name) {
            return Some(id.clone());
        }
        let repo = self.app.repo.clone();
        let query = name.to_string();
        let page = runtime::run(async move { repo.search_artists(&query, None).await }).await.ok()?;
        let hit = page.items.iter().find(|a| a.name.trim().eq_ignore_ascii_case(name.trim())).or(page.items.first())?;
        self.artist_ids.borrow_mut().insert(name.to_string(), hit.browse_id.clone());
        Some(hit.browse_id.clone())
    }

    /// そのアーティストの曲を流す（アーティストのページの再生と同じ: 人気の曲から、続けて「すべての曲」）。
    fn play_artist(self: &Rc<Self>, name: String, shuffle: bool) {
        let this = self.clone();
        gtk::glib::spawn_future_local(async move {
            let Some(id) = this.artist_id(&name).await else {
                this.app.toast(lang::t("アーティストが見つかりませんでした", "Couldn't find the artist"));
                return;
            };
            let repo = this.app.repo.clone();
            let artist_id = id.clone();
            match runtime::run(async move { repo.artist(&artist_id).await }).await {
                Ok(page) if !page.top_songs.is_empty() => this.app.playback.play_artist(&id, page.top_songs, 0, shuffle, page.all_songs_playlist_id),
                _ => this.app.toast(lang::t("アーティストの曲を読み込めませんでした", "Couldn't load the artist's songs")),
            }
        });
    }

    fn open_artist(self: &Rc<Self>, name: String) {
        let this = self.clone();
        gtk::glib::spawn_future_local(async move {
            match this.artist_id(&name).await {
                Some(id) => this.app.push(super::pages::artist(&this.app, &id, &name)),
                None => this.app.toast(lang::t("アーティストが見つかりませんでした", "Couldn't find the artist")),
            }
        });
    }

    // MARK: 対応づけ

    /// YouTube Music で曲を探して選び、この曲名・アーティストの対応として覚える。
    fn match_dialog(self: &Rc<Self>, entry: ListenEntry) {
        let search = gtk::Entry::builder().text(format!("{} {}", entry.title, entry.artist)).hexpand(true).build();
        let go = gtk::Button::builder().label(lang::t("探す", "Search")).build();
        let bar = gtk::Box::builder().spacing(8).build();
        bar.append(&search);
        bar.append(&go);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).css_classes(["boxed-list"]).build();
        let scroller = gtk::ScrolledWindow::builder().child(&list).height_request(320).hscrollbar_policy(gtk::PolicyType::Never).build();
        let note = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label"]).build();
        let ok = gtk::Button::builder().label(lang::t("対応づける", "Match")).sensitive(false).css_classes(["suggested-action"]).halign(gtk::Align::End).build();
        let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_top(12).margin_bottom(16).margin_start(16).margin_end(16).build();
        column.append(&gtk::Label::builder().label(format!("{} • {}", entry.title, entry.artist)).xalign(0.0).wrap(true).css_classes(["dim-label"]).build());
        column.append(&bar);
        column.append(&scroller);
        column.append(&note);
        column.append(&ok);
        let dialog = adw::Dialog::builder().title(lang::t("YouTube Music の曲に対応づける", "Match to a YouTube Music song")).content_width(500).child(&column).build();
        let found: Rc<RefCell<Vec<Song>>> = Rc::default();
        let run_search = {
            let (this, search, list, note, found) = (self.clone(), search.clone(), list.clone(), note.clone(), found.clone());
            Rc::new(move || {
                let query = search.text().trim().to_string();
                if query.is_empty() {
                    return;
                }
                note.set_label(lang::t("探しています…", "Searching…"));
                let (this, list, note, found) = (this.clone(), list.clone(), note.clone(), found.clone());
                gtk::glib::spawn_future_local(async move {
                    let repo = this.app.repo.clone();
                    let result = runtime::run(async move { repo.search_songs(&query, None).await }).await;
                    list.remove_all();
                    found.borrow_mut().clear();
                    match result {
                        Ok(page) => {
                            for song in &page.songs {
                                list.append(&candidate_row(song));
                            }
                            note.set_label(if page.songs.is_empty() { lang::t("見つかりませんでした。言葉を変えて探してください", "Nothing found. Try different words") } else { "" });
                            *found.borrow_mut() = page.songs;
                        }
                        Err(_) => note.set_label(lang::t("検索できませんでした", "Search failed")),
                    }
                });
            })
        };
        {
            let run = run_search.clone();
            go.connect_clicked(move |_| run());
        }
        {
            let run = run_search.clone();
            search.connect_activate(move |_| run());
        }
        {
            let ok = ok.clone();
            list.connect_row_selected(move |_, row| ok.set_sensitive(row.is_some()));
        }
        {
            let (this, list, found, dialog, entry) = (self.clone(), list.clone(), found.clone(), dialog.clone(), entry.clone());
            ok.connect_clicked(move |_| {
                let Some(row) = list.selected_row() else { return };
                let Some(song) = found.borrow().get(row.index().max(0) as usize).cloned() else { return };
                this.app.listen_art.set_match(&entry, &song);
                this.refresh_matched(&entry);
                dialog.close();
            });
        }
        run_search();
        dialog.present(self.app.window().as_ref());
    }
}

fn candidate_row(song: &Song) -> gtk::ListBoxRow {
    let line = gtk::Box::builder().spacing(12).margin_top(4).margin_bottom(4).margin_start(8).margin_end(8).build();
    let art = images::square(40);
    art.load(song.thumbnail_url.as_deref(), 80);
    line.append(&art.root);
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).spacing(2).hexpand(true).build();
    text.append(&gtk::Label::builder().label(&song.title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(1).hexpand(true).build());
    text.append(&gtk::Label::builder().label(song.subtitle()).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(1).css_classes(["caption", "dim-label"]).build());
    line.append(&text);
    gtk::ListBoxRow::builder().child(&line).build()
}

fn tile(value: &str, label: &str) -> gtk::Widget {
    let tile = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
    tile.append(&gtk::Label::builder().label(value).xalign(0.0).css_classes(["title-1"]).build());
    tile.append(&gtk::Label::builder().label(label).xalign(0.0).css_classes(["caption", "dim-label"]).build());
    tile.upcast()
}

fn section(title: &str, list: &gtk::ListBox) -> gtk::Widget {
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
    column.append(&gtk::Label::builder().label(title).xalign(0.0).css_classes(["title-3"]).build());
    column.append(list);
    column.upcast()
}

/// 曲の行と同じ寸法（高さ 56・順位 32・画像 40）の行。画像が無いものはアイコン。
fn plain_row(rank: usize, art: Option<&images::Art>, icon: Option<&str>, name: &str, detail: &str, menu: Option<&gtk::MenuButton>) -> gtk::ListBoxRow {
    let line = gtk::Box::builder().spacing(12).height_request(56).build();
    line.append(&gtk::Label::builder().label(rank.to_string()).xalign(1.0).width_request(32).css_classes(["dim-label", "numeric"]).build());
    if let Some(art) = art {
        line.append(&art.root);
    } else if let Some(icon) = icon {
        let frame = gtk::Box::builder().width_request(40).height_request(40).halign(gtk::Align::Start).valign(gtk::Align::Center).hexpand(false).css_classes(["artwork-frame"]).build();
        frame.append(&gtk::Image::builder().icon_name(icon).pixel_size(18).halign(gtk::Align::Center).valign(gtk::Align::Center).hexpand(true).vexpand(true).build());
        line.append(&frame);
    }
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).hexpand(true).spacing(2).build();
    text.append(&gtk::Label::builder().label(name).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(1).hexpand(true).build());
    text.append(&gtk::Label::builder().label(detail).xalign(0.0).css_classes(["caption", "dim-label"]).build());
    line.append(&text);
    if let Some(menu) = menu {
        line.append(menu);
    }
    gtk::ListBoxRow::builder().child(&line).build()
}

// MARK: 取り込みの窓

/// 履歴の取り込みの窓: Google（Takeout）の書き出し方とリンク、ZIP・JSON・フォルダをドラッグして置く場所、ファイルを選ぶボタン。
/// Spotify の案内は窓には出さない（置かれたファイルから Spotify の履歴も探して取り込む）。取り込んだら on_done を呼ぶ。
pub fn import_dialog(app: &Rc<App>, on_done: Rc<dyn Fn()>) {
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_top(12).margin_bottom(16).margin_start(16).margin_end(16).build();
    column.append(
        &gtk::Label::builder()
            .label(lang::t(
                "Google のデータのダウンロード（Takeout）で「YouTube と YouTube Music」の「履歴」だけを選び、形式を「JSON」にして書き出します。届いた ZIP をそのまま置けます。",
                "In Google Takeout, pick only the “History” of “YouTube and YouTube Music”, set the format to JSON and export. Drop the ZIP as is.",
            ))
            .wrap(true)
            .xalign(0.0)
            .max_width_chars(48)
            .build(),
    );
    column.append(&gtk::LinkButton::with_label(stats_import::TAKEOUT_URL, "takeout.google.com"));
    let zone = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).halign(gtk::Align::Fill).height_request(96).css_classes(["card"]).build();
    zone.append(&gtk::Image::builder().icon_name("document-send-symbolic").pixel_size(28).margin_top(18).build());
    zone.append(&gtk::Label::builder().label(lang::t("ZIP・JSON・フォルダをここへドラッグして置く", "Drop a ZIP, JSON or folder here")).margin_bottom(18).css_classes(["dim-label"]).build());
    column.append(&zone);
    let pick_file = gtk::Button::builder().label(lang::t("ファイルを選ぶ…", "Choose files…")).build();
    let pick_folder = gtk::Button::builder().label(lang::t("フォルダを選ぶ…", "Choose a folder…")).build();
    let buttons = gtk::Box::builder().spacing(8).halign(gtk::Align::Start).build();
    buttons.append(&pick_file);
    buttons.append(&pick_folder);
    column.append(&buttons);
    let result = gtk::Label::builder().xalign(0.0).wrap(true).max_width_chars(48).build();
    column.append(&result);
    let dialog = adw::Dialog::builder().title(lang::t("履歴を取り込む", "Import listening history")).content_width(520).child(&column).build();

    let import: Rc<dyn Fn(Vec<std::path::PathBuf>)> = {
        let (app, result) = (app.clone(), result.clone());
        Rc::new(move |paths| {
            if paths.is_empty() {
                return;
            }
            result.set_label(lang::t("取り込んでいます…", "Importing…"));
            let (app, result, on_done) = (app.clone(), result.clone(), on_done.clone());
            gtk::glib::spawn_future_local(async move {
                let listens = app.listens.clone();
                let outcome = runtime::run(async move { stats_import::import_paths(&listens, &paths) }).await;
                result.set_label(&match outcome {
                    Err(_) => lang::t("読み込めませんでした", "Couldn't read the files").to_string(),
                    Ok(r) if r.found == 0 => lang::t(
                        "履歴のファイルが見つかりません（watch-history.json、Streaming_History_Audio_*.json、StreamingHistory_music_*.json）。Google は JSON 形式で書き出してください",
                        "No history files found (watch-history.json, Streaming_History_Audio_*.json, StreamingHistory_music_*.json). Export Google data in JSON format",
                    )
                    .to_string(),
                    Ok(r) => {
                        on_done();
                        if lang::ja() {
                            format!("取り込みました: Google {} 件、Spotify {} 件（すでにある分・30 秒に満たない分などは飛ばしました）", r.google, r.spotify)
                        } else {
                            format!("Imported: Google {}, Spotify {} (duplicates and plays under 30 s skipped)", r.google, r.spotify)
                        }
                    }
                });
            });
        })
    };
    let target = gtk::DropTarget::new(gtk::gdk::FileList::static_type(), gtk::gdk::DragAction::COPY);
    {
        let import = import.clone();
        target.connect_drop(move |_, value, _, _| {
            let Ok(files) = value.get::<gtk::gdk::FileList>() else { return false };
            import(files.files().iter().filter_map(|f| f.path()).collect());
            true
        });
    }
    zone.add_controller(target);
    {
        let (import, app) = (import.clone(), app.clone());
        pick_file.connect_clicked(move |_| {
            let (import, window) = (import.clone(), app.window());
            gtk::glib::spawn_future_local(async move {
                let filter = gtk::FileFilter::new();
                filter.set_name(Some("ZIP / JSON"));
                for pattern in ["*.zip", "*.json"] {
                    filter.add_pattern(pattern);
                }
                let filters = gio::ListStore::new::<gtk::FileFilter>();
                filters.append(&filter);
                let chooser = gtk::FileDialog::builder().title(lang::t("履歴のファイルを選ぶ", "Choose history files")).filters(&filters).build();
                if let Ok(files) = chooser.open_multiple_future(window.as_ref()).await {
                    import((0..files.n_items()).filter_map(|i| files.item(i).and_downcast::<gio::File>()).filter_map(|f| f.path()).collect());
                }
            });
        });
    }
    {
        let (import, app) = (import.clone(), app.clone());
        pick_folder.connect_clicked(move |_| {
            let (import, window) = (import.clone(), app.window());
            gtk::glib::spawn_future_local(async move {
                let chooser = gtk::FileDialog::builder().title(lang::t("履歴のフォルダを選ぶ", "Choose a history folder")).build();
                if let Ok(folder) = chooser.select_folder_future(window.as_ref()).await {
                    import(folder.path().into_iter().collect());
                }
            });
        });
    }
    dialog.present(app.window().as_ref());
}
