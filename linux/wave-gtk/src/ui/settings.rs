//! 設定のページ（右上のアカウントのメニューの「設定」から）。Mac の SettingsPage と同じ並び:
//! アカウント → 再生 → ダウンロード → Discord → Claude → 言語 → このアプリについて。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use wave_core::download::smart::{self, COUNTS, DownloadNetwork};

use super::shell::App;
use super::{images, pages};
use crate::lang;
use crate::s;
use crate::runtime;

pub fn page(app: &Rc<App>) -> adw::NavigationPage {
    let prefs = adw::PreferencesPage::new();
    prefs.add(&account_group(app, &prefs));
    prefs.add(&play_group(app, &prefs));
    prefs.add(&downloads_group(app, &prefs));
    prefs.add(&discord_group(app));
    prefs.add(&ai_mark_group(app));
    prefs.add(&claude_group(app));
    prefs.add(&language_group(app));
    prefs.add(&about_group());
    // 確かめ用: WAVE_DEMO_PAGE=settings-bottom なら、開いて少ししてからページの下（言語・このアプリについて）まで送る
    if std::env::var("WAVE_DEMO_PAGE").as_deref() == Ok("settings-bottom") {
        let prefs = prefs.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
            let mut child = prefs.first_child();
            while let Some(widget) = child {
                if let Some(scroller) = widget.downcast_ref::<gtk::ScrolledWindow>() {
                    let adj = scroller.vadjustment();
                    adj.set_value(adj.upper() - adj.page_size());
                    break;
                }
                child = widget.first_child();
            }
        });
    }
    adw::NavigationPage::builder().title(s::common_settings()).tag("settings").child(&prefs).build()
}

/// アカウント: 写真・名前・状態の文（Premium 音質の可否）・ログアウト（確かめてから）。
fn account_group(app: &Rc<App>, prefs: &adw::PreferencesPage) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(s::common_account()).build();
    let avatar = adw::Avatar::builder().size(56).show_initials(true).build();
    let row = adw::ActionRow::builder().build();
    row.add_prefix(&avatar);
    let logout = gtk::Button::builder().label(s::settings_sign_out()).valign(gtk::Align::Center).build();
    row.add_suffix(&logout);
    group.add(&row);

    let logged_in = app.repo.client().is_logged_in();
    logout.set_visible(logged_in);
    // 名前（None はまだ確かめている。Some(None) は取れなかった）と Premium 音質（None はまだ確かめている）
    let name: Rc<RefCell<Option<Option<String>>>> = Rc::default();
    let premium: Rc<Cell<Option<Option<bool>>>> = Rc::default();
    let show = {
        let (row, name, premium) = (row.clone(), name.clone(), premium.clone());
        Rc::new(move || {
            let (title, state) = account_texts(logged_in, name.borrow().clone(), premium.get());
            row.set_title(&gtk::glib::markup_escape_text(&title));
            row.set_subtitle(&gtk::glib::markup_escape_text(&state));
        })
    };
    show();
    if logged_in {
        let (repo, show_name, avatar, name) = (app.repo.clone(), show.clone(), avatar.clone(), name.clone());
        gtk::glib::spawn_future_local(async move {
            let show = show_name;
            let account = runtime::run(async move { repo.account().await }).await.ok();
            let text = account.as_ref().map(|a| a.name.clone().unwrap_or_default()).filter(|n| !n.is_empty());
            avatar.set_text(text.as_deref());
            if let Some(url) = account.and_then(|a| a.photo_url) {
                images::texture(&url, 112, move |texture| avatar.set_custom_image(Some(&texture)));
            }
            *name.borrow_mut() = Some(text);
            show();
        });
        // 開くたびに確かめる（Windows・Android と同じ）
        let app = app.clone();
        gtk::glib::spawn_future_local(async move {
            premium.set(Some(app.playback.player().premium_audio().await));
            show();
        });
    }
    let prefs = prefs.clone();
    logout.connect_clicked(move |_| {
        let prefs = prefs.clone();
        gtk::glib::spawn_future_local(async move {
            let dialog = adw::AlertDialog::new(Some(s::settings_sign_out_question()), Some(s::settings_this_removes_your_sign_in()));
            dialog.add_responses(&[("cancel", s::common_cancel()), ("logout", s::settings_sign_out())]);
            dialog.set_response_appearance("logout", adw::ResponseAppearance::Destructive);
            dialog.set_close_response("cancel");
            if dialog.choose_future(Some(&prefs)).await == "logout" {
                crate::log_out();
            }
        });
    });
    group
}

