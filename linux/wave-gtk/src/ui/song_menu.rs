//! 曲のメニュー（行の右端の「…」と右クリック。Mac・Windows と同じ並び）: 次に再生・キューに追加・ダウンロード・プレイリストに追加（新しいプレイリストも）・
//! 高く評価した曲に追加（評価済みなら削除）・
//! このプレイリストから削除・曲のラジオ・アルバムへ・アーティストへ・リンクをコピー。
//! RSS のエピソードは YouTube の曲ではないので、プレイリストに追加・高く評価・ラジオ・共有を出さない（ダウンロードは出す。Mac と同じ）。

use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;
use wave_core::ai::check::{AiCheckResult, AiVerdict};
use wave_core::music::models::{AddToPlaylistResult, HomeItem, Song};
use wave_desktop::ai_check::Outcome;

use super::pages;
use super::shell::App;
use crate::s;
use crate::runtime;

/// 「このプレイリストから削除」に要るもの（プレイリストの ID と、曲の項目の ID と、外したあとに呼ぶもの）。
pub struct Removal {
    pub playlist_id: String,
    pub set_video_id: String,
    pub on_removed: Rc<dyn Fn()>,
}

/// メニューに足す項目（統計の行の「YouTube Music の曲に対応づける…」など）。
#[derive(Default)]
pub struct Extras {
    /// 通常のメニューの末尾に足す項目（ラベル, 押したときの動き）。
    pub items: Vec<(String, Rc<dyn Fn()>)>,
    /// true なら通常のメニューは出さず、items だけを出す（YouTube Music に見つからなかった曲）。
    pub only: bool,
}

/// 行の右端に置く「…」のボタン。right_click_target に渡した部品では右クリックでも同じメニューを開く。
pub fn button(app: &Rc<App>, song: &Song, removal: Option<Removal>, right_click_target: Option<&gtk::Widget>) -> gtk::MenuButton {
    button_with(app, song, removal, right_click_target, Extras::default())
}

/// 項目を足せる「…」のボタン。
pub fn button_with(app: &Rc<App>, song: &Song, removal: Option<Removal>, right_click_target: Option<&gtk::Widget>, extras: Extras) -> gtk::MenuButton {
    let button = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text(s::common_more()).valign(gtk::Align::Center).css_classes(["flat", "circular"]).build();
    // メニューは開くときに作る（自分のプレイリストの一覧は後から届くので、開いた時点のものを並べる）
    let (app, song) = (app.clone(), song.clone());
    let removal = removal.map(Rc::new);
    let weak = button.downgrade();
    let extras = Rc::new(extras);
    button.set_create_popup_func(move |button| {
        let (menu, actions) = if extras.only { (gio::Menu::new(), gio::SimpleActionGroup::new()) } else { build(&app, &song, removal.clone()) };
        add_extras(&menu, &actions, &extras);
        button.insert_action_group("song", Some(&actions));
        button.set_menu_model(Some(&menu));
    });
    if let Some(target) = right_click_target {
        let click = gtk::GestureClick::builder().button(3).build();
        click.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let Some(button) = weak.upgrade() {
                button.popup();
            }
        });
        target.add_controller(click);
    }
    button
}

fn add_extras(menu: &gio::Menu, actions: &gio::SimpleActionGroup, extras: &Extras) {
    if extras.items.is_empty() {
        return;
    }
    let section = gio::Menu::new();
    for (i, (label, run)) in extras.items.iter().enumerate() {
        let name = format!("extra{i}");
        section.append(Some(label), Some(&format!("song.{name}")));
        let (action, run) = (gio::SimpleAction::new(&name, None), run.clone());
        action.connect_activate(move |_, _| run());
        actions.add_action(&action);
    }
    menu.append_section(None, &section);
}

