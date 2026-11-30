import Foundation
import Observation
import SwiftUI
import WaveCore

/// 統計・再生履歴の1行（よく聴く曲・履歴）。画像・再生できる曲は、覚えてある分を行を描くときに引く（artVersion で描き直す）。
struct StatsRow: Identifiable, Hashable {
    var id: String
    var number: Int
    var entry: ListenEntry
    var note: String
}

struct StatsGroup: Identifiable {
    var day: LocalDay
    var title: String
    var rows: [StatsRow]
    var id: Int { day.dayNumber }
}

struct StatsArtist: Identifiable {
    var rank: Int
    var name: String
    var detail: String
    var entry: ListenEntry
    var id: String { name }
}

struct StatsDevice: Identifiable {
    var rank: Int
    var name: String
    var detail: String
    var id: String { name }
}

/// 同時に走る検索の数を絞る（アートワーク探し。8 並列）。
actor SearchLimiter {
    private var free: Int
    private var waiters: [CheckedContinuation<Void, Never>] = []
    init(_ n: Int) { free = n }
    func acquire() async {
        if free > 0 { free -= 1 } else { await withCheckedContinuation { waiters.append($0) } }
    }
    func release() {
        if waiters.isEmpty { free += 1 } else { waiters.removeFirst().resume() }
    }
}

/// 統計と再生履歴のページの状態（Mac・iPhone で同じ。Windows の StatsPage と同じ規則）。
@MainActor @Observable
final class StatsModel {
    enum Mode: CaseIterable {
        case week, month, year, all, custom
        var title: String {
            switch self {
            case .week: L.t("7日", "7 days")
            case .month: L.t("30日", "30 days")
            case .year: L.t("1年", "1 year")
            case .all: L.t("すべて", "All time")
            case .custom: L.t("期間を指定", "Custom range")
            }
        }
    }

    static let historyStep = 100

    var mode: Mode = .month { didSet { if oldValue != mode { rebuild() } } }
    private(set) var customFrom = Calendar.current.date(byAdding: .day, value: -30, to: Calendar.current.startOfDay(for: Date())) ?? Date()
    private(set) var customTo = Calendar.current.startOfDay(for: Date())
    private(set) var summary: StatsSummary?
    private(set) var recorded = 0
    private(set) var topRows: [StatsRow] = []
    private(set) var artists: [StatsArtist] = []
    private(set) var devices: [StatsDevice] = []
    private(set) var groups: [StatsGroup] = []
    private(set) var hasMore = false
    private(set) var pendingArt = 0
    private(set) var importing = false
    /// 覚えた結果が増えるたびに増やす（行の曲・画像の描き直し用）。
    private(set) var artVersion = 0

    private var recent: [ListenEntry] = []
    private var shown = 0
    private var version = 0
    private let limiter = SearchLimiter(8)
    private let zone = TimeZone.current

    var zoneToday: LocalDay { LocalDay(date: Date(), zone: zone) }

    // MARK: 期間

    /// どの日も選べる。開始日を終了日より後にしたら終了日を同じ日に、終了日を開始日より前にしたら開始日を同じ日に合わせる。
    func setFrom(_ date: Date) {
        customFrom = Calendar.current.startOfDay(for: date)
        if customFrom > customTo { customTo = customFrom }
        if mode == .custom { rebuild() }
    }

    func setTo(_ date: Date) {
        customTo = Calendar.current.startOfDay(for: date)
        if customTo < customFrom { customFrom = customTo }
        if mode == .custom { rebuild() }
    }

    private func day(_ date: Date) -> LocalDay { LocalDay(date: date, zone: zone) }

    // MARK: 作り直し

    private var remoteRebuild: Task<Void, Never>?

    /// ほかの端末の聴取ログが届いた。1 秒にまとめて読み直す（届くたびに作り直さない）。
    func remoteChanged() {
        guard remoteRebuild == nil else { return }
        remoteRebuild = Task { @MainActor in
            try? await Task.sleep(for: .seconds(1))
            remoteRebuild = nil
            rebuild()
        }
    }

