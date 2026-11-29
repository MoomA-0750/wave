//! wave の Linux（GNOME）版。画面は GTK4 + libadwaita で作り、YouTube Music とのやり取りは wave-core に任せる。

mod login;
mod ui;
mod video;

// 画面に依らない部分は wave-desktop（QML 版と共有）。crate::playback などの名前のまま使う
use wave_desktop::{ai_chat, browser_login, connect, discord_status, downloads, keyring, lang, mpris, playback, runtime, settings};

use adw::prelude::*;
use wave_core::innertube::InnerTube;
use wave_core::music::repository::MusicRepository;

const APP_ID: &str = "xyz.mooma0750.wave";

fn main() -> gtk::glib::ExitCode {
    // 画面の言語（設定の「画面の言語」か端末の言語）。文言と YouTube の hl はこれに従う
    wave_desktop::lang::init(&wave_desktop::settings::Settings::load().ui_language);
    // QML 版（wave-qt）の「アプリの中の窓でログイン」から呼ばれる: ログインの窓だけを開き、キーリングに保存したら閉じる
    // （WebKitGTK のログインの窓は GTK 版にしか無いので、QML 版は別の手続きとしてこれを開く）
    if std::env::args().any(|a| a == "--login") {
        let app = adw::Application::builder().application_id("xyz.mooma0750.wave.Login").flags(gtk::gio::ApplicationFlags::NON_UNIQUE).build();
        app.connect_activate(|app| {
            gtk::Window::set_default_icon_name(APP_ID);
            let parent = adw::ApplicationWindow::builder().application(app).title("wave").build();
            let app = app.clone();
            login::open(&parent, move |credentials| {
                eprintln!("login-only saved={}", credentials.is_some());
                app.quit();
            });
        });
        return app.run_with_args(&["wave-gtk"]);
    }
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_window);
    app.run()
}

/// 通知を押したとき（新作のアルバム・アーティストを開く）。
fn add_open_actions(app: &adw::Application) {
    for (name, album) in [("open-album", true), ("open-artist", false)] {
        let action = gtk::gio::SimpleAction::new(name, Some(gtk::glib::VariantTy::STRING));
        action.connect_activate(move |_, parameter| {
            let Some(id) = parameter.and_then(|p| p.get::<String>()) else { return };
            let Some(app) = APP.with(|a| a.borrow().clone()) else { return };
            if let Some(window) = app.window() {
                window.present();
            }
            if album {
                app.push(ui::pages::album(&app, &id, lang::t("アルバム", "Album")));
            } else {
                app.push(ui::pages::artist(&app, &id, lang::t("アーティスト", "Artist")));
            }
        });
        app.add_action(&action);
    }
}