/// 札の右クリックのメニュー（SPEC「札」。Windows と同じ）: 開かずに鳴らす「再生」。曲の札はその下に曲のメニュー。
/// 番組の札には出さない。play を false にすると「再生」を足さない（新しいエピソードの札）。on_play は鳴らす前に呼ぶ（検索の履歴）。
pub fn add_card_menu(app: &Rc<App>, widget: &impl IsA<gtk::Widget>, item: HomeItem, play: bool, on_play: Option<Rc<dyn Fn()>>) {
    if matches!(item, HomeItem::Podcast(_)) {
        return;
    }
    let right = gtk::GestureClick::builder().button(3).build();
    let (app, weak) = (app.clone(), widget.as_ref().downgrade());
    right.connect_pressed(move |gesture, _, x, y| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        let Some(anchor) = weak.upgrade() else { return };
        let (menu, actions) = match &item {
            HomeItem::Song(song) => build(&app, song, None),
            _ => (gio::Menu::new(), gio::SimpleActionGroup::new()),
        };
        if play {
            let section = gio::Menu::new();
            section.append(Some(s::common_play()), Some("song.play"));
            menu.prepend_section(None, &section);
            let action = gio::SimpleAction::new("play", None);
            let (app, item, on_play) = (app.clone(), item.clone(), on_play.clone());
            action.connect_activate(move |_, _| {
                if let Some(f) = &on_play {
                    f();
                }
                super::track::play_item(&app, &item);
            });
            actions.add_action(&action);
        }
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.insert_action_group("song", Some(&actions));
        popover.set_parent(&anchor);
        popover.set_has_arrow(false);
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.connect_closed(|p| {
            let p = p.clone();
            // メニューの項目の動きが終わってから外す
            gtk::glib::idle_add_local_once(move || p.unparent());
        });
        popover.popup();
    });
    widget.add_controller(right);
}

