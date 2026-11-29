import Foundation

/// YouTube Music の再生履歴（全端末ぶん）を聴取ログに取り込む。履歴の区切りは「今日」「昨日」「今週」のように大まかなので、
/// 日付は区切りから決める（今日・昨日・曜日は正確、今週・先週・月・年は区切りの真ん中あたり）。聴いた秒数は曲の長さ（分からなければ 180 秒）。
/// この端末が自分で記録した同じ曲の同じ日は、二重に数えないよう取り込まない。
public enum HistoryImport {
    public static let deviceId = "youtube-history"
    private static let unknownSeconds = 180
    private static let weekdays = ["日曜日", "月曜日", "火曜日", "水曜日", "木曜日", "金曜日", "土曜日"]
    private static let weekdaysEn = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"]

    /// 区切りの題から日付を決める。決められなければ nil。
    public static func dayOf(_ title: String?, today: LocalDay) -> LocalDay? {
        guard let t = title?.trimmingCharacters(in: .whitespacesAndNewlines), !t.isEmpty else { return nil }
        if t == "今日" || t == "Today" { return today }
        if t == "昨日" || t == "Yesterday" { return today.adding(days: -1) }
        for i in 0..<7 where t == weekdays[i] || t.lowercased() == weekdaysEn[i] {
            let back = (today.weekday - i + 7) % 7
            return today.adding(days: -(back == 0 ? 7 : back))
        }
        if t == "今週" || t == "This week" { return today.adding(days: -3) }
        if t == "先週" || t == "Last week" { return today.adding(days: -10) }
        if t == "今月" || t == "This month" { return today.adding(days: -14) }
        if t == "先月" || t == "Last month" { return today.adding(days: -45) }
        if let g = match(#"^(\d{1,2})月(\d{1,2})日$"#, t), let m = Int(g[0]), let d = Int(g[1]) { return nearest(today, m, d) }
        if let g = match(#"^(\d{1,2})月$"#, t), let m = Int(g[0]) { return nearest(today, m, 15) }
        if let g = match(#"^(\d{4})年?$"#, t), let y = Int(g[0]), (2005...2100).contains(y) {
            return LocalDay(year: min(y, today.year), month: y == today.year ? min(today.month, 6) : 6, day: 15)
        }
        return nil
    }

    private static func match(_ pattern: String, _ text: String) -> [String]? {
        guard let re = try? NSRegularExpression(pattern: pattern), let m = re.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) else { return nil }
        return (1..<m.numberOfRanges).compactMap { Range(m.range(at: $0), in: text).map { String(text[$0]) } }
    }

    private static func nearest(_ today: LocalDay, _ month: Int, _ day: Int) -> LocalDay? {
        if month < 1 || month > 12 || day < 1 || day > LocalDay.daysIn(month: month, year: 2024) { return nil }
        let d = LocalDay(year: today.year, month: month, day: min(day, LocalDay.daysIn(month: month, year: today.year)))
        return d > today ? LocalDay(year: today.year - 1, month: month, day: min(day, LocalDay.daysIn(month: month, year: today.year - 1))) : d
    }

    public static func toEntries(_ sections: [HistorySection], now: Date, zone: TimeZone, existing: [ListenEntry]) -> [ListenEntry] {
        let today = LocalDay(date: now, zone: zone)
        var own = Set<String>()
        for e in existing where e.deviceId != deviceId { own.insert(e.videoId + "\u{1}" + LocalDay(ms: e.playedAtMs, zone: zone).compact) }
        var result: [ListenEntry] = []
        var seen: [String: Int] = [:]
        for section in sections {
            guard let day = dayOf(section.title, today: today) else { continue }
            let key = day.compact
            // 正午ごろ（日付の真ん中。時間帯の日付を保つ）
            let at = day.startMs(zone: zone) + 12 * 3_600_000
            for song in section.songs {
                if Feed.isExternal(song.videoId) || song.isLive { continue }
                if own.contains(song.videoId + "\u{1}" + key) { continue }
                let n = (seen["\(song.videoId):\(key)"] ?? 0) + 1
                seen["\(song.videoId):\(key)"] = n
                result.append(ListenEntry(id: "yth:\(song.videoId):\(key):\(n)", deviceId: deviceId, videoId: song.videoId, title: song.title,
                                          artist: song.artistsText, album: song.album?.title, durationSeconds: song.durationSeconds, playedAtMs: at,
                                          listenedSeconds: song.durationSeconds ?? unknownSeconds, source: ListenStats.sourceYouTubeMusic))
            }
        }
        return result
    }
}
