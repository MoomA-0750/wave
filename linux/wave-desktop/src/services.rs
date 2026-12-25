//! ログインした後に動かすもの一式（再生・ダウンロード・連携・新作・番組・Claude）。
//! 画面を持たないので、知らせ（トースト）や窓の出し入れは画面の側が付ける。

use std::cell::RefCell;
use std::rc::Rc;

use wave_core::music::models::PlaylistSummary;
use wave_core::music::repository::MusicRepository;
use wave_core::stream::player::PlayerCipherProvider;
use wave_core::stream::resolver::StreamResolver;

use crate::{ai_chat, ai_check, connect, downloads, keyring, playback, player, podcasts, queue_store, releases};

pub struct Services {
    pub repo: MusicRepository,
    pub lyrics: wave_core::lyrics::service::LyricsService,
    pub playback: Rc<playback::Playback>,
    /// 曲の解読（プレイヤーの JS）。音と映像で1つを共有する（映像の流し手は画面の側が作る）。
    pub resolver: StreamResolver,
    /// ダウンロード（取った曲・丸ごと取ったもの）。設定もここが持つ。
    pub downloads: Rc<downloads::Downloads>,
    /// この端末の聴取ログ（統計）。
    pub listens: crate::listen_store::ListenStore,
    /// 統計の行のアートワークと、再生できる曲の解決の記憶。
    pub listen_art: crate::listen_art::ListenArt,
    /// 端末の連携。
    pub connect: Rc<connect::Connect>,
    /// 登録したアーティストの新作。
    pub releases: Rc<releases::Releases>,
    /// RSS の番組（登録と聴いたところ）。
    pub podcasts: Rc<podcasts::Podcasts>,
    /// Claude との会話。
    pub ai: Rc<ai_chat::AiChat>,
    /// 曲の「AI?」の印と、Claude に調べてもらった答え。
    pub ai_check: Rc<ai_check::AiCheck>,
    /// 自分で編集できるプレイリスト（曲のメニューの「プレイリストに追加」に並べる）。
    pub editable_playlists: RefCell<Vec<PlaylistSummary>>,
}