fn build(app: &Rc<App>, song: &Song, removal: Option<Rc<Removal>>) -> (gio::Menu, gio::SimpleActionGroup) {
    let actions = gio::SimpleActionGroup::new();
    let menu = gio::Menu::new();
    let add = |name: &str, f: Box<dyn Fn(Option<&gtk::glib::Variant>)>, with_target: bool| {
        let action = gio::SimpleAction::new(name, with_target.then_some(gtk::glib::VariantTy::STRING));
        action.connect_activate(move |_, target| f(target));
        actions.add_action(&action);
    };

    let queue_section = gio::Menu::new();
    queue_section.append(Some(s::common_play_next()), Some("song.play-next"));
    queue_section.append(Some(s::common_add_to_queue()), Some("song.add-queue"));
    // RSS のエピソードは YouTube の曲ではない（プレイリスト・評価・ラジオ・共有のリンクが無い。ADR-0012）
    let external = wave_core::music::feed::is_external(&song.video_id);
    // ダウンロード（取っていれば「ダウンロードを削除」。ライブ配信は取らない。RSS のエピソードは取れる）
    if !song.is_live {
        let state = app.downloads.state(&song.video_id);
        let single = app.downloads.manifest().is_single(&song.video_id);
        if single || state == crate::downloads::SongState::Done && !app.downloads.manifest().is_wanted(&song.video_id) {
            queue_section.append(Some(s::common_remove_download()), Some("song.undownload"));
        } else if state == crate::downloads::SongState::None {
            queue_section.append(Some(s::common_download()), Some("song.download"));
        }
        let (app_d, song_d) = (app.clone(), song.clone());
        add("download", Box::new(move |_| {
            app_d.downloads.download_song(&song_d);
            app_d.toast(s::song_menu_added_to_downloads());
        }), false);
        let (app_u, id) = (app.clone(), song.video_id.clone());
        add("undownload", Box::new(move |_| {
            app_u.downloads.remove_song(&id);
            app_u.toast(s::song_menu_download_removed());
        }), false);
    }
    menu.append_section(None, &queue_section);
    {
        let (app, song) = (app.clone(), song.clone());
        add("play-next", Box::new(move |_| {
            // ほかの端末を映している間は、その端末のキューへの追加として知らせる（連携の側が出す）
            let remote = app.connect.mirror().is_some();
            app.playback.play_next(song.clone());
            if !remote {
                app.toast(&s::song_menu_will_play_next(&song.title));
            }
        }), false);
    }
    {
        let (app, song) = (app.clone(), song.clone());
        add("add-queue", Box::new(move |_| {
            // ほかの端末を映している間は、その端末のキューへの追加として知らせる（連携の側が出す）
            let remote = app.connect.mirror().is_some();
            app.playback.add_to_queue(song.clone());
            if !remote {
                app.toast(&s::song_menu_added_to_queue(&song.title));
            }
        }), false);
    }

    // ログインしていなければ出さない（押せないものは出さない。Mac・Windows と同じ）
    if app.repo.client().is_logged_in() && (!external || removal.is_some()) {
        let playlist_section = gio::Menu::new();
        let submenu = gio::Menu::new();
        submenu.append(Some(s::song_menu_new_playlist()), Some("song.new-playlist"));
        let editable = app.editable_playlists.borrow().clone();
        if !editable.is_empty() {
            let list = gio::Menu::new();
            for p in &editable {
                let item = gio::MenuItem::new(Some(&p.title), None);
                item.set_action_and_target_value(Some("song.add-to"), Some(&p.playlist_id.to_variant()));
                list.append_item(&item);
            }
            submenu.append_section(None, &list);
        }
        if !external {
            playlist_section.append_submenu(Some(s::common_save_to_playlist()), &submenu);
        }
        // 高く評価した曲に足す・外す。高く評価した曲の一覧を読んであればそれで、無ければ開いた時点の評価を読んでから外すほうに替える
        if !external {
            match super::track::liked_known(&song.video_id) {
                Some(true) => playlist_section.append(Some(s::song_menu_remove_from_liked_music()), Some("song.unlike")),
                Some(false) => playlist_section.append(Some(s::common_add_to_liked_music()), Some("song.like")),
                None => {
                    playlist_section.append(Some(s::common_add_to_liked_music()), Some("song.like"));
                    let (repo, id, section) = (app.repo.clone(), song.video_id.clone(), playlist_section.clone());
                    gtk::glib::spawn_future_local(async move {
                        let status = runtime::run(async move { repo.like_status(&id).await }).await;
                        if let Ok(Some(wave_core::music::models::LikeStatus::Like)) = status {
                            for i in 0..section.n_items() {
                                if section.item_attribute_value(i, "action", None).and_then(|v| v.get::<String>()).as_deref() == Some("song.like") {
                                    section.remove(i);
                                    section.insert(i, Some(s::song_menu_remove_from_liked_music()), Some("song.unlike"));
                                    break;
                                }
                            }
                        }
                    });
                }
            }
            for (name, liked) in [("like", true), ("unlike", false)] {
                let (app, song) = (app.clone(), song.clone());
                add(name, Box::new(move |_| {
                    let (app, song) = (app.clone(), song.clone());
                    gtk::glib::spawn_future_local(async move {
                        let (repo, id) = (app.repo.clone(), song.video_id.clone());
                        let ok = runtime::run(async move { repo.set_liked(&id, liked).await }).await.is_ok();
                        if ok {
                            super::track::set_liked(&song.video_id, liked);
                        }
                        app.toast(match (ok, liked) {
                            (true, true) => s::song_menu_added_to_liked_music(),
                            (true, false) => s::song_menu_removed_from_liked_music(),
                            (false, _) => s::song_menu_couldnt_update_your_likes(),
                        });
                    });
                }), false);
            }
        }
        if removal.is_some() {
            playlist_section.append(Some(s::song_menu_remove_from_this_playlist()), Some("song.remove"));
        }
        menu.append_section(None, &playlist_section);
        {
            let (app, song, editable) = (app.clone(), song.clone(), editable.clone());
            add("add-to", Box::new(move |target| {
                let Some(id) = target.and_then(|t| t.get::<String>()) else { return };
                let title = editable.iter().find(|p| p.playlist_id == id).map(|p| p.title.clone()).unwrap_or_default();
                add_to(&app, &song, &id, &title, false);
            }), true);
        }
        {
            let (app, song) = (app.clone(), song.clone());
            add("new-playlist", Box::new(move |_| new_playlist(&app, &song)), false);
        }
        if let Some(removal) = removal {
            let (app, song) = (app.clone(), song.clone());
            add("remove", Box::new(move |_| {
                let (app, song, removal) = (app.clone(), song.clone(), removal.clone());
                gtk::glib::spawn_future_local(async move {
                    let (repo, playlist, set_id, video) = (app.repo.clone(), removal.playlist_id.clone(), removal.set_video_id.clone(), song.video_id.clone());
                    if runtime::run(async move { repo.remove_from_playlist(&playlist, &video, &set_id).await }).await {
                        app.toast(s::song_menu_removed_from_playlist());
                        (removal.on_removed)();
                    } else {
                        app.toast(s::song_menu_couldnt_remove_it_from_the());
                    }
                });
            }), false);
        }
    }

    let go_section = gio::Menu::new();
    if !external {
        go_section.append(Some(s::song_menu_start_radio()), Some("song.radio"));
        let (app, song) = (app.clone(), song.clone());
        add("radio", Box::new(move |_| app.playback.play_list(vec![song.clone()], 0)), false);
    }
    if let Some((album_id, album_title)) = song.album.as_ref().and_then(|a| Some((a.browse_id.clone()?, a.title.clone()))) {
        go_section.append(Some(s::song_menu_go_to_album()), Some("song.album"));
        let app = app.clone();
        add("album", Box::new(move |_| app.push(pages::album(&app, &album_id, &album_title))), false);
    }
    let artists: Vec<(String, String)> = song.artists.iter().filter_map(|a| Some((a.browse_id.clone()?, a.name.clone()))).collect();
    for (id, name) in &artists {
        let label = if artists.len() > 1 { format!("{}{name}", s::song_menu_go_to_artist_label()) } else { s::song_menu_go_to_artist().to_string() };
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(Some("song.artist"), Some(&id.to_variant()));
        go_section.append_item(&item);
    }
    if !artists.is_empty() {
        let app = app.clone();
        add("artist", Box::new(move |target| {
            let Some(id) = target.and_then(|t| t.get::<String>()) else { return };
            let name = artists.iter().find(|(a, _)| *a == id).map(|(_, n)| n.clone()).unwrap_or_default();
            app.push(pages::artist(&app, &id, &name));
        }), true);
    }
    menu.append_section(None, &go_section);

    // AI 生成か Claude に調べてもらう（調べている間は押せない。RSS のエピソードには出さない。Mac と同じ）
    if !external {
        let ask = gio::Menu::new();
        ask.append(Some(s::ai_check_ask_claude_if_its_ai()), Some("song.ai-check"));
        menu.append_section(None, &ask);
        let action = gio::SimpleAction::new("ai-check", None);
        action.set_enabled(!app.ai_check.checking(&song.video_id));
        let (app, song) = (app.clone(), song.clone());
        action.connect_activate(move |_, _| ask_claude_if_ai(&app, song.clone(), false));
        actions.add_action(&action);
    }

    if !external {
        let share = gio::Menu::new();
        share.append(Some(s::song_menu_copy_song_link()), Some("song.copy-link"));
        menu.append_section(None, &share);
        let (app, link) = (app.clone(), format!("https://music.youtube.com/watch?v={}", song.video_id));
        add("copy-link", Box::new(move |_| {
            if let Some(display) = gtk::gdk::Display::default() {
                display.clipboard().set_text(&link);
            }
            app.toast(s::common_link_copied());
        }), false);
    }
    (menu, actions)
}