thread_local! {
    /// 設定「窓を閉じても再生を続ける」で窓を隠している間、アプリを終わらせない印。
    static HOLD: std::cell::RefCell<Option<gtk::gio::ApplicationHoldGuard>> = const { std::cell::RefCell::new(None) };
    /// 終了を頼まれた（メディアの終了・曲が止まったまま 10 分）。窓を隠さず閉じる。
    static QUITTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 隠していた窓を前に出す。印も外す。
fn show_main_window() {
    HOLD.with(|h| h.borrow_mut().take());
    if let Some(window) = WINDOW.with(|w| w.borrow().clone()) {
        window.present();
    }
}

/// 窓を閉じられたとき: 設定がオンで曲が鳴っているなら、終了せず窓だけ隠す。曲が止まって 10 分たったら終了する。
fn hide_if_keep_playing(window: &adw::ApplicationWindow, playing: impl Fn() -> bool + 'static) -> gtk::glib::Propagation {
    if QUITTING.with(|q| q.get()) || !settings::Settings::load().keep_playing_when_closed || !playing() {
        return gtk::glib::Propagation::Proceed;
    }
    let Some(app) = window.application() else { return gtk::glib::Propagation::Proceed };
    window.set_visible(false);
    HOLD.with(|h| *h.borrow_mut() = Some(app.hold()));
    let (window, mut idle_minutes) = (window.clone(), 0u32);
    gtk::glib::timeout_add_seconds_local(60, move || {
        if HOLD.with(|h| h.borrow().is_none()) {
            return gtk::glib::ControlFlow::Break; // 窓が戻った
        }
        idle_minutes = if playing() { 0 } else { idle_minutes + 1 };
        if idle_minutes >= 10 {
            QUITTING.with(|q| q.set(true));
            HOLD.with(|h| h.borrow_mut().take());
            window.close();
            return gtk::glib::ControlFlow::Break;
        }
        gtk::glib::ControlFlow::Continue
    });
    gtk::glib::Propagation::Stop
}

fn build_window(app: &adw::Application) {
    // 隠している窓があれば、新しく作らずそれを出す（wave をもう一度開いたとき）
    if WINDOW.with(|w| w.borrow().is_some()) && HOLD.with(|h| h.borrow().is_some()) {
        show_main_window();
        return;
    }
    add_open_actions(app);
    // 窓が前面にあるか（端末の連携が、裏でメディアキーを押したときにほかの端末の再生を黙って引き取らないのに使う）
    connect::set_foreground(|| {
        gtk::gio::Application::default()
            .and_then(|app| app.downcast::<gtk::Application>().ok())
            .and_then(|app| app.active_window())
            .is_some_and(|w| w.is_active())
    });
    // ランチャー・Alt+Tab のアイコン（scripts/install.sh で入れた絵）
    gtk::Window::set_default_icon_name(APP_ID);
    let repo = MusicRepository::new(InnerTube::new(&language(), &region()));
    // 曲名を元の表記で（設定）。最初の読み取りから効かせる
    repo.client().set_original_titles(settings::Settings::load().original_titles);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("wave")
        .default_width(1280)
        .default_height(800)
        .content(&toolbar)
        .build();
    toolbar.set_content(Some(&loading_page()));
    window.present();
    let (window, toolbar) = (window.clone(), toolbar.clone());
    gtk::glib::spawn_future_local(async move {
        let saved = keyring::load().await;
        let logged_in = saved.is_some();
        repo.client().set_credentials(saved);
        if logged_in || std::env::var_os("WAVE_SKIP_LOGIN").is_some() {
            show_home(&toolbar, &repo).await;
        } else {
            show_login(&window, &toolbar, &repo);
        }
        snapshot_if_asked(&window);
    });
}

fn loading_page() -> gtk::Widget {
    adw::Spinner::builder().width_request(48).height_request(48).halign(gtk::Align::Center).valign(gtk::Align::Center).build().upcast()
}

/// ログインしていないときの入り口。押すとログインの窓を開き、済んだらホームを出す。
fn show_login(window: &adw::ApplicationWindow, toolbar: &adw::ToolbarView, repo: &MusicRepository) {
    let button = gtk::Button::builder().label(lang::t("ログイン", "Sign in")).halign(gtk::Align::Center).css_classes(["suggested-action", "pill"]).build();
    // ふだんのブラウザでログインしてあれば、それを読んで使う（アプリの中の窓でログインしなくて済む）
    let from_browser = gtk::Button::builder().label(lang::t("ブラウザのログインを使う", "Use browser sign-in")).halign(gtk::Align::Center).css_classes(["pill"]).build();
    let buttons = gtk::Box::new(gtk::Orientation::Vertical, 12);
    buttons.append(&button);
    buttons.append(&from_browser);
    let page = adw::StatusPage::builder()
        .icon_name("audio-x-generic-symbolic")
        .title("wave")
        .description(lang::t("YouTube Music のアカウントでログインしてください", "Sign in with your YouTube Music account"))
        .child(&buttons)
        .build();
    toolbar.set_content(Some(&page));
    {
        let (window, toolbar, repo) = (window.clone(), toolbar.clone(), repo.clone());
        from_browser.connect_clicked(move |b| {
            let (b, window, toolbar, repo) = (b.clone(), window.clone(), toolbar.clone(), repo.clone());
            gtk::glib::spawn_future_local(async move {
                b.set_sensitive(false);
                let ok = login_from_browser(&window, &repo).await;
                b.set_sensitive(true);
                if ok {
                    show_home(&toolbar, &repo).await;
                }
            });
        });
    }
    let (window, toolbar, repo) = (window.clone(), toolbar.clone(), repo.clone());
    button.connect_clicked(move |_| {
        let (toolbar, repo) = (toolbar.clone(), repo.clone());
        login::open(&window, move |credentials| {
            let Some(credentials) = credentials else { return };
            repo.client().set_credentials(Some(credentials));
            let (toolbar, repo) = (toolbar.clone(), repo.clone());
            gtk::glib::spawn_future_local(async move { show_home(&toolbar, &repo).await });
        });
    });
}

/// ブラウザに残っているログインを選んで読み、キーリングに保存する。使えるようになったら true。
async fn login_from_browser(window: &adw::ApplicationWindow, repo: &MusicRepository) -> bool {
    let home = gtk::glib::home_dir();
    let profiles = gtk::gio::spawn_blocking(move || browser_login::find(&home)).await.unwrap_or_default();
    if profiles.is_empty() {
        let dialog = adw::AlertDialog::new(
            Some(lang::t("ブラウザにログインが見つかりません", "No browser sign-in found")),
            Some(lang::t(
                "ふだんのブラウザで music.youtube.com にログインしてから、もう一度「ブラウザのログインを使う」を押してください。\n\n読めるブラウザ: Firefox・Zen・LibreWolf・Floorp・Waterfox・Chrome・Chromium・Brave・Edge・Vivaldi・Opera",
                "Sign in to music.youtube.com in your usual browser, then press “Use browser sign-in” again.\n\nSupported browsers: Firefox, Zen, LibreWolf, Floorp, Waterfox, Chrome, Chromium, Brave, Edge, Vivaldi, Opera",
            )),
        );
        dialog.add_responses(&[("close", lang::t("閉じる", "Close")), ("open", lang::t("ブラウザで開く", "Open in browser"))]);
        dialog.set_response_appearance("open", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("open"));
        if dialog.choose_future(Some(window)).await == "open" {
            gtk::UriLauncher::new("https://music.youtube.com/").launch(Some(window), None::<&gtk::gio::Cancellable>, |_| {});
        }
        return false;
    }
    let dialog = adw::AlertDialog::new(
        Some(lang::t("どのブラウザのログインを使いますか？", "Which browser's sign-in do you want to use?")),
        Some(lang::t("選んだブラウザの YouTube の cookie を読んで、この PC のキーリングに保存します。ブラウザの側のログインはそのまま残ります。", "wave reads YouTube cookies from the browser you choose and saves them in this PC's keyring. You stay signed in on the browser.")),
    );
    dialog.add_response("cancel", lang::t("キャンセル", "Cancel"));
    for (i, profile) in profiles.iter().enumerate() {
        dialog.add_response(&format!("p{i}"), &profile.label);
    }
    dialog.set_response_appearance("p0", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("p0"));
    dialog.set_close_response("cancel");
    let chosen = dialog.choose_future(Some(window)).await;
    let Some(profile) = chosen.strip_prefix('p').and_then(|i| i.parse::<usize>().ok()).and_then(|i| profiles.get(i)) else { return false };
    let result = browser_login::use_profile(profile).await;
    match result {
        Ok(credentials) => {
            repo.client().set_credentials(Some(credentials));
            true
        }
        Err(message) => {
            let dialog = adw::AlertDialog::new(Some(&if lang::ja() { format!("{}のログインを使えませんでした", profile.label) } else { format!("Couldn't use the login from {}", profile.label) }), Some(&message));
            dialog.add_response("close", lang::t("閉じる", "Close"));
            dialog.choose_future(Some(window)).await;
            false
        }
    }
}

/// ログインできたら、Mac・Windows と同じ並びの画面に入れ替える（上の帯も画面の側が持つ）。
async fn show_home(toolbar: &adw::ToolbarView, repo: &MusicRepository) {
    let services = wave_desktop::services::Services::start(repo.clone()).await;
    // 映像（MV）の流し手は GTK の絵（gtk4paintablesink）を使うので、画面の側で作る。解読の準備は音と共有する
    let video = video::VideoPlayer::new(services.resolver.clone());
    let playback = services.playback.clone();
    let on_logout: std::rc::Rc<dyn Fn()> = {
        let (toolbar, repo, services) = (toolbar.clone(), repo.clone(), std::rc::Rc::downgrade(&services));
        std::rc::Rc::new(move || {
            let Some(services) = services.upgrade() else { return };
            let (toolbar, repo) = (toolbar.clone(), repo.clone());
            gtk::glib::spawn_future_local(async move {
                // キュー・取った曲・Claude との会話などを消し、キーリングのログイン情報も消す（wave-desktop の Services）
                services.log_out().await;
                // 入れ物（読み込み中の上の帯）に戻し、ログインの入り口を出す
                if let Some(window) = toolbar_window(&toolbar) {
                    window.set_content(Some(&toolbar));
                    show_login(&window, &toolbar, &repo);
                }
            });
        })
    };
    let window = toolbar.root().and_downcast::<adw::ApplicationWindow>();
    if let Some(window) = &window {
        WINDOW.with(|w| *w.borrow_mut() = Some(window.clone()));
    }
    // 設定の「ログアウト」からも同じ後片付けを呼べるようにする
    LOGOUT.with(|l| *l.borrow_mut() = Some(on_logout.clone()));
    // ログインが切れたとき: 再生を止めてログインの入り口に戻す。ログアウトと違い、キュー・取った曲などは消さない
    // （キーリングの古いログインは、新しいログインで上書きされる）
    let on_relogin: std::rc::Rc<dyn Fn()> = {
        let (toolbar, repo, services) = (toolbar.clone(), repo.clone(), std::rc::Rc::downgrade(&services));
        std::rc::Rc::new(move || {
            if let Some(services) = services.upgrade() {
                services.playback.player().stop();
                wave_desktop::queue_store::remember_before_relogin(services.repo.client().obtained_at(), services.repo.client().data_sync_id());
            }
            if let Some(window) = toolbar_window(&toolbar) {
                window.set_content(Some(&toolbar));
                show_login(&window, &toolbar, &repo);
            }
        })
    };
    RELOGIN.with(|l| *l.borrow_mut() = Some(on_relogin));
    let (shell, app) = ui::shell::build(services.clone(), video, on_logout);
    if let Some(window) = toolbar.root().and_downcast::<adw::ApplicationWindow>() {
        // GNOME のメディアの操作・メディアキーから操作できるようにする（窓がある間だけ出す）
        let quit = window.clone();
        let playing_state = services.playback.clone();
        window.connect_close_request(move |w| {
            let playback = playing_state.clone();
            hide_if_keep_playing(w, move || playback.player().is_playing())
        });
        // ログアウトして入り直したら、古い方を外してから置き換える
        MPRIS.with(|m| *m.borrow_mut() = None);
        let started = mpris::start(playback, services.connect.clone(), show_main_window, move || { QUITTING.with(|q| q.set(true)); quit.close() });
        MPRIS.with(|m| *m.borrow_mut() = Some(started));
    }
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));
    discord_status::start(&services);
    if let Ok(query) = std::env::var("WAVE_DEMO_QUERY") {
        app.demo(&query);
    }
    // 確かめ用: WAVE_DEMO_PODCAST に番組の browseId（MPSP… か rss:…）、podcasts ならマイライブラリのポッドキャストを開く
    match std::env::var("WAVE_DEMO_PODCAST").as_deref() {
        Ok("podcasts") => app.push(ui::podcasts::library(&app)),
        Ok(id) => app.push(ui::podcasts::show(&app, id, lang::t("ポッドキャスト", "Podcast"))),
        Err(_) => {}
    }
    // 確かめ用: WAVE_DEMO_PLAYLIST にプレイリストの ID（LM は高く評価した曲）があれば開く
    if let Ok(id) = std::env::var("WAVE_DEMO_PLAYLIST") {
        app.push(ui::pages::playlist(&app, &id, lang::t("プレイリスト", "Playlist")));
    }
    // 確かめ用: WAVE_DEMO_MOOD=moods で見つける、lofi で Lo-Fi のページ、ほかはその params の気分・ジャンルのページを開く
    match std::env::var("WAVE_DEMO_MOOD").as_deref() {
        Ok("moods") => app.push(ui::pages::moods(&app)),
        Ok("lofi") => app.push(ui::pages::mood_category(&app, "Lo-Fi", wave_core::music::lofi::PARAMS)),
        Ok(params) => app.push(ui::pages::mood_category(&app, lang::t("気分・ジャンル", "Moods & genres"), params)),
        Err(_) => {}
    }
    // 確かめ用: WAVE_DEMO_DEVICES があれば端末の連携のページを開く。offer・code・wrong・show・working・done・done-api・failed なら、
    // 中継につながずに加入の手順のその様子を出す（グループの記録は変えない）
    if let Ok(state) = std::env::var("WAVE_DEMO_DEVICES") {
        use connect::PairingView;
        let view = match state.as_str() {
            "offer" => Some(PairingView::ShowingOffer("wave-pair:eyJ2IjoxLCJwa0EiOiJkZW1vIiwiZUEiOiJkZW1vIiwidG9rZW4iOiJkZW1vIn0".into())),
            "code" => Some(PairingView::EnterCode(None)),
            "wrong" => Some(PairingView::EnterCode(Some(lang::t("数字が違います", "That code doesn't match").into()))),
            "show" => Some(PairingView::ShowCode { code: "123456".into(), peer: "Pixel 3".into() }),
            "working" => Some(PairingView::Working(lang::t("相手が加えるのを待っています…", "Waiting for the other device to add this PC…").into())),
            "done" => Some(PairingView::Done { peer: "Pixel 3".into(), grant_device_id: None }),
            "done-api" => Some(PairingView::Done { peer: "wave API".into(), grant_device_id: Some("demo".into()) }),
            "failed" => Some(PairingView::Failed(lang::t("時間内に読み取られませんでした", "The code wasn't used in time").into())),
            _ => None,
        };
        if let Some(view) = view {
            app.connect.show_demo_pairing(view);
        }
        ui::devices::open_page(&app);
    }
    // 確かめ用: WAVE_DEMO_PAGE=settings で設定のページを開く（settings-bottom ならページの下まで送る）
    if matches!(std::env::var("WAVE_DEMO_PAGE").as_deref(), Ok("settings" | "settings-bottom")) {
        app.push(ui::settings::page(&app));
    }
    // 入れ物（読み込み中の上の帯）ごと、画面の上の帯を持つ並びに替える
    if let Some(window) = toolbar.root().and_downcast::<adw::ApplicationWindow>() {
        window.set_content(Some(&shell));
    }
}

