import Foundation

/// この端末の聴取ログ（ADR-0018 の 4）。端末の中に先に保存する。1 行 1 件の JSON Lines（listens.jsonl）で、
/// 1 回聴くたびに末尾へ 1 行足すだけにする（全体を書き直さない）。取り込み・上限の切り詰め・消去のときだけ作り直す。
/// 中継への同期は次の段階。
public final class ListenLog: @unchecked Sendable {
    public static let limit = 300_000

    private let lock = NSLock()
    private let fileURL: URL
    private let deviceURL: URL
    private var entries: [ListenEntry] = []
    private var ids = Set<String>()
    public let deviceId: String

    public init(directory: URL) {
        fileURL = directory.appendingPathComponent("listens.jsonl")
        deviceURL = directory.appendingPathComponent("listens-device.txt")
        if let saved = (try? String(contentsOf: deviceURL, encoding: .utf8))?.trimmingCharacters(in: .whitespacesAndNewlines), !saved.isEmpty {
            deviceId = saved
        } else {
            deviceId = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
            try? deviceId.write(to: deviceURL, atomically: true, encoding: .utf8)
        }
        var changed = false
        if let data = try? Data(contentsOf: fileURL) {
            let decoder = JSONDecoder()
            for line in data.split(separator: UInt8(ascii: "\n")) {
                guard var e = try? decoder.decode(ListenEntry.self, from: Data(line)) else { continue }
                // 取り込み済みの Spotify の端末名のゆれ（OS / osx / ios など）をそろえる
                let fixed = SpotifyHistoryImport.normalizeDevice(e.deviceId)
                if fixed != e.deviceId {
                    e.deviceId = fixed
                    changed = true
                }
                if ids.insert(e.id).inserted { entries.append(e) }
            }
        }
        if changed { rewriteLocked() }
    }

    public var all: [ListenEntry] { lock.withLock { entries } }

    public var count: Int { lock.withLock { entries.count } }

    /// 1回聴いた（30秒か曲長の半分に達した）。末尾に 1 行足す。
    public func record(song: Song, listenedSeconds: Int, nowMs: Int64) {
        let entry = ListenEntry(id: "\(deviceId):\(nowMs):\(song.videoId)", deviceId: deviceId, videoId: song.videoId, title: song.title,
                                artist: song.artistsText, album: song.album?.title, durationSeconds: song.durationSeconds, playedAtMs: nowMs,
                                listenedSeconds: max(0, listenedSeconds), source: ListenStats.sourceOf(song.videoId))
        lock.withLock {
            guard ids.insert(entry.id).inserted else { return }
            entries.append(entry)
            if entries.count > ListenLog.limit {
                trimLocked()
                rewriteLocked()
            } else {
                appendLocked(entry)
            }
        }
    }

    /// 外から来た記録（YouTube の履歴など）を足す。同じ ID は足さない。足した件数を返す。
    @discardableResult
    public func importEntries(_ incoming: [ListenEntry]) -> Int {
        lock.withLock { importLocked(incoming) }
    }

    private func importLocked(_ incoming: [ListenEntry]) -> Int {
        var fresh: [ListenEntry] = []
        for e in incoming where ids.insert(e.id).inserted { fresh.append(e) }
        if fresh.isEmpty { return 0 }
        entries.append(contentsOf: fresh)
        entries.sort { $0.playedAtMs < $1.playedAtMs }
        trimLocked()
        rewriteLocked()
        return fresh.count
    }

    /// Spotify の履歴を足す。通常版（endTime が分まで）と拡張版（秒まで）は同じ再生を別の時刻の形で持つので、
    /// 同じ曲が 2 分以内にあれば同じ再生とみなす。重なったときは、新しい platform の付いた拡張版を残す。
    @discardableResult
    public func importSpotify(_ incoming: [ListenEntry]) -> Int {
        lock.withLock {
            let window: Int64 = 120_000
            func key(_ e: ListenEntry) -> String { e.title + "\u{1}" + e.artist }
            var byKey: [String: [ListenEntry]] = [:]
            for e in entries where e.source == ListenStats.sourceSpotifyImport { byKey[key(e), default: []].append(e) }
            var drop = Set<String>()
            var fresh: [ListenEntry] = []
            for e in incoming {
                if ids.contains(e.id) { continue }
                let near = byKey[key(e)]?.first { abs($0.playedAtMs - e.playedAtMs) <= window && !drop.contains($0.id) }
                if let near {
                    // 既にある方が通常版で、これが拡張版なら入れ替える。それ以外は同じ再生なので足さない
                    if near.deviceId == "spotify:export" && e.deviceId != "spotify:export" { drop.insert(near.id) } else { continue }
                }
                fresh.append(e)
            }
            if !drop.isEmpty {
                entries.removeAll { drop.contains($0.id) }
                for id in drop { ids.remove(id) }
            }
            let added = importLocked(fresh)
            if added == 0 && !drop.isEmpty { rewriteLocked() }
            return added
        }
    }

    /// 条件に合う記録を消す（取り込みの作り直し用）。消した件数を返す。
    @discardableResult
    public func removeWhere(_ match: (ListenEntry) -> Bool) -> Int {
        lock.withLock {
            let before = entries.count
            entries.removeAll(where: match)
            ids = Set(entries.map(\.id))
            if entries.count != before { rewriteLocked() }
            return before - entries.count
        }
    }

    /// 端末の中の聴取ログを全部消す。
    public func clear() {
        lock.withLock {
            entries.removeAll()
            ids.removeAll()
            rewriteLocked()
        }
    }

    private func trimLocked() {
        if entries.count > ListenLog.limit {
            for e in entries.prefix(entries.count - ListenLog.limit) { ids.remove(e.id) }
            entries.removeFirst(entries.count - ListenLog.limit)
        }
    }

    private func line(_ e: ListenEntry) -> Data? {
        guard var d = try? JSONEncoder().encode(e) else { return nil }
        d.append(UInt8(ascii: "\n"))
        return d
    }

    private func appendLocked(_ e: ListenEntry) {
        guard let d = line(e) else { return }
        if let handle = try? FileHandle(forWritingTo: fileURL) {
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: d)
        } else {
            try? d.write(to: fileURL, options: .atomic)
        }
    }

    private func rewriteLocked() {
        var data = Data()
        for e in entries { if let d = line(e) { data.append(d) } }
        try? data.write(to: fileURL, options: .atomic)
    }
}