/// 調べて、知らせ（トースト）か結果の画面を出す。
pub fn ask_claude_if_ai(app: &Rc<App>, song: Song, again: bool) {
    let weak = Rc::downgrade(app);
    let show: Rc<dyn Fn(Outcome)> = Rc::new(move |outcome| {
        let Some(app) = weak.upgrade() else { return };
        match outcome {
            Outcome::Message(text) => app.toast(text),
            Outcome::Report(song, result) => ai_report(&app, song, result),
        }
    });
    app.ai_check.check(app.ai.bridge_config(), song, again, show);
}

fn ai_report_title(r: &AiCheckResult) -> String {
    let verdict = match r.verdict {
        AiVerdict::AiGenerated => s::ai_check_likely_ai_generated(),
        AiVerdict::PartlyAi => s::ai_check_may_partly_use_ai(),
        AiVerdict::LikelyHuman => s::ai_check_likely_human_made(),
        AiVerdict::VocalSynth => s::ai_check_vocal_synth_not_generative_ai(),
        AiVerdict::Unknown => s::ai_check_couldnt_tell(),
    };
    if r.by_user {
        return verdict.to_string();
    }
    let level = match r.confidence.as_str() {
        "high" => s::ai_check_high(),
        "medium" => s::ai_check_medium(),
        _ => s::ai_check_low(),
    };
    s::ai_check_confidence(verdict, level)
}

