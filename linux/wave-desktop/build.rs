//! 画面の文言の表（i18n/en.json・ja.json）から、型付きの呼び出し `wave_desktop::s` を作る。
//!
//! 表の文は Rust の `format!` と同じ書き方: 差し込みは `{名前}`（書式つきは `{名前:.1}`）、文字の `{` `}` は `{{` `}}`。
//! - 差し込みの無い鍵は `pub fn 鍵() -> &'static str`
//! - 差し込みのある鍵は `pub fn 鍵(名前: impl Display, …) -> String`（引数は英語の文に出る順、英語に無いものは後ろ）
//! - `鍵_one`・`鍵_other` の組は複数形: `pub fn 鍵(count: usize, …) -> String`。英語は count が 1 なら one、ほかは other。
//!   日本語は other だけ置く（one が無ければ other）
//!
//! 英語の表が鍵の正本。日本語に無い鍵は英語の文を出し、組み立てのときに警告する。
//! 言語は `crate::lang::table()` が決める（表の language_code が `ja` の表を選んでいれば日本語）。

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

fn read(path: &Path) -> BTreeMap<String, String> {
    println!("cargo::rerun-if-changed={}", path.display());
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// 文の差し込みの名前（出る順、重なりなし）。`{{` `}}` は文字。
fn holes(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
            }
            '{' => {
                let mut name = String::new();
                for c in chars.by_ref() {
                    if c == '}' {
                        break;
                    }
                    name.push(c);
                }
                let name = name.split(':').next().unwrap_or_default().to_string();
                assert!(!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'), "差し込みの名前が読めない: {text}");
                if !out.contains(&name) {
                    out.push(name);
                }
            }
            _ => {}
        }
    }
    out
}

/// 差し込みの無い文の `{{` `}}` を戻す。
fn plain(text: &str) -> String {
    text.replace("{{", "{").replace("}}", "}")
}

fn lit(text: &str) -> String {
    format!("{text:?}")
}

fn main() {
    let dir = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("i18n");
    let en = read(&dir.join("en.json"));
    let ja = read(&dir.join("ja.json"));
    for k in ja.keys().filter(|k| !en.contains_key(*k)) {
        println!("cargo::warning=i18n/ja.json にだけある鍵: {k}");
    }
    // 日本語は複数形の one を置かない（other だけ）ので、one の抜けは警告しない
    for k in en.keys().filter(|k| !ja.contains_key(*k) && !k.ends_with("_one")) {
        println!("cargo::warning=i18n/ja.json に無い鍵（英語を出す）: {k}");
    }
    let ja_of = |k: &str| ja.get(k).or_else(|| en.get(k)).unwrap().clone();

    let mut out = String::from("// i18n/en.json・ja.json から build.rs が作る。手で直さない。\n");
    for (key, en_text) in &en {
        if key.ends_with("_one") {
            continue;
        }
        if let Some(base) = key.strip_suffix("_other") {
            let one_key = format!("{base}_one");
            let en_one = en.get(&one_key).unwrap_or_else(|| panic!("複数形の {one_key} が無い"));
            let ja_other = ja_of(key);
            let ja_one = ja.get(&one_key).cloned().unwrap_or_else(|| ja_other.clone());
            let mut names = holes(en_text);
            for t in [en_one, &ja_other, &ja_one] {
                for n in holes(t) {
                    if !names.contains(&n) {
                        names.push(n);
                    }
                }
            }
            assert!(names.iter().any(|n| n == "count"), "複数形の {base} に {{count}} が無い");
            let params: Vec<String> = names.iter().map(|n| if n == "count" { "count: usize".into() } else { format!("{n}: impl std::fmt::Display") }).collect();
            writeln!(
                out,
                "pub fn {base}({}) -> String {{ match (crate::lang::table(), count == 1) {{ (crate::lang::Table::Ja, true) => format!({}), (crate::lang::Table::Ja, false) => format!({}), (crate::lang::Table::En, true) => format!({}), (crate::lang::Table::En, false) => format!({}) }} }}",
                params.join(", "),
                lit(&ja_one),
                lit(&ja_other),
                lit(en_one),
                lit(en_text)
            )
            .unwrap();
            continue;
        }
        let ja_text = ja_of(key);
        let mut names = holes(en_text);
        for n in holes(&ja_text) {
            if !names.contains(&n) {
                names.push(n);
            }
        }
        if names.is_empty() {
            writeln!(out, "pub fn {key}() -> &'static str {{ crate::lang::pick({}, {}) }}", lit(&plain(en_text)), lit(&plain(&ja_text))).unwrap();
        } else {
            let params: Vec<String> = names.iter().map(|n| format!("{n}: impl std::fmt::Display")).collect();
            writeln!(
                out,
                "pub fn {key}({}) -> String {{ match crate::lang::table() {{ crate::lang::Table::Ja => format!({}), crate::lang::Table::En => format!({}) }} }}",
                params.join(", "),
                lit(&ja_text),
                lit(en_text)
            )
            .unwrap();
        }
    }
    std::fs::write(Path::new(&std::env::var("OUT_DIR").unwrap()).join("strings.rs"), out).unwrap();
}
