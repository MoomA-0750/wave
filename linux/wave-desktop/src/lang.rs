//! 画面の言語（日本語・英語）。アプリの中では選ばせず、端末の言語に従う（Android・Windows・Mac と同じ決まり）。
//! gettext と同じく LANGUAGE（`ja:en` のような並び）→ LC_ALL → LC_MESSAGES → LANG を見て、表のある言語（ja・en）の最初のものを使う。
//! どれも日本語・英語でなければ英語。YouTube に送る表示の言語（hl）も画面に合わせる。
//!
//! 文言は `wave-desktop/i18n/en.json`・`ja.json` に置き、build.rs が作る型付きの `crate::s::鍵()` で引く。
//! 画面の言語は、選んだ表の `language_code`（en の表に `en`、ja の表に `ja`）で決まる。

use std::sync::OnceLock;

use wave_core::music::collection::SortKey;
use wave_core::music::models::Song;

use crate::s;

/// どちらの表を使うか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    En,
    Ja,
}

static TABLE: OnceLock<Table> = OnceLock::new();

#[cfg(test)]
thread_local! {
    static TEST_TABLE: std::cell::Cell<Option<Table>> = const { std::cell::Cell::new(None) };
}

/// 試験の中だけ、その試験のスレッドの表を替える。
#[cfg(test)]
pub(crate) fn use_table_in_test(table: Table) {
    TEST_TABLE.with(|t| t.set(Some(table)));
}

/// 使う表（はじめて呼んだときに端末の言語で決め、閉じるまで変えない）。
pub fn table() -> Table {
    #[cfg(test)]
    if let Some(t) = TEST_TABLE.with(|t| t.get()) {
        return t;
    }
    *TABLE.get_or_init(|| choose(&env("LANGUAGE"), &system_locale()))
}

/// 表の文を選ぶ（build.rs が作る `s` の中で使う）。
pub fn pick(en: &'static str, ja: &'static str) -> &'static str {
    match table() {
        Table::En => en,
        Table::Ja => ja,
    }
}

/// 画面が日本語か（表の language_code が ja）。
pub fn ja() -> bool {
    s::language_code() == "ja"
}

/// YouTube に送る表示の言語（届く文字を画面と同じ言語にする）。
pub fn hl() -> &'static str {
    s::language_code()
}

/// 曲数（英語は単数・複数を分ける）。
pub fn songs(count: usize) -> String {
    s::common_song_count(count)
}

/// 合計の長さ（一覧の補足）。1 時間以上は「1 時間 5 分」/ `1 hr 5 min`、未満は「13 分 5 秒」/ `13 min 5 sec`（Windows・Mac と同じ）。
pub fn length(seconds: u32) -> String {
    let (h, m, sec) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { s::common_length_hours(&h, &m) } else { s::common_length_minutes(&m, &sec) }
}

/// 日付（曜日なし。英語「December 5, 2026」、日本語「2026年12月5日」）。形は表の `format_date`（glib の strftime の形。
/// GNOME のアプリと同じく、訳の表が日付の並びを持ち、月の名前は glib が地域の設定から出す）。
pub fn date(year: i32, month: i32, day: i32) -> String {
    glib::DateTime::new(&glib::TimeZone::utc(), year, month, day, 0, 0, 0.0)
        .ok()
        .and_then(|d| d.format(s::format_date()).ok())
        .map(|t| t.to_string())
        .unwrap_or_default()
}

/// 時刻（時・分）。12 時間・24 時間は GNOME の設定（org.gnome.desktop.interface の clock-format）に従い、無ければ 24 時間。
pub fn time(hour: i32, minute: i32) -> String {
    time_in(hour, minute, clock_is_12h())
}

fn time_in(hour: i32, minute: i32, twelve: bool) -> String {
    let format = if twelve { s::format_time_12h() } else { s::format_time_24h() };
    glib::DateTime::new(&glib::TimeZone::utc(), 2000, 1, 1, hour, minute, 0.0)
        .ok()
        .and_then(|d| d.format(format).ok())
        .map(|t| t.trim().to_string())
        .unwrap_or_default()
}

/// 日付と時刻（会話の日時など）。glib の日時（その地域の時刻）から。
pub fn date_and_time(at: &glib::DateTime) -> String {
    s::format_date_and_time(&date(at.year(), at.month(), at.day_of_month()), &time(at.hour(), at.minute()))
}

fn clock_is_12h() -> bool {
    static TWELVE: OnceLock<bool> = OnceLock::new();
    *TWELVE.get_or_init(|| {
        let id = "org.gnome.desktop.interface";
        gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup(id, true))
            .filter(|schema| schema.has_key("clock-format"))
            .map(|_| gio::prelude::SettingsExt::string(&gio::Settings::new(id), "clock-format") == "12h")
            .unwrap_or(false)
    })
}

/// 曲数と合計の長さ（「3 曲、13 分 5 秒」/ `3 songs, 13 min 5 sec`）。長さの分からない曲は数えない。
pub fn count_and_length(list: &[Song]) -> String {
    let total: u32 = list.iter().filter_map(|s| s.duration_seconds).sum();
    format!("{}{}{}", songs(list.len()), s::common_list_separator(), length(total))
}

/// Lo-Fi のページの棚の見出し（核は訳さないので、表から渡す）。
pub fn lofi_titles() -> wave_core::music::lofi::Titles {
    wave_core::music::lofi::Titles { live: s::lofi_shelf_live().into(), featured: s::lofi_shelf_featured().into(), community: s::lofi_shelf_community().into() }
}