/// アカウントの行の題と状態の文（Mac の AccountState.titleText・stateText と同じ）。
/// name: None はまだ確かめている、Some(None) は取れなかった。premium: None はまだ確かめている、Some(None) は分からなかった。
fn account_texts(logged_in: bool, name: Option<Option<String>>, premium: Option<Option<bool>>) -> (String, String) {
    if !logged_in {
        return (s::common_not_signed_in().into(), s::settings_sign_in_to_use_your().into());
    }
    let title = match &name {
        Some(Some(n)) => n.clone(),
        Some(None) => s::settings_couldnt_get_your_account().into(),
        None => s::common_signed_in().into(),
    };
    if name.is_none() && premium.is_none() {
        return (title, s::common_checking_account_ellipsis().into());
    }
    let state = match premium {
        Some(Some(true)) => s::settings_available(),
        Some(Some(false)) => s::settings_unavailable(),
        Some(None) => s::settings_unknown(),
        None => s::common_checking_ellipsis(),
    };
    (title, format!("{}{state}", s::settings_premium_audio_label()))
}

/// 再生: 再生履歴に残す・新作の通知。
fn play_group(app: &Rc<App>, prefs: &adw::PreferencesPage) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(s::common_play()).build();
    let settings = app.downloads.settings.borrow().clone();
    let send_history = adw::SwitchRow::builder()
        .title(s::settings_save_played_songs_to_your())
        .subtitle(s::settings_when_off_songs_you_play())
        .active(settings.send_history)
        .build();
    let sync_youtube = adw::SwitchRow::builder()
        .title(s::settings_sync_youtube_podcast_positions())
        .subtitle(s::settings_sync_youtube_podcast_positions_hint())
        .active(settings.sync_youtube_positions)
        .build();
    let notices = adw::SwitchRow::builder()
        .title(s::settings_new_release_notifications())
        .subtitle(s::settings_notify_when_artists_you_subscribe())
        .active(settings.release_notices)
        .build();
    let record = adw::SwitchRow::builder()
        .title(s::settings_keep_a_listening_log_on())
        .subtitle(s::settings_a_song_counts_once_youve())
        // 英語の説明の「Stats & history」の & を Pango の書式と読んで説明ごと消えるので、書式として読まない
        .use_markup(false)
        .active(settings.record_listens)
        .build();
    let sync = adw::SwitchRow::builder()
        .title(s::settings_sync_the_listening_log_with())
        .subtitle(s::settings_keeps_the_listening_log_in())
        .active(settings.sync_listens)
        .build();
    let erase = adw::ActionRow::builder()
        .title(s::settings_erase_all_stats())
        .subtitle(s::settings_deletes_the_whole_listening_log())
        .build();
    let erase_button = gtk::Button::builder().label(s::settings_erase_ellipsis()).valign(gtk::Align::Center).css_classes(["destructive-action"]).build();
    erase.add_suffix(&erase_button);
    {
        let (app, prefs) = (app.clone(), prefs.clone());
        erase_button.connect_clicked(move |_| {
            let (app, prefs) = (app.clone(), prefs.clone());
            gtk::glib::spawn_future_local(async move {
                let dialog = adw::AlertDialog::new(
                    Some(s::settings_erase_all_stats_question()),
                    Some(s::settings_this_deletes_the_whole_listening()),
                );
                dialog.add_responses(&[("cancel", s::common_cancel()), ("erase", s::settings_erase())]);
                dialog.set_response_appearance("erase", adw::ResponseAppearance::Destructive);
                dialog.set_close_response("cancel");
                if dialog.choose_future(Some(&prefs)).await == "erase" {
                    app.listens.clear();
                }
            });
        });
    }
    group.add(&send_history);
    group.add(&sync_youtube);
    group.add(&record);
    group.add(&sync);
    group.add(&erase);
    group.add(&notices);
    {
        let app = app.clone();
        record.connect_active_notify(move |row| {
            let on = row.is_active();
            app.downloads.update_settings(|s| s.record_listens = on);
        });
    }
    {
        let app = app.clone();
        sync.connect_active_notify(move |row| {
            let on = row.is_active();
            app.downloads.update_settings(|s| s.sync_listens = on);
            // 入れたら中継へ頼み直す（切ったときは、以後頼まず・書かない）
            app.connect.sync_listens_changed();
        });
    }
    {
        let app = app.clone();
        sync_youtube.connect_active_notify(move |row| {
            let on = row.is_active();
            app.downloads.update_settings(|s| s.sync_youtube_positions = on);
            app.podcasts.library.set_sync_youtube(on);
        });
    }
    {
        let app = app.clone();
        send_history.connect_active_notify(move |row| {
            let on = row.is_active();
            app.downloads.update_settings(|s| s.send_history = on);
        });
    }
    {
        // 新作の確かめは毎回この設定を見るので、切り替えはすぐ効く
        let app = app.clone();
        notices.connect_active_notify(move |row| {
            let on = row.is_active();
            app.downloads.update_settings(|s| s.release_notices = on);
        });
    }
    group
}

