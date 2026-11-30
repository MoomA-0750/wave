import Foundation
import SQLite3

/// 同期の記録 1 行。blockDevice は塊を書いた端末（Connect の端末 ID）、blockKey は `YYYY-MM[.N]`。
public struct StatsSyncRow: Equatable, Sendable {
    public var blockDevice: String
    public var blockKey: String
    public var version: Int64
    public var contentHash: String?
    public var storeId: String?
    public var membersHash: String?

    public init(blockDevice: String, blockKey: String, version: Int64, contentHash: String?, storeId: String?, membersHash: String?) {
        self.blockDevice = blockDevice
        self.blockKey = blockKey
        self.version = version
        self.contentHash = contentHash
        self.storeId = storeId
        self.membersHash = membersHash
    }
}

/// StatsSync が使う保存の窓口（ListenDb が実装する）。
public protocol StatsStorage: AnyObject {
    var deviceId: String { get }
    /// 自分の記録が変わった月（取り出すと空になる）。
    func takeChangedMonths() -> [String]
    func markAllChanged()
    func ownMonths() -> [String]
    func ownEntries(month: String) -> [ListenEntry]
    func syncRows() -> [StatsSyncRow]
    func setSync(_ row: StatsSyncRow)
    func forgetSync()
    /// ほかの端末の塊を丸ごと置き換える（消した・入れ替えた行も伝わる）。
    func replaceRemote(blockDevice: String, blockKey: String, entries: [ListenEntry])
    /// 中継にあった自分の塊の記録を、手元に無いものだけ足す。足した件数。
    @discardableResult func mergeOwn(_ entries: [ListenEntry]) -> Int
}

/// この端末の聴取ログの保存（SQLite、ADR-0018）。記録の追加は 1 行の INSERT で、全体を書き直さない。
/// 自分が書いた記録（listens）と、ほかの端末の塊から来た記録（remote_listens。塊ごとに丸ごと置き換える）を分けて持つ。
/// 中継との同期の窓口（StatsStorage）も兼ねる。Windows 版の ListenDb と同じ表。
public final class ListenDb: StatsStorage, @unchecked Sendable {
    private let lock = NSLock()
    private let conn: SqliteConn
    private var changedMonths = Set<String>()
    public let deviceId: String

    /// 自分の記録が変わった（追加・取り込み・消去）。同期はこれでまとめ書きの時計を進める。ロックの外で呼ぶ。
    public var onChange: (() -> Void)?