/// キューをプレイリストとして保存するときの名前の既定（「〈キューの先頭の曲名〉のラジオ」）。
pub fn queue_radio_name(queue: &[Song]) -> String {
    match wave_core::music::save_queue::default_title_song(queue) {
        Some(song) => s::song_menu_queue_radio_name(&song.title),
        None => s::song_menu_queue_radio_name_empty().to_string(),
    }
}

/// 並べ方の名前（画面の言語で）。
pub fn sort_label(key: SortKey) -> &'static str {
    match key {
        SortKey::Custom => s::sort_custom_order(),
        SortKey::Added => s::sort_date_added(),
        SortKey::Published => s::sort_release_date(),
        SortKey::Title => s::sort_title(),
        SortKey::Artist => s::sort_artist(),
        SortKey::Album => s::sort_album(),
        SortKey::Duration => s::sort_duration(),
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

fn system_locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().map(|k| env(k)).find(|v| !v.is_empty()).unwrap_or_default()
}

/// gettext と同じ順で表を選ぶ。LANGUAGE は、ロケールが C・POSIX（翻訳なし）のときは見ない。
fn choose(language: &str, locale: &str) -> Table {
    let c_locale = locale.is_empty() || locale == "C" || locale == "POSIX" || locale.starts_with("C.");
    let listed = if c_locale { Vec::new() } else { language.split(':').filter(|l| !l.is_empty()).collect() };
    for l in listed.into_iter().chain([locale]) {
        if l.starts_with("ja") {
            return Table::Ja;
        }
        if l.starts_with("en") {
            return Table::En;
        }
    }
    Table::En
}

#[cfg(test)]
mod tests {
    use super::{Table, choose, date, length, songs, time_in, use_table_in_test};

    #[test]
    fn dates_and_times_use_the_table_formats() {
        // 試験は C ロケールで走るので、月の名前は英語
        use_table_in_test(Table::En);
        assert_eq!(date(2026, 12, 5), "December 5, 2026");
        assert_eq!(time_in(15, 5, false), "15:05");
        assert_eq!(time_in(15, 5, true), "3:05 PM");
        use_table_in_test(Table::Ja);
        assert_eq!(date(2026, 12, 5), "2026年12月5日");
        assert_eq!(time_in(9, 5, false), "09:05");
    }

    #[test]
    fn lengths_read_like_windows_and_the_mac() {
        use_table_in_test(Table::Ja);
        assert_eq!(length(785), "13 分 5 秒");
        assert_eq!(length(3900), "1 時間 5 分");
        use_table_in_test(Table::En);
        assert_eq!(length(785), "13 min 5 sec");
        assert_eq!(length(3900), "1 hr 5 min");
        assert_eq!(length(0), "0 min 0 sec");
    }

    #[test]
    fn song_counts_are_plural_only_in_english() {
        use_table_in_test(Table::En);
        assert_eq!([0, 1, 2, 13].map(songs), ["0 songs", "1 song", "2 songs", "13 songs"]);
        assert!(!super::ja());
        assert_eq!(super::hl(), "en");
        use_table_in_test(Table::Ja);
        assert_eq!([0, 1, 2, 13].map(songs), ["0 曲", "1 曲", "2 曲", "13 曲"]);
        assert!(super::ja());
        assert_eq!(super::hl(), "ja");
    }

    #[test]
    fn the_device_language_decides_like_gettext() {
        assert_eq!(choose("", "ja_JP.UTF-8"), Table::Ja);
        assert_eq!(choose("", "en_US.UTF-8"), Table::En);
        assert_eq!(choose("", ""), Table::En);
        assert_eq!(choose("", "fr_FR.UTF-8"), Table::En);
        assert_eq!(choose("ja:en", "en_US.UTF-8"), Table::Ja);
        assert_eq!(choose("fr:en", "ja_JP.UTF-8"), Table::En);
        assert_eq!(choose("fr", "ja_JP.UTF-8"), Table::Ja);
        // ロケールが C なら LANGUAGE を見ない（gettext と同じ）
        assert_eq!(choose("ja", "C"), Table::En);
    }

    /// 英語と日本語の表で、鍵（日本語は複数形の one を除く）と差し込みの名前がそろう。
    #[test]
    fn both_tables_have_the_same_keys_and_holes() {
        let read = |text: &str| serde_json::from_str::<std::collections::BTreeMap<String, String>>(text).unwrap();
        let en = read(include_str!("../i18n/en.json"));
        let ja = read(include_str!("../i18n/ja.json"));
        let holes = |t: &str| {
            let t = t.replace("{{", "").replace("}}", "");
            let mut v: Vec<String> = regex::Regex::new(r"\{([A-Za-z0-9_]+)(:[^}]*)?\}").unwrap().captures_iter(&t).map(|c| c[1].to_string()).collect();
            v.sort();
            v.dedup();
            v
        };
        for k in en.keys().filter(|k| !k.ends_with("_one")) {
            assert!(ja.contains_key(k), "ja.json に無い鍵 {k}");
        }
        for (k, v) in &ja {
            let e = en.get(k).unwrap_or_else(|| panic!("en.json に無い鍵 {k}"));
            assert_eq!(holes(e), holes(v), "差し込みが日英で違う {k}");
        }
        assert_eq!(en["language_code"], "en");
        assert_eq!(ja["language_code"], "ja");
    }
}