/// ダウンロード: 通信・スマートダウンロードと曲数・容量と進み具合（開く・すべて削除）。
fn downloads_group(app: &Rc<App>, prefs: &adw::PreferencesPage) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(s::common_downloads()).build();
    let settings = app.downloads.settings.borrow().clone();
    let network = adw::ComboRow::builder()
        .title(s::settings_download_over())
        // 選んだ通信は題の下に出す（右の狭いところでは英語の選び肢が切れる）
        .use_subtitle(true)
        .model(&gtk::StringList::new(&[s::settings_wi_fi_and_other_unmetered(), s::settings_any_network()]))
        .selected(if settings.download_network == DownloadNetwork::Any { 1 } else { 0 })
        .build();
    let smart = adw::SwitchRow::builder()
        .title(s::common_smart_downloads())
        .subtitle(s::settings_automatically_download_songs_youre_likely())
        .active(settings.smart_downloads)
        .build();
    let labels: Vec<String> = COUNTS.iter().map(|c| lang::songs(*c as usize)).collect();
    // 曲数はスマートダウンロードを入れている間だけ出す（Mac と同じ）
    let count = adw::ComboRow::builder()
        .title(s::settings_number_of_songs())
        .model(&gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>()))
        .selected(COUNTS.iter().position(|c| *c == settings.smart_download_count).unwrap_or(1) as u32)
        .visible(settings.smart_downloads)
        .build();
    let limit_labels: Vec<String> = smart::LIMITS_GB.iter().map(|g| if *g == 0 { s::settings_no_limit().to_string() } else { format!("{g} GB") }).collect();
    let limit = adw::ComboRow::builder()
        .title(s::settings_storage_limit())
        .model(&gtk::StringList::new(&limit_labels.iter().map(String::as_str).collect::<Vec<_>>()))
        .selected(smart::LIMITS_GB.iter().position(|g| *g == settings.smart_download_limit_gb).unwrap_or(1) as u32)
        .visible(settings.smart_downloads)
        .build();
    let usage = adw::ActionRow::builder().title(s::common_downloads()).build();
    let open = gtk::Button::builder().label(s::settings_open()).valign(gtk::Align::Center).build();
    let clear = gtk::Button::builder().label(s::common_delete_all()).valign(gtk::Align::Center).css_classes(["destructive-action"]).build();
    usage.add_suffix(&open);
    usage.add_suffix(&clear);
    for row in [network.upcast_ref::<gtk::Widget>(), smart.upcast_ref(), count.upcast_ref(), limit.upcast_ref(), usage.upcast_ref()] {
        group.add(row);
    }
    {
        let app = app.clone();
        network.connect_selected_notify(move |row| {
            let value = if row.selected() == 1 { DownloadNetwork::Any } else { DownloadNetwork::Unmetered };
            app.downloads.update_settings(|s| s.download_network = value);
        });
    }
    {
        let (app, count, limit) = (app.clone(), count.clone(), limit.clone());
        smart.connect_active_notify(move |row| {
            let on = row.is_active();
            count.set_visible(on);
            limit.set_visible(on);
            app.downloads.update_settings(|s| s.smart_downloads = on);
        });
    }
    {
        let app = app.clone();
        limit.connect_selected_notify(move |row| {
            let value = smart::LIMITS_GB[row.selected() as usize % smart::LIMITS_GB.len()];
            app.downloads.update_settings(|s| s.smart_download_limit_gb = value);
        });
    }
    {
        let app = app.clone();
        count.connect_selected_notify(move |row| {
            let value = COUNTS[row.selected() as usize % COUNTS.len()];
            app.downloads.update_settings(|s| s.smart_download_count = value);
        });
    }
    {
        let app = app.clone();
        open.connect_clicked(move |_| app.push(pages::downloads(&app)));
    }
    {
        let (app, prefs) = (app.clone(), prefs.clone());
        clear.connect_clicked(move |_| {
            let (app, prefs) = (app.clone(), prefs.clone());
            gtk::glib::spawn_future_local(async move {
                let dialog = adw::AlertDialog::new(Some(s::common_delete_all_downloads_question()), Some(s::common_this_removes_all_songs_and()));
                dialog.add_responses(&[("cancel", s::common_cancel()), ("delete", s::common_delete_all())]);
                dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
                dialog.set_close_response("cancel");
                if dialog.choose_future(Some(&prefs)).await == "delete" {
                    app.downloads.clear();
                }
            });
        });
    }
    let refresh = {
        let (downloads, clear) = (app.downloads.clone(), clear.clone());
        move |usage: &adw::ActionRow| {
            usage.set_subtitle(&gtk::glib::markup_escape_text(&downloads.status_text()));
            // 何も無いときは押せない
            clear.set_sensitive(!downloads.is_empty());
        }
    };
    let refresh = Rc::new(refresh);
    {
        let refresh = refresh.clone();
        app.downloads.watch(&usage, move |usage| refresh(usage));
    }
    // 取っている途中の % は裏で進むので、開いている間は1秒おきに書き直す（ページを閉じたら止める）
    let weak = usage.downgrade();
    gtk::glib::timeout_add_local(Duration::from_secs(1), move || {
        let Some(usage) = weak.upgrade() else { return gtk::glib::ControlFlow::Break };
        refresh(&usage);
        gtk::glib::ControlFlow::Continue
    });
    group
}

