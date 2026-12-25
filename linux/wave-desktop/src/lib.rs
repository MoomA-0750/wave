//! wave の Linux 版の、画面に依らない部分（再生・プレーヤー・ログインの保存・ブラウザのログイン・MPRIS・キューの保存・
//! 設定・ダウンロード・端末の連携・新作・番組・Claude・Discord）。GTK 版（wave-gtk）が使う。
//! GTK には依らない。主スレッドの仕事は glib の主ループで回す。

pub mod ai_chat;
pub mod ai_check;
pub mod art;
pub mod browser_login;
pub mod connect;
pub mod discord_status;
pub mod downloads;
pub mod keyring;
pub mod listen_art;
pub mod listen_store;
pub mod labels;
pub mod lang;
pub mod layout;
pub mod mpris;
pub mod playback;
pub mod player;
pub mod podcasts;
pub mod queue_store;
pub mod releases;
pub mod runtime;
/// 画面の文言（i18n/en.json・ja.json から build.rs が作る。言語は lang が決める）。
pub mod s {
    include!(concat!(env!("OUT_DIR"), "/strings.rs"));
}
pub mod services;
pub mod settings;
pub mod stats_import;
pub mod video;