    public init(directory: URL) {
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let dbURL = directory.appendingPathComponent("listens.db")
        let legacy = directory.appendingPathComponent("listens.jsonl")
        let deviceFile = directory.appendingPathComponent("listens-device.txt")
        let c = SqliteConn(path: dbURL.path) ?? SqliteConn(path: ":memory:")!
        conn = c
        _ = try? c.run("PRAGMA journal_mode=WAL")
        _ = try? c.run("PRAGMA synchronous=FULL")
        try? c.exec("CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL)")
        try? c.exec(
            """
            CREATE TABLE IF NOT EXISTS listens(
                id TEXT PRIMARY KEY, device_id TEXT NOT NULL, video_id TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT,
                duration INTEGER, played_at_ms INTEGER NOT NULL, listened_s INTEGER NOT NULL, source TEXT NOT NULL, month TEXT NOT NULL)
            """)
        try? c.exec("CREATE INDEX IF NOT EXISTS listens_month ON listens(month)")
        try? c.exec(
            """
            CREATE TABLE IF NOT EXISTS remote_listens(
                block_device TEXT NOT NULL, block_key TEXT NOT NULL,
                id TEXT NOT NULL, device_id TEXT NOT NULL, video_id TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT,
                duration INTEGER, played_at_ms INTEGER NOT NULL, listened_s INTEGER NOT NULL, source TEXT NOT NULL,
                PRIMARY KEY(block_device, block_key, id))
            """)
        try? c.exec("CREATE INDEX IF NOT EXISTS remote_listens_id ON remote_listens(id)")
        try? c.exec(
            """
            CREATE TABLE IF NOT EXISTS sync_state(
                block_device TEXT NOT NULL, block_key TEXT NOT NULL, version INTEGER NOT NULL, content_hash TEXT, store_id TEXT, members_hash TEXT,
                PRIMARY KEY(block_device, block_key))
            """)

        // 「移行済み」の印（meta.ready）を最後に入れる。途中で落ちたら印が無いので、次の起動で作り直す
        var id = ""
        if ((try? c.text("SELECT value FROM meta WHERE key='ready'")) ?? nil) == nil {
            id = ListenDb.migrate(c, legacy: legacy, deviceFile: deviceFile)
        } else {
            id = ((try? c.text("SELECT value FROM meta WHERE key='device_id'")) ?? nil) ?? ""
        }
        if id.isEmpty { id = ListenDb.newDeviceId() }
        deviceId = id

        // 取り込み済みの Spotify の端末名のゆれ（OS / osx / ios など）をそろえる（記録の ID は変えない）
        let rows =
            (try? c.query("SELECT id, device_id FROM listens WHERE source=?", [.text(ListenStats.sourceSpotifyImport)]) { ($0.string(0), $0.string(1)) }) ?? []
        for (rowId, dev) in rows {
            let fixed = SpotifyHistoryImport.normalizeDevice(dev)
            if fixed != dev { _ = try? c.run("UPDATE listens SET device_id=? WHERE id=?", [.text(fixed), .text(rowId)]) }
        }
    }

    private static func newDeviceId() -> String { UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased() }

    /// jsonl から 1 トランザクションで移し、`.migrated` に改名する。端末 ID を返す。失敗したら印を残さず（次の起動でやり直す）、端末 ID だけ返す。
    private static func migrate(_ c: SqliteConn, legacy: URL, deviceFile: URL) -> String {
        var device = (try? String(contentsOf: deviceFile, encoding: .utf8))?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if device.isEmpty { device = newDeviceId() }
        var entries: [ListenEntry] = []
        let hasLegacy = FileManager.default.fileExists(atPath: legacy.path)
        if hasLegacy, let data = try? Data(contentsOf: legacy) {
            let decoder = JSONDecoder()
            for line in data.split(separator: UInt8(ascii: "\n")) {
                guard var e = try? decoder.decode(ListenEntry.self, from: Data(line)) else { continue }
                e.deviceId = SpotifyHistoryImport.normalizeDevice(e.deviceId)
                entries.append(e)
            }
        } else if hasLegacy {
            return device // 読めない（権限など）。印を付けずに、次の起動でやり直す
        }
        do {
            try c.exec("BEGIN IMMEDIATE")
            do {
                try c.exec("DELETE FROM listens")
                try ListenDb.insert(c, entries) { _, _ in }
                try c.run("INSERT OR REPLACE INTO meta(key,value) VALUES('device_id', ?)", [.text(device)])
                try c.run("INSERT OR REPLACE INTO meta(key,value) VALUES('ready','1')")
                try c.exec("COMMIT")
            } catch {
                try? c.exec("ROLLBACK")
                throw error
            }
        } catch {
            return device
        }
        if hasLegacy {
            let done = legacy.appendingPathExtension("migrated")
            try? FileManager.default.removeItem(at: done)
            try? FileManager.default.moveItem(at: legacy, to: done)
        }
        return device
    }