/// Discord: 入り切り・Application ID（打つたびに保存。数字以外は落とす）・状態の文（2秒おき）。
fn discord_group(app: &Rc<App>) -> adw::PreferencesGroup {
    let settings = app.downloads.settings.borrow().clone();
    let group = adw::PreferencesGroup::builder()
        .title("Discord")
        .description(s::settings_create_an_application_named_wave())
        .build();
    let on = adw::SwitchRow::builder()
        .title(s::settings_show_what_youre_playing_on())
        .subtitle(s::settings_shows_listening_to_through_the())
        .active(settings.discord_presence)
        .build();
    let id = adw::EntryRow::builder().title("Application ID").text(settings.discord_client_id.as_deref().unwrap_or("")).build();
    let state = gtk::Label::builder().xalign(0.0).wrap(true).margin_top(8).css_classes(["caption", "dim-label"]).build();
    group.add(&on);
    group.add(&id);
    group.add(&state);
    // 文の部品は弱く持つ（ページを閉じたら、2秒おきの書き直しが止まるように）
    let show_state = {
        let (app, state) = (app.clone(), state.downgrade());
        Rc::new(move || {
            let Some(state) = state.upgrade() else { return };
            let text = discord_state_text(&app);
            state.set_visible(!text.is_empty());
            state.set_label(text);
        })
    };
    show_state();
    {
        let (app, show_state) = (app.clone(), show_state.clone());
        on.connect_active_notify(move |row| {
            let on = row.is_active();
            app.downloads.update_settings(|s| s.discord_presence = on);
            crate::discord_status::push();
            show_state();
        });
    }
    {
        let (app, show_state) = (app.clone(), show_state.clone());
        id.connect_changed(move |row| {
            let text = row.text().to_string();
            let digits = digits_only(&text);
            if digits != text {
                // 貼るときに混ざった空白などは落とす（書き換えは変わった知らせの外で）
                let row = row.clone();
                gtk::glib::idle_add_local_once(move || {
                    row.set_text(&digits);
                    row.set_position(-1);
                });
                return;
            }
            let value = (!digits.is_empty()).then_some(digits);
            if app.downloads.settings.borrow().discord_client_id == value {
                return;
            }
            app.downloads.update_settings(|s| s.discord_client_id = value);
            crate::discord_status::push();
            show_state();
        });
    }
    {
        // つなぎ具合は裏で変わるので、開いている間は2秒おきに書き直す（ページを閉じたら止める）
        let weak = state.downgrade();
        gtk::glib::timeout_add_local(Duration::from_secs(2), move || {
            if weak.upgrade().is_none() {
                return gtk::glib::ControlFlow::Break;
            }
            show_state();
            gtk::glib::ControlFlow::Continue
        });
    }
    group
}