    /// 記録を読み直して、集計・よく聴く曲・履歴の先頭を作り直す。
    func rebuild() {
        version += 1
        let entries = AppServices.listens.all
        recorded = entries.count
        groups = []
        shown = 0
        recent = []
        hasMore = false
        topRows = []
        artists = []
        devices = []
        summary = nil
        guard !entries.isEmpty else { return }
        let now = Date()
        let s: StatsSummary
        let since: Int64
        let until: Int64
        let nowMs = Int64(now.timeIntervalSince1970 * 1000)
        switch mode {
        case .custom:
            s = ListenStats.summarize(entries, from: day(customFrom), to: day(customTo), now: now, zone: zone)
            (since, until) = ListenStats.rangeMs(from: day(customFrom), to: day(customTo), zone: zone)
        case .week, .month, .year, .all:
            let period: StatsPeriod = mode == .week ? .week : mode == .month ? .month : mode == .year ? .year : .all
            s = ListenStats.summarize(entries, period: period, now: now, zone: zone)
            let span: Int64 = mode == .week ? 7 : mode == .month ? 30 : 365
            since = mode == .all ? Int64.min : nowMs - span * 86_400_000
            until = nowMs
        }
        summary = s
        recent = entries.filter { $0.playedAtMs >= since && $0.playedAtMs <= until }.sorted { $0.playedAtMs > $1.playedAtMs }
        var firstOf: [String: ListenEntry] = [:]
        var firstArtist: [String: ListenEntry] = [:]
        for e in entries {
            if firstOf[e.videoId] == nil { firstOf[e.videoId] = e }
            if firstArtist[e.artist] == nil { firstArtist[e.artist] = e }
        }
        topRows = s.topSongs.enumerated().compactMap { i, r in
            firstOf[r.key].map { StatsRow(id: "top:\(r.key)", number: i + 1, entry: $0, note: L.t("\(r.plays) 回", "\(r.plays) plays")) }
        }
        artists = s.topArtists.enumerated().compactMap { i, r in
            firstArtist[r.key].map { StatsArtist(rank: i + 1, name: r.name, detail: L.t("\(r.plays) 回 • \(Self.duration(r.seconds))", "\(r.plays) plays • \(Self.duration(r.seconds))"), entry: $0) }
        }
        devices = s.byDevice.enumerated().map { i, r in
            StatsDevice(rank: i + 1, name: deviceName(r.name), detail: L.t("\(r.plays) 回 • \(Self.duration(r.seconds))", "\(r.plays) plays • \(Self.duration(r.seconds))"))
        }
        for r in topRows { resolveIfNeeded(r.entry, version: version) }
        for a in artists { resolveIfNeeded(a.entry, version: version) }
        loadMore()
    }

    /// 履歴を続けて出す。今の並びの下に足すだけで、上へ戻らない。
    func loadMore() {
        guard shown < recent.count else { return }
        let chunk = recent[shown..<min(recent.count, shown + Self.historyStep)]
        var n = shown + 1
        for e in chunk {
            let at = Date(timeIntervalSince1970: Double(e.playedAtMs) / 1000)
            let d = day(at)
            if groups.last?.day != d { groups.append(StatsGroup(day: d, title: dayTitle(d), rows: [])) }
            groups[groups.count - 1].rows.append(StatsRow(id: "h:\(e.id)", number: n, entry: e, note: Self.time(at, zone)))
            n += 1
            resolveIfNeeded(e, version: version)
        }
        shown += chunk.count
        hasMore = shown < recent.count
    }

    /// 画面に出ている順の曲の行（履歴は新しい順）。
    var historyRows: [StatsRow] { groups.flatMap(\.rows) }

    // MARK: 行の曲・アートワーク

    func song(for row: StatsRow) -> Song {
        _ = artVersion
        return AppServices.listenArt.quick(row.entry).song
    }

    func isUnmatched(_ row: StatsRow) -> Bool { song(for: row).videoId.hasPrefix("spotify:") }