    /// UTC の月（`YYYY-MM`）。
    public static func monthOf(_ playedAtMs: Int64) -> String {
        let day: Int64 = 86_400_000
        let days = playedAtMs >= 0 ? playedAtMs / day : -((-playedAtMs + day - 1) / day)
        let z = days + 719_468
        let era = (z >= 0 ? z : z - 146_096) / 146_097
        let doe = z - era * 146_097
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100)
        let mp = (5 * doy + 2) / 153
        let month = mp < 10 ? mp + 3 : mp - 9
        let year = yoe + era * 400 + (month <= 2 ? 1 : 0)
        return String(format: "%04d-%02d", Int(year), Int(month))
    }

    private static let columns = "id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source"

    private static func read(_ r: SqliteRow) -> ListenEntry {
        ListenEntry(
            id: r.string(0), deviceId: r.string(1), videoId: r.string(2), title: r.string(3), artist: r.string(4), album: r.optString(5),
            durationSeconds: r.optInt(6).map { Int($0) }, playedAtMs: r.int(7), listenedSeconds: Int(r.int(8)), source: r.string(9))
    }

    /// id・device_id・video_id・title・artist・album・duration・played_at_ms・listened_s・source の順。
    private static func entryBinds(_ e: ListenEntry) -> [SqliteBind] {
        var out: [SqliteBind] = [.text(e.id), .text(e.deviceId), .text(e.videoId), .text(e.title), .text(e.artist)]
        out.append(.opt(e.album))
        out.append(.opt(e.durationSeconds.map { Int64($0) }))
        out.append(.int(e.playedAtMs))
        out.append(.int(Int64(e.listenedSeconds)))
        out.append(.text(e.source))
        return out
    }

    /// 自分の記録として入れる（同じ ID は足さない）。足したかを 1 件ごとに渡す。
    private static func insert(_ c: SqliteConn, _ entries: [ListenEntry], _ result: (ListenEntry, Bool) -> Void) throws {
        try c.each(
            "INSERT OR IGNORE INTO listens(id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source, month) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
            entries,
            { ListenDb.entryBinds($0) + [SqliteBind.text(ListenDb.monthOf($0.playedAtMs))] }, result)
    }

    // MARK: 読む

    /// 自分の記録とほかの端末の塊の記録（同じ ID は自分のものを残す）。古い順。
    public var all: [ListenEntry] {
        lock.withLock {
            (try? conn.query(
                """
                SELECT \(ListenDb.columns) FROM (
                    SELECT \(ListenDb.columns) FROM listens
                    UNION ALL SELECT \(ListenDb.columns) FROM remote_listens WHERE id NOT IN (SELECT id FROM listens)
                ) GROUP BY id ORDER BY played_at_ms, id
                """, [], ListenDb.read)) ?? []
        }
    }

    /// 自分が書いた記録の数（ほかの端末の塊から来たものは含めない）。
    public var count: Int { lock.withLock { Int((try? conn.int("SELECT COUNT(*) FROM listens")) ?? 0) } }

    /// 自分が書いた記録（古い順）。
    public var ownEntries: [ListenEntry] {
        lock.withLock { (try? conn.query("SELECT \(ListenDb.columns) FROM listens ORDER BY played_at_ms, id", [], ListenDb.read)) ?? [] }
    }

    // MARK: 書く（自分の記録）

    /// 1回聴いた（30秒か曲長の半分に達した）。同じ ID は足さない。
    public func record(song: Song, listenedSeconds: Int, nowMs: Int64) {
        let entry = ListenEntry(
            id: "\(deviceId):\(nowMs):\(song.videoId)", deviceId: deviceId, videoId: song.videoId, title: song.title, artist: song.artistsText,
            album: song.album?.title, durationSeconds: song.durationSeconds, playedAtMs: nowMs, listenedSeconds: max(0, listenedSeconds),
            source: ListenStats.sourceOf(song.videoId))
        if addLocked([entry]) > 0 { onChange?() }
    }

    /// 外から来た記録（YouTube の履歴など）を足す。同じ ID は足さない。足した件数を返す。
    @discardableResult
    public func importEntries(_ incoming: [ListenEntry]) -> Int {
        let added = addLocked(incoming)
        if added > 0 { onChange?() }
        return added
    }

    private func addLocked(_ entries: [ListenEntry]) -> Int {
        lock.withLock {
            var added = 0
            var months = Set<String>()
            do {
                try conn.exec("BEGIN IMMEDIATE")
                do {
                    try ListenDb.insert(conn, entries) { e, changed in
                        if changed {
                            added += 1
                            months.insert(ListenDb.monthOf(e.playedAtMs))
                        }
                    }
                    try conn.exec("COMMIT")
                } catch {
                    try? conn.exec("ROLLBACK")
                    return 0
                }
            } catch {
                return 0
            }
            changedMonths.formUnion(months)
            return added
        }
    }

    /// Spotify の履歴を足す。通常版（endTime が分まで）と拡張版（秒まで）は同じ再生を別の時刻の形で持つので、
    /// 同じ曲が 2 分以内にあれば同じ再生とみなす。重なったときは、新しい platform の付いた拡張版を残す。
    @discardableResult
    public func importSpotify(_ incoming: [ListenEntry]) -> Int {
        let added: Int = lock.withLock {
            let window: Int64 = 120_000
            func key(_ e: ListenEntry) -> String { e.title + "\u{1}" + e.artist }
            let spotify =
                (try? conn.query("SELECT \(ListenDb.columns) FROM listens WHERE source=?", [.text(ListenStats.sourceSpotifyImport)], ListenDb.read)) ?? []
            let known = Set(spotify.map(\.id))
            var byKey: [String: [ListenEntry]] = [:]
            for e in spotify { byKey[key(e), default: []].append(e) }
            var drop = Set<String>()
            var fresh: [ListenEntry] = []
            for e in incoming {
                if known.contains(e.id) { continue }
                let near = byKey[key(e)]?.first { abs($0.playedAtMs - e.playedAtMs) <= window && !drop.contains($0.id) }
                if let near {
                    // 既にある方が通常版で、これが拡張版なら入れ替える。それ以外は同じ再生なので足さない
                    if near.deviceId == "spotify:export" && e.deviceId != "spotify:export" { drop.insert(near.id) } else { continue }
                }
                fresh.append(e)
            }
            var added = 0
            var months = Set<String>()
            do {
                try conn.exec("BEGIN IMMEDIATE")
                do {
                    for e in spotify where drop.contains(e.id) {
                        try conn.run("DELETE FROM listens WHERE id=?", [.text(e.id)])
                        months.insert(ListenDb.monthOf(e.playedAtMs))
                    }
                    try ListenDb.insert(conn, fresh) { e, changed in
                        if changed {
                            added += 1
                            months.insert(ListenDb.monthOf(e.playedAtMs))
                        }
                    }
                    try conn.exec("COMMIT")
                } catch {
                    try? conn.exec("ROLLBACK")
                    return 0
                }
            } catch {
                return 0
            }
            changedMonths.formUnion(months)
            return added
        }
        if added > 0 { onChange?() }
        return added
    }

    /// 条件に合う自分の記録を消す（取り込みの作り直し用）。消した件数を返す。
    @discardableResult
    public func removeWhere(_ match: (ListenEntry) -> Bool) -> Int {
        let removed: Int = lock.withLock {
            let own = (try? conn.query("SELECT \(ListenDb.columns) FROM listens", [], ListenDb.read)) ?? []
            let doomed = own.filter(match)
            if doomed.isEmpty { return 0 }
            do {
                try conn.exec("BEGIN IMMEDIATE")
                do {
                    for e in doomed { try conn.run("DELETE FROM listens WHERE id=?", [.text(e.id)]) }
                    try conn.exec("COMMIT")
                } catch {
                    try? conn.exec("ROLLBACK")
                    return 0
                }
            } catch {
                return 0
            }
            for e in doomed { changedMonths.insert(ListenDb.monthOf(e.playedAtMs)) }
            return doomed.count
        }
        if removed > 0 { onChange?() }
        return removed
    }

    /// 自分の記録を全部消す（設定の「統計を全消去」）。同期は、書いてあった塊を空にして書く（ほかの端末から来た分は消さない）。
    public func clear() {
        lock.withLock {
            let months = (try? conn.query("SELECT DISTINCT month FROM listens", []) { $0.string(0) }) ?? []
            guard (try? conn.run("DELETE FROM listens")) != nil else { return }
            changedMonths.formUnion(months)
        }
        onChange?()
    }

    // MARK: StatsStorage

    public func takeChangedMonths() -> [String] {
        lock.withLock {
            let taken = changedMonths.sorted()
            changedMonths.removeAll()
            return taken
        }
    }

    public func markAllChanged() {
        lock.withLock { changedMonths.formUnion((try? conn.query("SELECT DISTINCT month FROM listens", []) { $0.string(0) }) ?? []) }
    }

    public func ownMonths() -> [String] {
        lock.withLock { (try? conn.query("SELECT DISTINCT month FROM listens ORDER BY month", []) { $0.string(0) }) ?? [] }
    }

    public func ownEntries(month: String) -> [ListenEntry] {
        lock.withLock {
            (try? conn.query("SELECT \(ListenDb.columns) FROM listens WHERE month=? ORDER BY played_at_ms, id", [.text(month)], ListenDb.read)) ?? []
        }
    }

    public func syncRows() -> [StatsSyncRow] {
        lock.withLock {
            (try? conn.query("SELECT block_device, block_key, version, content_hash, store_id, members_hash FROM sync_state", []) {
                StatsSyncRow(
                    blockDevice: $0.string(0), blockKey: $0.string(1), version: $0.int(2), contentHash: $0.optString(3), storeId: $0.optString(4),
                    membersHash: $0.optString(5))
            }) ?? []
        }
    }

    public func setSync(_ row: StatsSyncRow) {
        lock.withLock {
            _ = try? conn.run(
                "INSERT OR REPLACE INTO sync_state(block_device, block_key, version, content_hash, store_id, members_hash) VALUES(?,?,?,?,?,?)",
                [.text(row.blockDevice), .text(row.blockKey), .int(row.version), .opt(row.contentHash), .opt(row.storeId), .opt(row.membersHash)])
        }
    }

    public func forgetSync() { lock.withLock { _ = try? conn.run("DELETE FROM sync_state") } }

    public func replaceRemote(blockDevice: String, blockKey: String, entries: [ListenEntry]) {
        lock.withLock {
            do {
                try conn.exec("BEGIN IMMEDIATE")
                do {
                    try conn.run("DELETE FROM remote_listens WHERE block_device=? AND block_key=?", [.text(blockDevice), .text(blockKey)])
                    try conn.each(
                        """
                        INSERT OR IGNORE INTO remote_listens(block_device, block_key, id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source)
                        VALUES(?,?,?,?,?,?,?,?,?,?,?,?)
                        """,
                        entries,
                        { [SqliteBind.text(blockDevice), SqliteBind.text(blockKey)] + ListenDb.entryBinds($0) }, { _, _ in })
                    try conn.exec("COMMIT")
                } catch {
                    try? conn.exec("ROLLBACK")
                }
            } catch {}
        }
    }

    @discardableResult
    public func mergeOwn(_ entries: [ListenEntry]) -> Int {
        lock.withLock {
            var added = 0
            do {
                try conn.exec("BEGIN IMMEDIATE")
                do {
                    try ListenDb.insert(conn, entries) { _, changed in if changed { added += 1 } }
                    try conn.exec("COMMIT")
                } catch {
                    try? conn.exec("ROLLBACK")
                    return 0
                }
            } catch {
                return 0
            }
            return added // 中継から来たものなので、変更の印は付けない（内容が変わらなければ書き直さない）
        }
    }
}

