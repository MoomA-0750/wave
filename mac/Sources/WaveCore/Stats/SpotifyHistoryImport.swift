import Foundation

/// Spotify のデータのダウンロードの再生履歴を聴取ログへ取り込む（ADR-0018 の 5）。
/// 拡張版（Streaming_History_Audio_*.json。ts・ms_played・master_metadata_*・platform・incognito_mode）と、
/// 通常のアカウントデータ（StreamingHistory_music_*.json。endTime・artistName・trackName・msPlayed）の両方を読む。
/// 聴いたと数えるのは 30 秒以上。ポッドキャストのエピソードと、シークレットモードの行は取り込まない。
/// ip_addr・conn_country・offline_timestamp は読まず、保存もしない。
public enum SpotifyHistoryImport {
    public static let devicePrefix = "spotify:"
    private static let minMs: Int64 = 30_000

    public struct Result: Sendable {
        public var entries: [ListenEntry]
        public var skipped: Int
    }

    /// ファイル名が Spotify の再生履歴（音楽）か。
    public static func isHistoryFile(_ name: String) -> Bool {
        let n = (name as NSString).lastPathComponent.lowercased()
        return (n.hasPrefix("streaming_history_audio_") || n.hasPrefix("streaminghistory_music_")) && n.hasSuffix(".json")
    }

    public static func parse(_ data: Data) -> Result {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [Any] else { return Result(entries: [], skipped: 0) }
        var entries: [ListenEntry] = []
        var skipped = 0
        var seen: [String: Int] = [:]
        for case let row as [String: Any] in root {
            let extended = row["ts"] != nil
            let title = str(row, extended ? "master_metadata_track_name" : "trackName")
            let artist = str(row, extended ? "master_metadata_album_artist_name" : "artistName")
            let ms = (row[extended ? "ms_played" : "msPlayed"] as? NSNumber)?.int64Value ?? 0
            let at = StatsTime.parseMs(str(row, extended ? "ts" : "endTime"))
            guard let title, let artist, ms >= minMs, let at, !(extended && (row["incognito_mode"] as? Bool ?? false)) else {
                skipped += 1
                continue
            }
            let uri = str(row, "spotify_track_uri")
            let key = uri ?? "\(artist)|\(title)"
            // 通常版（分まで）と拡張版（秒まで）が重なる期間でも二重にならないよう、ID は曲の名前と「分」で作る
            let idKey = "\(at / 60_000):\(artist)|\(title)"
            let n = (seen[idKey] ?? 0) + 1
            seen[idKey] = n
            let platform = extended ? str(row, "platform") : nil
            entries.append(ListenEntry(id: "spotify:\(idKey):\(n)", deviceId: devicePrefix + (platform.map(short) ?? "export"), videoId: "spotify:" + key,
                                       title: title, artist: artist, album: str(row, "master_metadata_album_album_name"), durationSeconds: nil,
                                       playedAtMs: at, listenedSeconds: Int(ms / 1000), source: ListenStats.sourceSpotifyImport))
        }
        return Result(entries: entries, skipped: skipped)
    }

    /// "iOS 17.0 (iPhone14,2)"・"OS X 10.15.7 [x86 8]"・"ios" のような名前を、OS の表示名にそろえる。
    static func short(_ platform: String) -> String {
        let p = platform.trimmingCharacters(in: .whitespaces)
        let lower = p.lowercased()
        if lower.hasPrefix("os x") || lower.hasPrefix("osx") || lower.hasPrefix("macos") || lower.hasPrefix("mac os") { return "macOS" }
        if lower.hasPrefix("ios") { return "iOS" }
        if lower.hasPrefix("windows") { return "Windows" }
        if lower.hasPrefix("android") { return "Android" }
        if lower.hasPrefix("linux") { return "Linux" }
        if lower.hasPrefix("cast") { return "Cast" }
        let name = p.firstIndex(where: { " (/".contains($0) }).map { String(p[..<$0]) } ?? p
        return name.prefix(1).uppercased() + name.dropFirst()
    }

    /// 取り込み済みの端末名（"spotify:OS"・"spotify:ios" など）を今の呼び名にそろえる。そろえ直し不要なら同じ値を返す。
    public static func normalizeDevice(_ deviceId: String) -> String {
        guard deviceId.hasPrefix(devicePrefix) else { return deviceId }
        let rest = String(deviceId.dropFirst(devicePrefix.count))
        if rest == "export" { return deviceId }
        return devicePrefix + (rest == "OS" ? "macOS" : short(rest))
    }

    private static func str(_ row: [String: Any], _ name: String) -> String? {
        guard let s = row[name] as? String, !s.isEmpty else { return nil }
        return s
    }
}
