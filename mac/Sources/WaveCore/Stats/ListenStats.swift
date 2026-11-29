import Foundation

/// 聴取ログの1件（ADR-0018 の 4）。聴いたと数える規則は ListenCounter（30秒か曲長の半分、シークは除く）。
public struct ListenEntry: Codable, Hashable, Sendable {
    public var id: String
    public var deviceId: String
    public var videoId: String
    public var title: String
    public var artist: String
    public var album: String?
    public var durationSeconds: Int?
    public var playedAtMs: Int64
    public var listenedSeconds: Int
    public var source: String

    public init(id: String, deviceId: String, videoId: String, title: String, artist: String, album: String?, durationSeconds: Int?,
                playedAtMs: Int64, listenedSeconds: Int, source: String)
    {
        self.id = id
        self.deviceId = deviceId
        self.videoId = videoId
        self.title = title
        self.artist = artist
        self.album = album
        self.durationSeconds = durationSeconds
        self.playedAtMs = playedAtMs
        self.listenedSeconds = listenedSeconds
        self.source = source
    }
}

public enum StatsPeriod: Sendable {
    case week, month, year, all
}

public struct Ranked: Hashable, Sendable {
    public var name: String
    public var sub: String?
    public var plays: Int
    public var seconds: Int64
    public var key: String
}

public struct StatsSummary: Sendable {
    public var plays: Int
    public var seconds: Int64
    public var distinctSongs: Int
    public var currentStreak: Int
    public var longestStreak: Int
    public var longestStart: LocalDay?
    public var longestEnd: LocalDay?
    public var topSongs: [Ranked]
    public var topArtists: [Ranked]
    public var byDevice: [Ranked]
    public var bySource: [Ranked]
}

/// 時間帯つきの日付（年月日）。「どの日に聴いたか」を数えるのに使う。
public struct LocalDay: Hashable, Comparable, Sendable {
    public var year: Int
    public var month: Int
    public var day: Int

    public init(year: Int, month: Int, day: Int) {
        self.year = year
        self.month = month
        self.day = day
    }

    public init(ms: Int64, zone: TimeZone) {
        self.init(date: Date(timeIntervalSince1970: Double(ms) / 1000), zone: zone)
    }

    public init(date: Date, zone: TimeZone) {
        var cal = Calendar(identifier: .gregorian)
        cal.timeZone = zone
        let c = cal.dateComponents([.year, .month, .day], from: date)
        self.init(year: c.year ?? 1970, month: c.month ?? 1, day: c.day ?? 1)
    }

    /// 1970-01-01 からの日数。
    public var dayNumber: Int {
        // 民間暦から日数（Howard Hinnant の days_from_civil）
        let y = month <= 2 ? year - 1 : year
        let era = (y >= 0 ? y : y - 399) / 400
        let yoe = y - era * 400
        let doy = (153 * (month + (month > 2 ? -3 : 9)) + 2) / 5 + day - 1
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy
        return era * 146_097 + doe - 719_468
    }

    public init(dayNumber z0: Int) {
        let z = z0 + 719_468
        let era = (z >= 0 ? z : z - 146_096) / 146_097
        let doe = z - era * 146_097
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365
        let y = yoe + era * 400
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100)
        let mp = (5 * doy + 2) / 153
        let d = doy - (153 * mp + 2) / 5 + 1
        let m = mp < 10 ? mp + 3 : mp - 9
        self.init(year: m <= 2 ? y + 1 : y, month: m, day: d)
    }

    public func adding(days: Int) -> LocalDay { LocalDay(dayNumber: dayNumber + days) }

    /// 0 = 日曜日 … 6 = 土曜日。
    public var weekday: Int { ((dayNumber % 7) + 7 + 4) % 7 }

    public static func daysIn(month: Int, year: Int) -> Int {
        switch month {
        case 2: return (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 ? 29 : 28
        case 4, 6, 9, 11: return 30
        default: return 31
        }
    }

    public static func < (a: LocalDay, b: LocalDay) -> Bool { a.dayNumber < b.dayNumber }

    /// その日の始まり（時間帯の 0 時）の時刻。
    public func startMs(zone: TimeZone) -> Int64 {
        var cal = Calendar(identifier: .gregorian)
        cal.timeZone = zone
        let date = cal.date(from: DateComponents(year: year, month: month, day: day)) ?? Date(timeIntervalSince1970: 0)
        return Int64((date.timeIntervalSince1970 * 1000).rounded())
    }

    public var text: String { String(format: "%04d-%02d-%02d", year, month, day) }
    public var compact: String { String(format: "%04d%02d%02d", year, month, day) }
}

/// 統計の集計（画面に依らない。Windows の ListenStats と同じ規則）。
public enum ListenStats {
    public static let sourceYouTubeMusic = "ytm"
    public static let sourceRss = "rss"
    public static let sourceSpotifyImport = "spotify-import"