/// 以前の名前（jsonl の ListenLog）。呼び出しはそのまま使える。
public typealias ListenLog = ListenDb

// MARK: SQLite の薄い包み

struct SqliteError: Error {
    let message: String
}

enum SqliteBind {
    case text(String)
    case int(Int64)
    case null

    static func opt(_ s: String?) -> SqliteBind { s.map { .text($0) } ?? .null }
    static func opt(_ n: Int64?) -> SqliteBind { n.map { .int($0) } ?? .null }
}

struct SqliteRow {
    let stmt: OpaquePointer

    func string(_ i: Int32) -> String { sqlite3_column_text(stmt, i).map { String(cString: $0) } ?? "" }

    func optString(_ i: Int32) -> String? { sqlite3_column_type(stmt, i) == SQLITE_NULL ? nil : string(i) }

    func int(_ i: Int32) -> Int64 { sqlite3_column_int64(stmt, i) }

    func optInt(_ i: Int32) -> Int64? { sqlite3_column_type(stmt, i) == SQLITE_NULL ? nil : int(i) }
}

private let sqliteTransient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)

/// 1 本の接続（呼ぶ側の ListenDb がロックで 1 本ずつ使う）。
final class SqliteConn {
    private var db: OpaquePointer?

    init?(path: String) {
        if sqlite3_open_v2(path, &db, SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_FULLMUTEX, nil) != SQLITE_OK {
            sqlite3_close(db)
            return nil
        }
    }