/// 結果の画面: 見立てと理由、本人が決めるボタン。
fn ai_report(app: &Rc<App>, song: Song, result: AiCheckResult) {
    let dialog = adw::AlertDialog::builder()
        .heading(ai_report_title(&result))
        .body(format!("{}\n\n{}", result.reason, s::ai_check_claude_cant_hear_the_song()))
        .close_response("close")
        .prefer_wide_layout(false)
        .build();
    dialog.add_response("ai", s::ai_check_mark_as_ai_generated());
    dialog.add_response("not-ai", s::ai_check_mark_as_not_ai());
    if result.by_user {
        dialog.add_response("forget", s::ai_check_clear_my_mark());
        dialog.set_response_appearance("forget", adw::ResponseAppearance::Destructive);
    } else {
        dialog.add_response("again", s::ai_check_ask_again());
    }
    dialog.add_response("close", s::common_close());
    let parent = app.window();
    let app = app.clone();
    dialog.connect_response(None, move |_, response| match response {
        "ai" => app.ai_check.mark(&song, true),
        "not-ai" => app.ai_check.mark(&song, false),
        "forget" => app.ai_check.forget(&song),
        "again" => ask_claude_if_ai(&app, song.clone(), true),
        _ => {}
    });
    dialog.present(parent.as_ref());
}

fn add_to(app: &Rc<App>, song: &Song, playlist_id: &str, title: &str, known_empty: bool) {
    let (app, song, id, title) = (app.clone(), song.clone(), playlist_id.to_string(), title.to_string());
    gtk::glib::spawn_future_local(async move {
        let (repo, video) = (app.repo.clone(), song.video_id.clone());
        let playlist = id.clone();
        let result = runtime::run(async move { repo.add_to_playlist(&playlist, &video, known_empty).await }).await;
        app.toast(&match result {
            AddToPlaylistResult::Added => s::common_added_to(&title),
            AddToPlaylistResult::AlreadyInPlaylist => s::song_menu_already_in(&title),
            AddToPlaylistResult::NotChecked => s::song_menu_couldnt_check_for_duplicates_so().to_string(),
            AddToPlaylistResult::Failed => s::common_couldnt_add_it().to_string(),
        });
    });
}

/// 名前を聞いて非公開のプレイリストを作り、その曲を入れる。
fn new_playlist(app: &Rc<App>, song: &Song) {
    create_playlist(app, Some(song.clone()));
}

/// プレイリストを作る（名前を聞く）。song があれば作ったプレイリストに入れる。欄は曲から作るとき「マイプレイリスト」入りで、空なら作れない（Mac と同じ）。
/// 作れたらマイライブラリを読み直す（作ったものは一覧の先頭にすぐ出る）。
pub fn create_playlist(app: &Rc<App>, song: Option<Song>) {
    let entry = gtk::Entry::builder().placeholder_text(s::song_menu_playlist_name()).text(if song.is_some() { s::song_menu_my_playlist() } else { "" }).activates_default(true).build();
    let dialog = adw::AlertDialog::builder().heading(s::common_create_playlist()).extra_child(&entry).default_response("create").close_response("cancel").build();
    dialog.add_response("cancel", s::common_cancel());
    dialog.add_response("create", s::song_menu_create());
    dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
    let sync = {
        let dialog = dialog.clone();
        move |entry: &gtk::Entry| dialog.set_response_enabled("create", !entry.text().trim().is_empty())
    };
    sync(&entry);
    entry.connect_changed(sync);
    let (app, entry_c) = (app.clone(), entry.clone());
    let parent = app.window();
    dialog.connect_response(None, move |_, response| {
        let title = entry_c.text().trim().to_string();
        if response != "create" || title.is_empty() {
            return;
        }
        let (app, song) = (app.clone(), song.clone());
        gtk::glib::spawn_future_local(async move {
            let repo = app.repo.clone();
            let name = title.clone();
            match runtime::run(async move { repo.create_playlist(&name).await }).await {
                Ok(id) => {
                    match song {
                        // 作ったばかりで空なので、重複を確かめずに入れる
                        Some(song) => add_to(&app, &song, &id, &title, true),
                        None => app.toast(&s::song_menu_created(&title)),
                    }
                    super::library::reload_after_create(&app);
                }
                Err(_) => app.toast(s::song_menu_couldnt_create_the_playlist()),
            }
        });
    });
    dialog.present(parent.as_ref());
    entry.grab_focus();
}