fn digits_only(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// Discord の状態の文（切っていれば空。Mac の discordStateText と同じ）。
fn discord_state_text(app: &App) -> &'static str {
    let settings = app.downloads.settings.borrow();
    if !settings.discord_presence {
        return "";
    }
    if settings.discord_client_id.is_none() {
        return s::settings_enter_the_application_id_to();
    }
    crate::discord_status::status_text()
}

/// 「AI?」の印の入り切り（自前の手がかり。Claude につながなくても出る）。
fn ai_mark_group(app: &Rc<App>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    let mark = adw::SwitchRow::builder()
        .title(s::settings_mark_possible_ai_generated_songs())
        .subtitle(s::settings_shows_an_ai_mark_based())
        .active(app.downloads.settings.borrow().mark_ai_suspected)
        .build();
    group.add(&mark);
    let app = app.clone();
    mark.connect_active_notify(move |row| {
        let on = row.is_active();
        app.downloads.update_settings(|s| s.mark_ai_suspected = on);
        app.ai_check.set_enabled(on);
    });
    group
}

/// Claude: 説明・接続の文字列の欄（伏せ字）・接続・接続を外す・状態の文。トークンはキーリングに置く。
fn claude_group(app: &Rc<App>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(s::ai_title())
        .description(s::settings_run_ai_bridge_py_name())
        .build();
    let state = adw::ActionRow::builder().build();
    let unpair = gtk::Button::builder().label(s::settings_disconnect()).valign(gtk::Align::Center).build();
    state.add_suffix(&unpair);
    // 題の & は書式として読まれるので、書式を切る
    let entry = adw::PasswordEntryRow::builder().title("waveai://pair?u=…&t=…").use_markup(false).build();
    let connect = gtk::Button::builder().label(s::settings_connect()).valign(gtk::Align::Center).css_classes(["suggested-action"]).build();
    entry.add_suffix(&connect);
    group.add(&state);
    group.add(&entry);
    let submit = {
        let (app, entry) = (app.clone(), entry.clone());
        Rc::new(move || {
            let (app, entry) = (app.clone(), entry.clone());
            let text = entry.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            gtk::glib::spawn_future_local(async move {
                if app.ai.pair(&text).await {
                    entry.set_text("");
                } else {
                    app.toast(s::settings_that_isnt_a_wave_claude());
                }
            });
        })
    };
    {
        let submit = submit.clone();
        connect.connect_clicked(move |_| submit());
    }
    // Enter でもつなぐ
    entry.connect_entry_activated(move |_| submit());
    {
        let app = app.clone();
        unpair.connect_clicked(move |_| {
            let app = app.clone();
            gtk::glib::spawn_future_local(async move { app.ai.unpair().await });
        });
    }
    let refresh = {
        let (app, state, unpair) = (app.clone(), state.downgrade(), unpair.downgrade());
        move || {
            let (Some(state), Some(unpair)) = (state.upgrade(), unpair.upgrade()) else { return };
            let name = app.ai.configured();
            let text = match &name {
                Some(name) => s::settings_connected_to(&name),
                None => s::settings_ask_about_lyrics_find_similar().into(),
            };
            state.set_title(&gtk::glib::markup_escape_text(&text));
            unpair.set_visible(name.is_some());
        }
    };
    refresh();
    app.ai.on_change(refresh);
    group
}