    deinit { sqlite3_close(db) }

    private var message: String { db.map { String(cString: sqlite3_errmsg($0)) } ?? "closed" }

    private func prepare(_ sql: String) throws -> OpaquePointer {
        var stmt: OpaquePointer?
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK, let stmt else {
            sqlite3_finalize(stmt)
            throw SqliteError(message: message)
        }
        return stmt
    }

    private func bind(_ stmt: OpaquePointer, _ args: [SqliteBind]) {
        sqlite3_reset(stmt)
        sqlite3_clear_bindings(stmt)
        for (i, arg) in args.enumerated() {
            let index = Int32(i + 1)
            switch arg {
            case .text(let s): sqlite3_bind_text(stmt, index, s, -1, sqliteTransient)
            case .int(let n): sqlite3_bind_int64(stmt, index, n)
            case .null: sqlite3_bind_null(stmt, index)
            }
        }
    }

    /// 引数なしで 1 つ以上の文を実行する。
    func exec(_ sql: String) throws {
        if sqlite3_exec(db, sql, nil, nil, nil) != SQLITE_OK { throw SqliteError(message: message) }
    }

    /// 1 文を実行して、変わった行数を返す。
    @discardableResult
    func run(_ sql: String, _ args: [SqliteBind] = []) throws -> Int {
        let stmt = try prepare(sql)
        defer { sqlite3_finalize(stmt) }
        bind(stmt, args)
        let rc = sqlite3_step(stmt)
        guard rc == SQLITE_DONE || rc == SQLITE_ROW else { throw SqliteError(message: message) }
        return Int(sqlite3_changes(db))
    }