    /// 覚えてない曲だけ、裏で YouTube Music を検索する（待たせない。通信の失敗は覚えない）。
    private func resolveIfNeeded(_ e: ListenEntry, version v: Int) {
        guard !AppServices.listenArt.quick(e).known else { return }
        pendingArt += 1
        Task { [limiter] in
            await limiter.acquire()
            var found: Song??
            if AppServices.listenArt.cached(for: e) == nil, let result = try? await AppServices.music.searchSongs("\(e.title) \(e.artist)"), let page = result.value {
                found = .some(ListenArtworkCache.pick(page.songs, for: e))
            }
            await limiter.release()
            if let found { AppServices.listenArt.remember(e, found: found) }
            pendingArt -= 1
            if found != nil { artVersion += 1 }
            if pendingArt <= 0 {
                pendingArt = 0
                AppServices.listenArt.save()
            }
            _ = v
        }
    }

    /// 本人が選んだ対応づけを覚える（同じ曲名・アーティストの行が全部差し変わる）。
    func match(_ e: ListenEntry, to song: Song) {
        AppServices.listenArt.setMatch(e, song: song)
        artVersion += 1
    }

    // MARK: 再生

    /// 一覧に出ている順のまま、押した行から流す。Spotify の取り込みで YouTube Music に見つからなかった曲は再生できないので、キューに入れない。
    func playFrom(_ rows: [StatsRow], clicked: StatsRow) {
        let playable = rows.filter { !isUnmatched($0) }
        guard let index = playable.firstIndex(where: { $0.id == clicked.id }) else { return }
        AppServices.player.playList(playable.map { song(for: $0) }, start: index)
    }

    private var artistIds: [String: String] = [:]

    /// 名前から YouTube Music のアーティストを探す（同じ名前を優先し、無ければ最初の候補）。見つけた ID は覚える。
    func artistId(_ name: String) async -> String? {
        if let known = artistIds[name] { return known }
        guard let page = (try? await AppServices.music.searchArtists(name))?.value else { return nil }
        let hit = page.items.first { $0.name.trimmingCharacters(in: .whitespaces).caseInsensitiveCompare(name.trimmingCharacters(in: .whitespaces)) == .orderedSame } ?? page.items.first
        guard let hit else { return nil }
        artistIds[name] = hit.browseId
        return hit.browseId
    }

    /// そのアーティストの曲を流す（アーティストのページの再生と同じ: 人気の曲から、続けて「すべての曲」）。
    func playArtist(_ name: String, shuffle: Bool? = nil) {
        Task {
            guard let id = await artistId(name), let artist = (try? await AppServices.music.artist(id))?.value, !artist.topSongs.isEmpty else {
                AppServices.player.message = L.t("アーティストの曲を読み込めませんでした", "Couldn't load the artist's songs")
                return
            }
            let all = artist.allSongsPlaylistId.map { pid in Task { try? await AppServices.music.fullPlaylist(pid) } }
            await AppServices.player.playArtist(id, artist.topSongs, start: 0, shuffle: shuffle, allSongs: all)
        }
    }

    func openArtist(_ name: String) {
        Task { if let id = await artistId(name) { AppServices.nav.artist(id) } }
    }

    // MARK: 取り込み

    /// YouTube Music の再生履歴（全端末ぶん）を取り込む。起動後と数時間おき・統計を開いたとき。取り込んだ件数を返す。
    @discardableResult
    func importHistory() async -> Int {
        await ListenHistorySync.run()
    }

    /// 置かれた・選ばれたファイルから取り込む。結果の文。
    func importFiles(_ urls: [URL]) async -> String {
        importing = true
        defer { importing = false }
        let log = AppServices.listens!
        let report = await Task.detached { HistoryFileImport.importFiles(urls, into: log) }.value
        rebuild()
        if report.found == 0 {
            return L.t("履歴のファイルが見つかりません（watch-history.json、Streaming_History_Audio_*.json、StreamingHistory_music_*.json）。Google は JSON 形式で書き出してください",
                       "No history files found (watch-history.json, Streaming_History_Audio_*.json, StreamingHistory_music_*.json). Export Google data in JSON format")
        }
        return L.t("取り込みました: Google \(report.google) 件、Spotify \(report.spotify) 件（すでにある分・30 秒に満たない分などは飛ばしました）",
                   "Imported: Google \(report.google), Spotify \(report.spotify) (duplicates and plays under 30 s skipped)")
    }