    public static func sourceOf(_ videoId: String) -> String { videoId.hasPrefix("ext:") ? sourceRss : sourceYouTubeMusic }

    public static func summarize(_ all: [ListenEntry], period: StatsPeriod, now: Date, zone: TimeZone, top: Int = 10) -> StatsSummary {
        let nowMs = Int64((now.timeIntervalSince1970 * 1000).rounded())
        let day: Int64 = 86_400_000
        let since: Int64 = switch period {
        case .week: nowMs - 7 * day
        case .month: nowMs - 30 * day
        case .year: nowMs - 365 * day
        case .all: Int64.min
        }
        return summarize(all, since: since, until: nowMs, now: now, zone: zone, top: top)
    }

    /// from の日の始まりから to の日の終わりまで（どちらも端末の時間帯の日付。両端を含む。逆順なら入れ替える）。
    public static func summarize(_ all: [ListenEntry], from: LocalDay, to: LocalDay, now: Date, zone: TimeZone, top: Int = 10) -> StatsSummary {
        let (since, until) = rangeMs(from: from, to: to, zone: zone)
        return summarize(all, since: since, until: until, now: now, zone: zone, top: top)
    }

    public static func rangeMs(from: LocalDay, to: LocalDay, zone: TimeZone) -> (since: Int64, until: Int64) {
        let (a, b) = to < from ? (to, from) : (from, to)
        return (a.startMs(zone: zone), b.adding(days: 1).startMs(zone: zone) - 1)
    }

    private static func summarize(_ all: [ListenEntry], since: Int64, until: Int64, now: Date, zone: TimeZone, top: Int) -> StatsSummary {
        let inRange = all.filter { $0.playedAtMs >= since && $0.playedAtMs <= until }
        let s = streaks(all, now: now, zone: zone)
        return StatsSummary(
            plays: inRange.count,
            seconds: inRange.reduce(0) { $0 + Int64($1.listenedSeconds) },
            distinctSongs: Set(inRange.map(\.videoId)).count,
            currentStreak: s.current, longestStreak: s.longest, longestStart: s.longestStart, longestEnd: s.longestEnd,
            topSongs: rank(inRange, key: { $0.videoId }, name: { $0.title }, sub: { $0.artist }, top: top),
            topArtists: rank(inRange, key: { $0.artist }, name: { $0.artist }, sub: { _ in nil }, top: top),
            byDevice: rank(inRange, key: { $0.deviceId }, name: { $0.deviceId }, sub: { _ in nil }, top: top),
            bySource: rank(inRange, key: { $0.source }, name: { $0.source }, sub: { _ in nil }, top: top))
    }

    private static func rank(_ entries: [ListenEntry], key: (ListenEntry) -> String, name: (ListenEntry) -> String, sub: (ListenEntry) -> String?, top: Int) -> [Ranked] {
        var order: [String] = []
        var groups: [String: Ranked] = [:]
        for e in entries {
            let k = key(e)
            if var r = groups[k] {
                r.plays += 1
                r.seconds += Int64(e.listenedSeconds)
                groups[k] = r
            } else {
                order.append(k)
                groups[k] = Ranked(name: name(e), sub: sub(e), plays: 1, seconds: Int64(e.listenedSeconds), key: k)
            }
        }
        let sorted = order.compactMap { groups[$0] }.sorted { a, b in
            if a.plays != b.plays { return a.plays > b.plays }
            if a.seconds != b.seconds { return a.seconds > b.seconds }
            return a.name.utf8.lexicographicallyPrecedes(b.name.utf8)
        }
        return Array(sorted.prefix(top))
    }

    /// 連続して聴いた日数。今の連続は、今日（まだ聴いていなければ昨日）から遡って数える。
    public static func streaks(_ all: [ListenEntry], now: Date, zone: TimeZone) -> (current: Int, longest: Int, longestStart: LocalDay?, longestEnd: LocalDay?) {
        let days = Set(all.map { LocalDay(ms: $0.playedAtMs, zone: zone).dayNumber }).sorted()
        if days.isEmpty { return (0, 0, nil, nil) }
        var longest = 1
        var run = 1
        var runStart = days[0]
        var bestStart = days[0]
        var bestEnd = days[0]
        for i in 1..<days.count {
            if days[i] - days[i - 1] == 1 { run += 1 } else {
                run = 1
                runStart = days[i]
            }
            if run > longest {
                longest = run
                bestStart = runStart
                bestEnd = days[i]
            }
        }
        let today = LocalDay(date: now, zone: zone).dayNumber
        let set = Set(days)
        var cursor = set.contains(today) ? today : today - 1
        var current = 0
        while set.contains(cursor) {
            current += 1
            cursor -= 1
        }
        return (current, longest, LocalDay(dayNumber: bestStart), LocalDay(dayNumber: bestEnd))
    }
}