/// RSS の URL でポッドキャストを足す（ライブラリのポッドキャストの「+」と「RSS の URL で追加」。Android・Windows と同じ）。
/// 使える URL（https。http・feed:// は直す）になるまで「追加」は押せない。読めたら登録して番組の画面を開き、読めなければ知らせる。
pub fn add_podcast_by_url(app: &Rc<App>) {
    let entry = gtk::Entry::builder().placeholder_text("https://example.com/feed.xml").input_purpose(gtk::InputPurpose::Url).activates_default(true).build();
    let dialog = adw::AlertDialog::builder().heading(s::podcast_add_title()).body(s::podcast_add_hint()).extra_child(&entry).default_response("add").close_response("cancel").build();
    dialog.add_response("cancel", s::common_cancel());
    dialog.add_response("add", s::podcast_add_add());
    dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
    let sync = {
        let dialog = dialog.clone();
        move |entry: &gtk::Entry| dialog.set_response_enabled("add", wave_core::music::feed::normalize_feed_url(entry.text().trim()).is_some())
    };
    sync(&entry);
    entry.connect_changed(sync);
    let (app, entry_c) = (app.clone(), entry.clone());
    let parent = app.window();
    dialog.connect_response(None, move |_, response| {
        let Some(url) = wave_core::music::feed::normalize_feed_url(entry_c.text().trim()) else { return };
        if response != "add" {
            return;
        }
        let app = app.clone();
        gtk::glib::spawn_future_local(async move {
            match app.podcasts.show(&url, false).await {
                Some(show) => {
                    app.podcasts.library.subscribe(show.subscription());
                    app.toast(&s::podcast_add_added(&show.title));
                    app.push(super::podcasts::show(&app, &wave_core::music::feed::show_browse_id(&url), &show.title));
                }
                None => app.toast(s::podcast_add_couldnt_load()),
            }
        });
    });
    dialog.present(parent.as_ref());
    entry.grab_focus();
}

/// キューをプレイリストとして保存する（SPEC「キューをプレイリストとして保存」）。名前を聞き、キューの全部（聴いた曲・今の曲・先の曲）を
/// 並びの順に入れた非公開のプレイリストを作る。エピソード・ライブ・重複は除く。
pub fn save_queue(app: &Rc<App>) {
    let (songs, _) = app.playback.queue();
    let ids = wave_core::music::save_queue::video_ids_to_save(&songs);
    if ids.is_empty() {
        app.toast(s::song_menu_no_songs_in_the_queue());
        return;
    }
    let entry = gtk::Entry::builder().placeholder_text(s::song_menu_playlist_name()).text(wave_desktop::lang::queue_radio_name(&songs)).activates_default(true).build();
    let dialog = adw::AlertDialog::builder()
        .heading(s::common_save_queue_as_playlist())
        .body(s::song_menu_puts_queue_into_new_playlist(ids.len()))
        .extra_child(&entry)
        .default_response("save")
        .close_response("cancel")
        .build();
    dialog.add_response("cancel", s::common_cancel());
    dialog.add_response("save", s::song_menu_save());
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    let sync = {
        let dialog = dialog.clone();
        move |entry: &gtk::Entry| dialog.set_response_enabled("save", !entry.text().trim().is_empty())
    };
    sync(&entry);
    entry.connect_changed(sync);
    let (app, entry_c) = (app.clone(), entry.clone());
    let parent = app.window();
    dialog.connect_response(None, move |_, response| {
        let title = entry_c.text().trim().to_string();
        if response != "save" || title.is_empty() {
            return;
        }
        let (app, ids) = (app.clone(), ids.clone());
        gtk::glib::spawn_future_local(async move {
            let repo = app.repo.clone();
            let (name, sent, subtitle) = (title.clone(), ids.clone(), wave_desktop::lang::songs(ids.len()));
            match runtime::run(async move { repo.create_playlist_with(&name, &sent, &subtitle).await }).await {
                Ok(_) => {
                    app.toast(&s::song_menu_saved_songs_to(ids.len(), &title));
                    super::library::reload_after_create(&app);
                }
                Err(_) => app.toast(s::song_menu_couldnt_save_the_queue()),
            }
        });
    });
    dialog.present(parent.as_ref());
    entry.grab_focus();
}