    // MARK: 文言

    func dayTitle(_ d: LocalDay) -> String {
        let today = zoneToday
        if d == today { return L.t("今日", "Today") }
        if d == today.adding(days: -1) { return L.t("昨日", "Yesterday") }
        return L.t("\(d.year)年\(d.month)月\(d.day)日", "\(Self.monthNames[d.month - 1]) \(d.day), \(d.year)")
    }

    private static let monthNames = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]

    static func time(_ date: Date, _ zone: TimeZone) -> String {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.timeZone = zone
        f.dateFormat = "HH:mm"
        return f.string(from: date)
    }

    static func duration(_ seconds: Int64) -> String {
        seconds >= 3600 ? L.t("\(seconds / 3600) 時間 \(seconds % 3600 / 60) 分", "\(seconds / 3600) h \(seconds % 3600 / 60) m") : L.t("\(seconds / 60) 分", "\(seconds / 60) min")
    }

    func deviceName(_ id: String) -> String {
        if id.hasPrefix(SpotifyHistoryImport.devicePrefix) { return "Spotify（\(id.dropFirst(SpotifyHistoryImport.devicePrefix.count))）" }
        if id == TakeoutImport.deviceId { return L.t("Google のデータ（Takeout）", "Google data (Takeout)") }
        if id == HistoryImport.deviceId { return L.t("YouTube Music の履歴（全端末）", "YouTube Music history (all devices)") }
        if id == AppServices.listens.deviceId { return L.t("この端末", "This device") }
        return L.t("端末 ", "Device ") + id.prefix(6)
    }

    /// Spotify の曲のリンク。記録に曲の URI があればその曲、無ければ（通常版の書き出し）曲名とアーティストでの検索のリンク。
    static func spotifyLink(_ e: ListenEntry) -> String {
        let marker = "spotify:track:"
        if let r = e.videoId.range(of: marker), r.upperBound < e.videoId.endIndex { return "https://open.spotify.com/track/" + e.videoId[r.upperBound...] }
        let q = "\(e.title) \(e.artist)".addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? ""
        return "https://open.spotify.com/search/" + q
    }

    static func copy(_ text: String) {
        #if os(macOS)
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(text, forType: .string)
        #else
            UIPasteboard.general.string = text
        #endif
    }
}

/// YouTube Music の再生履歴（全端末ぶん）を聴取ログへ取り込む。履歴の窓口は直近の約 200 曲しか返さないので、
/// 開いたときだけでなく、起動後と数時間おきに裏で取り込んで、取りこぼしを減らす（ログに残したものは消えない）。
@MainActor
enum ListenHistorySync {
    private static var running = false
    private static let maxPages = 100

    /// 取り込んだ件数。ログイン前・切ってあるとき・別の取り込み中は 0。
    static func run() async -> Int {
        guard AppServices.settings.recordListens, AppServices.client.isLoggedIn, !running else { return 0 }
        running = true
        defer { running = false }
        // 続きがあれば尽きるまで読む。区切りは同じ題が次のページにも続くので、全部集めてから 1 回で変換する
        var sections: [HistorySection] = []
        var token: String?
        for _ in 0..<maxPages {
            guard let page = (try? await AppServices.music.history(continuation: token))?.value else { break }
            sections.append(contentsOf: page.sections)
            guard let next = page.continuation, next != token else { break }
            token = next
        }
        guard !sections.isEmpty else { return 0 }
        let entries = HistoryImport.toEntries(sections, now: Date(), zone: .current, existing: AppServices.listens.all)
        let added = AppServices.listens.importEntries(entries)
        AppPaths.log("stats history sections=\(sections.count) songs=\(sections.reduce(0) { $0 + $1.songs.count }) added=\(added)")
        return added
    }

    /// 起動後に 1 回、そのあと数時間おきに取り込む。ログインするまでは待つ。
    static func loop() {
        Task {
            while true {
                try? await Task.sleep(for: .seconds(20))
                if AppServices.client.isLoggedIn { _ = await run() }
                try? await Task.sleep(for: .seconds(3 * 3600))
            }
        }
    }
}