/// 言語: 曲名の表記と、窓を閉じたときの動き。画面の言語は端末の言語に従う（アプリの中では選ばない）。
fn language_group(app: &Rc<App>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(s::settings_language()).build();
    let original_titles = adw::SwitchRow::builder()
        .title(s::settings_show_titles_as_released())
        .subtitle(s::settings_keep_song_artist_and_album())
        .active(app.downloads.settings.borrow().original_titles)
        .build();
    group.add(&original_titles);
    let keep_playing = adw::SwitchRow::builder()
        .title(s::settings_keep_playing_when_the_window())
        .subtitle(s::settings_closing_with_keeps_wave_running())
        .active(app.downloads.settings.borrow().keep_playing_when_closed)
        .build();
    group.add(&keep_playing);
    {
        let app = app.clone();
        keep_playing.connect_active_notify(move |row| {
            let on = row.is_active();
            app.downloads.update_settings(|s| s.keep_playing_when_closed = on);
        });
    }
    {
        // 次の読み取り（ページを開く・検索する）から効く
        let app = app.clone();
        original_titles.connect_active_notify(move |row| {
            let on = row.is_active();
            app.downloads.update_settings(|s| s.original_titles = on);
            app.repo.client().set_original_titles(on);
        });
    }
    group
}

/// このアプリについて: 版・ログインの置き場所・データの場所（選んでコピーできる）。
fn about_group() -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(s::settings_about()).build();
    let version = adw::ActionRow::builder()
        .title(concat!("wave for Linux ", env!("CARGO_PKG_VERSION")))
        .subtitle(s::settings_your_sign_in_and_claude())
        .build();
    let data = gtk::glib::user_data_dir().join("wave");
    let place = adw::ActionRow::builder()
        .title(s::settings_data_folder())
        .subtitle(gtk::glib::markup_escape_text(&data.display().to_string()))
        .subtitle_selectable(true)
        .build();
    group.add(&version);
    group.add(&place);
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_texts_follow_the_checks() {
        assert_eq!(account_texts(false, None, None), (s::common_not_signed_in().into(), s::settings_sign_in_to_use_your().into()));
        assert_eq!(account_texts(true, None, None), (s::common_signed_in().into(), s::common_checking_account_ellipsis().into()));
        assert_eq!(account_texts(true, Some(Some("名前".into())), None), ("名前".into(), s::settings_premium_audio_checking_ellipsis().into()));
        assert_eq!(account_texts(true, Some(Some("名前".into())), Some(Some(true))), ("名前".into(), s::settings_premium_audio_available().into()));
        assert_eq!(account_texts(true, Some(None), Some(None)), (s::settings_couldnt_get_your_account().into(), s::settings_premium_audio_unknown().into()));
        assert_eq!(account_texts(true, None, Some(Some(false))), (s::common_signed_in().into(), s::settings_premium_audio_unavailable().into()));
    }

    #[test]
    fn discord_id_keeps_only_digits() {
        assert_eq!(digits_only(" 12 34a\n56 "), "123456");
    }
}