    /// 同じ文を項目ごとに実行する（1 回だけ prepare する）。
    func each<T>(_ sql: String, _ items: [T], _ args: (T) -> [SqliteBind], _ result: (T, Bool) -> Void) throws {
        let stmt = try prepare(sql)
        defer { sqlite3_finalize(stmt) }
        for item in items {
            bind(stmt, args(item))
            guard sqlite3_step(stmt) == SQLITE_DONE else { throw SqliteError(message: message) }
            result(item, sqlite3_changes(db) > 0)
        }
    }

    func query<T>(_ sql: String, _ args: [SqliteBind], _ read: (SqliteRow) -> T) throws -> [T] {
        let stmt = try prepare(sql)
        defer { sqlite3_finalize(stmt) }
        bind(stmt, args)
        var out: [T] = []
        while true {
            let rc = sqlite3_step(stmt)
            if rc == SQLITE_ROW {
                out.append(read(SqliteRow(stmt: stmt)))
            } else if rc == SQLITE_DONE {
                return out
            } else {
                throw SqliteError(message: message)
            }
        }
    }

    func text(_ sql: String) throws -> String? { try query(sql, []) { $0.optString(0) }.first ?? nil }

    func int(_ sql: String) throws -> Int64 { try query(sql, []) { $0.int(0) }.first ?? 0 }
}
