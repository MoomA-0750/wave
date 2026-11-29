import Foundation

/// Google の「データのダウンロード」（Takeout）の YouTube の視聴履歴（watch-history.json）を聴取ログへ取り込む。
/// 時刻は正確（ISO 8601）。YouTube Music の再生（header が YouTube Music、または music.youtube.com の URL）だけを取り、
/// 聴いた秒数は分からないので 180 秒とみなす。広告・コミュニティ投稿など動画でない項目は飛ばす。
public enum TakeoutImport {
    public static let deviceId = "google-takeout"
    private static let unknownSeconds = 180

    public struct Result: Sendable {
        public var entries: [ListenEntry]
        public var skipped: Int
    }

    public static func parse(_ data: Data) -> Result {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [Any] else { return Result(entries: [], skipped: 0) }
        var entries: [ListenEntry] = []
        var skipped = 0
        var seen: [String: Int] = [:]
        let videoRe = try? NSRegularExpression(pattern: #"[?&]v=([\w-]{11})"#)
        let suffixRe = try? NSRegularExpression(pattern: #"(\s*を視聴しました$|^Watched\s+)"#)
        for case let item as [String: Any] in root {
            let header = item["header"] as? String
            let url = item["titleUrl"] as? String
            var video: String?
            if let url, let m = videoRe?.firstMatch(in: url, range: NSRange(url.startIndex..., in: url)), let r = Range(m.range(at: 1), in: url) { video = String(url[r]) }
            let music = header == "YouTube Music" || (url?.contains("music.youtube.com") ?? false)
            guard music, let video, var title = item["title"] as? String, let ms = StatsTime.parseMs(item["time"] as? String) else {
                skipped += 1
                continue
            }
            if let suffixRe { title = suffixRe.stringByReplacingMatches(in: title, range: NSRange(title.startIndex..., in: title), withTemplate: "").trimmingCharacters(in: .whitespaces) }
            var artist = ((item["subtitles"] as? [Any])?.first as? [String: Any])?["name"] as? String ?? ""
            if artist.hasSuffix(" - Topic") { artist = String(artist.dropLast(8)) }
            let key = "\(video):\(ms)"
            let n = (seen[key] ?? 0) + 1
            seen[key] = n
            entries.append(ListenEntry(id: "tko:\(video):\(ms):\(n)", deviceId: deviceId, videoId: video, title: title, artist: artist, album: nil, durationSeconds: nil,
                                       playedAtMs: ms, listenedSeconds: unknownSeconds, source: ListenStats.sourceYouTubeMusic))
        }
        return Result(entries: entries, skipped: skipped)
    }
}