thread_local! {
    /// 窓（ログアウトして入れ物に戻すとき、入れ物はもう窓に付いていないので覚えておく）。
    static WINDOW: std::cell::RefCell<Option<adw::ApplicationWindow>> = const { std::cell::RefCell::new(None) };
    /// 今の画面の中身（ログアウトのときに Claude の履歴を消すのに使う）。
    static APP: std::cell::RefCell<Option<std::rc::Rc<ui::shell::App>>> = const { std::cell::RefCell::new(None) };
    /// ログアウトの後片付け（右上のメニューと設定の「ログアウト」から呼ぶ）。
    static LOGOUT: std::cell::RefCell<Option<std::rc::Rc<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
    /// ログインが切れたときの入り直し（ホームの「ログインし直す」から呼ぶ）。
    static RELOGIN: std::cell::RefCell<Option<std::rc::Rc<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
    /// GNOME のメディアの操作への口（1つだけ）。
    static MPRIS: std::cell::RefCell<Option<std::rc::Rc<mpris::Mpris>>> = const { std::cell::RefCell::new(None) };
}

/// ログアウトする（キーリングのログイン情報・取った曲・キュー・Claude との会話を消し、ログインの入り口に戻る）。
pub fn log_out() {
    if let Some(logout) = LOGOUT.with(|l| l.borrow().clone()) {
        logout();
    }
}