impl Services {
    /// ログインできたら（か、ログインせずに使うと決めたら）一式を動かし始める。
    pub async fn start(repo: MusicRepository) -> Rc<Self> {
        let resolver = StreamResolver::new(repo.client().clone(), PlayerCipherProvider::default());
        let downloads = downloads::Downloads::new(resolver.clone(), repo.clone());
        let playback = playback::Playback::new(
            player::Player::new(resolver.clone(), Some(downloads.store())).with_live(repo.live().clone()).with_audio_cache(std::sync::Arc::new(
                // 曲の音を残す（上限 300MB。Windows と同じ）
                wave_core::stream::audio_cache::AudioCache::new(glib::user_cache_dir().join("wave").join("audio"), wave_core::stream::audio_cache::DEFAULT_MAX_BYTES, || {
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
                }),
            )),
            repo.clone(),
        );
        {
            let downloads = downloads.clone();
            playback.set_offline_check(move || !downloads.online());
        }
        // 聴いた曲を数える（スマートダウンロードの「いつも聴いている」に使う）
        let listens = crate::listen_store::ListenStore::open();
        {
            let (listens, downloads) = (listens.clone(), downloads.clone());
            downloads.clone().track_listens(&playback, move |song, seconds| {
                if downloads.settings.borrow().record_listens {
                    listens.record(song, seconds);
                }
            });
        }
        // 前回のキューを戻し、以後は変わるたびに書く（同じログインのときだけ）
        queue_store::attach(&playback, repo.client().obtained_at(), repo.client().data_sync_id());
        let lyrics = wave_core::lyrics::service::LyricsService::new(
            repo.clone(),
            wave_core::lyrics::lrclib::LrclibClient::default(),
            wave_core::lyrics::timed::TimedLyricsClient::new(&language(), &region()),
        );
        // RSS の番組（登録と聴いたところ）。エピソードは続きから流し、鳴らしている間は聴いたところを書き留める
        let podcasts = podcasts::Podcasts::new(&region());
        {
            let podcasts = podcasts.clone();
            playback.player().set_external_resume(move |url| podcasts.resume_ms(url));
        }
        {
            let for_resume = podcasts.clone();
            playback.player().set_youtube_resume(move |id| for_resume.resume_youtube_ms(id));
            podcasts.library.set_sync_youtube(downloads.settings.borrow().sync_youtube_positions);
        }
        podcasts.track(&playback);
        // 「ブラウザのログインを使う」で入ったなら、ブラウザが cookie を新しくするのに追いつく
        if repo.client().is_logged_in() {
            crate::browser_login::keep_in_sync(repo.client().clone());
        }
        // 端末の連携（中継の場所が設定にあるときだけ）
        let relay_url = downloads.settings.borrow().relay_url.clone();
        let sync_listens: Rc<dyn Fn() -> bool> = {
            let downloads = downloads.clone();
            Rc::new(move || downloads.settings.borrow().sync_listens)
        };
        let connect = connect::Connect::start(repo.clone(), playback.clone(), podcasts.clone(), listens.clone(), sync_listens, relay_url).await;
        // 新作の通知は確かめるたびに設定を見る（切り替えがすぐ効く。Mac と同じ）
        let releases = {
            let downloads = downloads.clone();
            releases::Releases::start(repo.clone(), move || downloads.settings.borrow().release_notices)
        };
        let ai_check = ai_check::AiCheck::open(downloads.settings.borrow().mark_ai_suspected);
        let services = Rc::new(Self {
            repo,
            lyrics,
            playback,
            resolver,
            downloads,
            listens,
            listen_art: crate::listen_art::ListenArt::open(),
            connect,
            releases,
            podcasts,
            ai: Default::default(),
            ai_check,
            editable_playlists: Default::default(),
        });
        {
            let downloads = services.downloads.clone();
            crate::stats_import::start_history_loop(services.repo.clone(), services.listens.clone(), Rc::new(move || downloads.settings.borrow().record_listens));
        }
        {
            let services = services.clone();
            glib::spawn_future_local(async move {
                services.ai.load().await;
                // 確かめ用: WAVE_DEMO_AI_ASK の頼みを、曲が流れ始めるのを待ってから送る
                if let Ok(ask) = std::env::var("WAVE_DEMO_AI_ASK") {
                    glib::timeout_future_seconds(6).await;
                    services.ai.send(&services, &ask);
                }
            });
        }
        services
    }

    /// ログアウトの後片付け（キュー・聴いた曲の音・検索の履歴・取った曲・Claude との会話・新作の記録を消し、
    /// キーリングのログイン情報を消す）。済んだら画面の側がログインの入り口に戻す。
    pub async fn log_out(&self) {
        self.playback.clear();
        queue_store::clear();
        // 聴いた曲の音も残さない
        self.playback.player().clear_audio_cache();
        // 検索の履歴も消す（ほかの端末と同じ）
        self.downloads.update_settings(|s| s.search_history.clear());
        // ログアウトしたら、取った曲と Claude との会話も消す（ほかの端末と同じ）
        self.downloads.clear();
        self.ai.wipe();
        self.releases.clear();
        keyring::delete().await;
        crate::browser_login::forget();
        self.repo.client().set_credentials(None);
    }
}

/// 表示の言語（YouTube から届く文字の言語）。画面の言語と同じ（crate::lang）。
pub fn language() -> String {
    crate::lang::hl().into()
}

/// 地域。LANG の地域の部分（ja_JP.UTF-8 なら JP）。読めなければ JP。
pub fn region() -> String {
    std::env::var("LANG")
        .ok()
        .and_then(|l| l.split(['_', '.']).nth(1).map(str::to_uppercase))
        .filter(|r| r.len() == 2)
        .unwrap_or_else(|| "JP".into())
}