/// 評価済みの曲の ✓ ボタンから開く小さなメニュー（Mac の「プレイリストに追加」の画面に当たる）:
/// プレイリストに追加（新しいプレイリストも）と、高く評価した曲から削除。外したら on_unlike を呼ぶ。
pub fn popup_saved(app: &Rc<App>, song: &Song, anchor: &impl IsA<gtk::Widget>, on_unlike: impl Fn() + 'static) {
    let actions = gio::SimpleActionGroup::new();
    let menu = gio::Menu::new();
    let add_section = gio::Menu::new();
    add_section.append(Some(s::song_menu_new_playlist()), Some("saved.new-playlist"));
    let editable = app.editable_playlists.borrow().clone();
    for p in &editable {
        let item = gio::MenuItem::new(Some(&p.title), None);
        item.set_action_and_target_value(Some("saved.add-to"), Some(&p.playlist_id.to_variant()));
        add_section.append_item(&item);
    }
    menu.append_submenu(Some(s::common_save_to_playlist()), &add_section);
    menu.append(Some(s::song_menu_remove_from_liked_music()), Some("saved.unlike"));
    {
        let (app, song) = (app.clone(), song.clone());
        let action = gio::SimpleAction::new("new-playlist", None);
        action.connect_activate(move |_, _| new_playlist(&app, &song));
        actions.add_action(&action);
    }
    {
        let (app, song) = (app.clone(), song.clone());
        let action = gio::SimpleAction::new("add-to", Some(gtk::glib::VariantTy::STRING));
        action.connect_activate(move |_, target| {
            let Some(id) = target.and_then(|t| t.get::<String>()) else { return };
            let title = editable.iter().find(|p| p.playlist_id == id).map(|p| p.title.clone()).unwrap_or_default();
            add_to(&app, &song, &id, &title, false);
        });
        actions.add_action(&action);
    }
    {
        let (app, song) = (app.clone(), song.clone());
        let on_unlike = Rc::new(on_unlike);
        let action = gio::SimpleAction::new("unlike", None);
        action.connect_activate(move |_, _| {
            let (app, id, on_unlike) = (app.clone(), song.video_id.clone(), on_unlike.clone());
            gtk::glib::spawn_future_local(async move {
                let repo = app.repo.clone();
                let video = id.clone();
                match runtime::run(async move { repo.set_liked(&id, false).await }).await {
                    Ok(_) => {
                        super::track::set_liked(&video, false);
                        on_unlike();
                        app.toast(s::song_menu_removed_from_liked_music());
                    }
                    Err(_) => app.toast(s::song_menu_couldnt_remove_it_from_liked()),
                }
            });
        });
        actions.add_action(&action);
    }
    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.insert_action_group("saved", Some(&actions));
    popover.set_parent(anchor);
    popover.connect_closed(|p| {
        let p = p.clone();
        // メニューの項目の動きが終わってから外す
        gtk::glib::idle_add_local_once(move || p.unparent());
    });
    popover.popup();
}

/// キューの行の右クリックのメニュー（Mac のキューの行と同じ）: 曲のメニューの頭に「キューから削除」を足す（今の曲には出さない）。
/// x・y は anchor の中の押した位置。
pub fn popup_queue(app: &Rc<App>, song: &Song, item_id: Option<String>, anchor: &impl IsA<gtk::Widget>, x: f64, y: f64) {
    let (menu, actions) = build(app, song, None);
    if let Some(item_id) = item_id {
        let section = gio::Menu::new();
        section.append(Some(s::song_menu_remove_from_queue()), Some("song.remove-queue"));
        menu.prepend_section(None, &section);
        let action = gio::SimpleAction::new("remove-queue", None);
        let app = app.clone();
        action.connect_activate(move |_, _| {
            app.playback.remove_items(std::slice::from_ref(&item_id));
        });
        actions.add_action(&action);
    }
    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.insert_action_group("song", Some(&actions));
    popover.set_parent(anchor);
    popover.set_has_arrow(false);
    popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    popover.connect_closed(|p| {
        let p = p.clone();
        // メニューの項目の動きが終わってから外す
        gtk::glib::idle_add_local_once(move || p.unparent());
    });
    popover.popup();
}
