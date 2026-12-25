//! 統計への取り込み: 置かれた・選ばれたファイル（ZIP・フォルダ・JSON）から Google の視聴履歴と Spotify の再生履歴を探して取り込む。
//! YouTube Music の再生履歴は、起動の 20 秒後と 3 時間おきに裏で取り込む（Windows の ListenHistorySync と同じ）。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use wave_core::music::repository::MusicRepository;
use wave_core::stats::{history_import, spotify_import, takeout_import};

use crate::listen_store::{ListenStore, LocalZone};

pub const TAKEOUT_URL: &str = "https://takeout.google.com/";

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    /// 履歴のファイルが見つかった数（0 なら「見つかりません」）。
    pub found: usize,
    pub google: usize,
    pub spotify: usize,
}

fn is_takeout_name(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with("watch-history.json")
}

fn is_history_name(name: &str) -> bool {
    is_takeout_name(name) || spotify_import::is_history_file(name)
}

/// ZIP・フォルダ・JSON から、履歴らしい JSON の (名前, 中身) を挙げる。読めなかったものは Err。
fn candidates(paths: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for path in paths {
        if path.is_dir() {
            walk(path, &mut out).map_err(|e| e.to_string())?;
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
            let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
            let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
                let name = entry.name().to_string();
                if entry.is_dir() || !is_history_name(&name) {
                    continue;
                }
                let mut text = String::new();
                entry.read_to_string(&mut text).map_err(|e| e.to_string())?;
                out.push((name, text));
            }
        } else if is_history_name(&path.to_string_lossy()) {
            out.push((path.to_string_lossy().into_owned(), std::fs::read_to_string(path).map_err(|e| e.to_string())?));
        }
    }
    Ok(out)
}

fn walk(dir: &Path, out: &mut Vec<(String, String)>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            walk(&path, out)?;
        } else if is_history_name(&path.to_string_lossy()) {
            out.push((path.to_string_lossy().into_owned(), std::fs::read_to_string(&path)?));
        }
    }
    Ok(())
}

/// 置かれたファイルから取り込む（重いので裏の糸で呼ぶ）。読めなかったら Err（理由は端末の中だけの文字で、画面には出さない）。
pub fn import_paths(listens: &ListenStore, paths: &[PathBuf]) -> Result<Report, String> {
    let mut report = Report::default();
    for (name, text) in candidates(paths)? {
        if is_takeout_name(&name) {
            report.found += 1;
            report.google += listens.import(takeout_import::parse(&text).map_err(|e| e.to_string())?.entries);
        } else if spotify_import::is_history_file(&name) {
            report.found += 1;
            report.spotify += listens.import_spotify(spotify_import::parse(&text).map_err(|e| e.to_string())?.entries);
        }
    }
    Ok(report)
}

/// YouTube Music の再生履歴（全端末ぶん）を取り込む。取り込んだ件数。ログインしていないとき・記録を切ってあるときは 0。
pub async fn sync_history(repo: &MusicRepository, listens: &ListenStore, record_listens: bool) -> usize {
    if !record_listens || !repo.client().is_logged_in() {
        return 0;
    }
    let repo = repo.clone();
    let Ok(sections) = crate::runtime::run(async move { repo.history_sections().await }).await else { return 0 };
    if sections.is_empty() {
        return 0;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let listens = listens.clone();
    let songs: usize = sections.iter().map(|(_, s)| s.len()).sum();
    let added = crate::runtime::run(async move {
        let entries = listens.with_entries(|existing| history_import::to_entries(&sections, now, &LocalZone, existing));
        listens.import(entries)
    })
    .await;
    eprintln!("stats history songs={songs} added={added}");
    added
}

/// 起動の 20 秒後に 1 回、そのあと 3 時間おきに取り込む。ログインするまでは何もしない。
pub fn start_history_loop(repo: MusicRepository, listens: ListenStore, record_listens: Rc<dyn Fn() -> bool>) {
    glib::spawn_future_local(async move {
        loop {
            glib::timeout_future_seconds(20).await;
            sync_history(&repo, &listens, record_listens()).await;
            glib::timeout_future(Duration::from_secs(3 * 60 * 60)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wave-import-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const TAKEOUT: &str = r#"[{"header":"YouTube Music","title":"Watched 曲A","titleUrl":"https://music.youtube.com/watch?v=abcdefghijk","subtitles":[{"name":"X - Topic"}],"time":"2025-03-01T10:00:00.000Z"}]"#;
    const SPOTIFY: &str = r#"[{"endTime":"2025-11-23 08:12","artistName":"Y","trackName":"曲B","msPlayed":180000}]"#;

    #[test]
    fn imports_from_a_zip_a_folder_and_a_plain_json() {
        let dir = temp("all");
        let zip_path = dir.join("takeout.zip");
        {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
            let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("Takeout/YouTube and YouTube Music/history/watch-history.json", options).unwrap();
            zip.write_all(TAKEOUT.as_bytes()).unwrap();
            zip.start_file("Takeout/other.json", options).unwrap();
            zip.write_all(b"[]").unwrap();
            zip.finish().unwrap();
        }
        let sub = dir.join("Spotify Account Data");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("StreamingHistory_music_0.json"), SPOTIFY).unwrap();
        let store = ListenStore::open_in(dir.join("data"));
        let report = import_paths(&store, &[zip_path.clone(), dir.join("Spotify Account Data")]).unwrap();
        assert_eq!(report, Report { found: 2, google: 1, spotify: 1 });
        // 同じファイルをもう一度入れても二重にならない
        let again = import_paths(&store, &[zip_path, sub.join("StreamingHistory_music_0.json")]).unwrap();
        assert_eq!((again.google, again.spotify), (0, 0));
        assert_eq!(store.len(), 2);
        // 履歴のファイルが無ければ found は 0
        std::fs::write(dir.join("other.json"), "[]").unwrap();
        assert_eq!(import_paths(&store, &[dir.join("other.json")]).unwrap().found, 0);
        let _ = std::fs::remove_dir_all(dir);
    }
}