/// ログインが切れたとき、データを消さずにログインの入り口に戻る。
pub fn relogin() {
    if let Some(relogin) = RELOGIN.with(|l| l.borrow().clone()) {
        relogin();
    }
}

fn toolbar_window(toolbar: &adw::ToolbarView) -> Option<adw::ApplicationWindow> {
    toolbar.root().and_downcast::<adw::ApplicationWindow>().or_else(|| WINDOW.with(|w| w.borrow().clone()))
}

use wave_desktop::services::{language, region};

/// 確かめ用: 環境変数 WAVE_SNAPSHOT に PNG の行き先があれば、描き終わるのを待って窓を書き出し、アプリを閉じる
/// （scripts/shot.sh が見えない画面の mutter の中で使う。作業中の画面に窓を出さずに見た目を確かめる）。
fn snapshot_if_asked(window: &adw::ApplicationWindow) {
    let Some(path) = std::env::var_os("WAVE_SNAPSHOT") else { return };
    let delay = std::env::var("WAVE_SNAPSHOT_DELAY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1500);
    let window = window.clone();
    gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(delay), move || {
        let tries = std::cell::Cell::new(0);
        // 描き直しの最中だと絵が空のことがある（映像を流しているときなど）。0.5 秒あけて取り直す
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
            let paintable = gtk::WidgetPaintable::new(Some(&window));
            let (width, height) = (window.width() as f64, window.height() as f64);
            let snapshot = gtk::Snapshot::new();
            paintable.snapshot(&snapshot, width, height);
            // 窓の絵が空なら、窓の中身を直接描かせる（映像の絵を含むと WidgetPaintable が空を返すことがあった）
            let node = snapshot.to_node().or_else(|| {
                let direct = gtk::Snapshot::new();
                let mut child = window.first_child();
                while let Some(widget) = child {
                    window.snapshot_child(&widget, &direct);
                    child = widget.next_sibling();
                }
                direct.to_node()
            });
            match (node, window.native().and_then(|n| n.renderer())) {
                (Some(node), Some(renderer)) => {
                    let texture = renderer.render_texture(&node, None);
                    if let Err(e) = texture.save_to_png(&path) {
                        eprintln!("snapshot failed: {e}");
                    }
                }
                (node, renderer) => {
                    tries.set(tries.get() + 1);
                    if tries.get() < 10 {
                        return gtk::glib::ControlFlow::Continue;
                    }
                    eprintln!("snapshot failed: node={} renderer={} mapped={} visible={} size={}x{}", node.is_some(), renderer.is_some(), window.is_mapped(), window.is_visible(), window.width(), window.height());
                }
            }
            if let Some(app) = window.application() {
                app.quit();
            }
            gtk::glib::ControlFlow::Break
        });
    });
}
