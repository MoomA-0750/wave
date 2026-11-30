import Foundation
import SQLite3
import XCTest

@testable import WaveCore

/// 聴取ログの SQLite 保存（追加・取り込み・jsonl からの移行・全消去・同期の窓口）。
final class ListenDbTests: XCTestCase {
    private var dirs: [URL] = []

    override func tearDown() {
        for d in dirs { try? FileManager.default.removeItem(at: d) }
    }

    private func tempDir() -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("wave-listendb-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        dirs.append(url)
        return url
    }

    private func entry(_ id: String, _ at: Int64, device: String = "d1", source: String = ListenStats.sourceYouTubeMusic) -> ListenEntry {
        ListenEntry(id: id, deviceId: device, videoId: "v-\(id)", title: "曲\(id)", artist: "X", album: "Al", durationSeconds: 200, playedAtMs: at, listenedSeconds: 90, source: source)
    }

    private let nov: Int64 = 1_794_700_800_000
    private let oct: Int64 = 1_792_022_400_000

    private func legacyLine(_ e: ListenEntry) -> String { String(decoding: try! JSONEncoder().encode(e), as: UTF8.self) }

    /// 試験で DB を直接いじる。
    private func sql(_ dir: URL, _ statement: String) {
        var db: OpaquePointer?
        XCTAssertEqual(SQLITE_OK, sqlite3_open(dir.appendingPathComponent("listens.db").path, &db))
        XCTAssertEqual(SQLITE_OK, sqlite3_exec(db, statement, nil, nil, nil))
        sqlite3_close(db)
    }

    func testRecordAddsOneRowAndSurvivesReopen() {
        let dir = tempDir()
        let song = Song(videoId: "v1", title: "曲", artists: [ArtistRef(name: "X", browseId: nil)], album: AlbumRef(title: "Al", browseId: nil), durationSeconds: 200, thumbnailUrl: nil)
        let db = ListenDb(directory: dir)
        db.record(song: song, listenedSeconds: 31, nowMs: nov)
        db.record(song: song, listenedSeconds: 40, nowMs: nov + 1_000)
        db.record(song: song, listenedSeconds: 40, nowMs: nov + 1_000) // 同じ ID は足さない
        XCTAssertEqual(2, db.count)
        XCTAssertEqual(["2026-11"], db.ownMonths())
        let again = ListenDb(directory: dir)
        XCTAssertEqual(2, again.count)
        XCTAssertEqual(db.deviceId, again.deviceId)
        XCTAssertEqual("Al", again.all[0].album)
        XCTAssertEqual(200, again.all[0].durationSeconds)
        XCTAssertEqual(ListenStats.sourceYouTubeMusic, again.all[0].source)
        XCTAssertTrue(FileManager.default.fileExists(atPath: dir.appendingPathComponent("listens.db").path))
    }

    func testChangeNotificationAndChangedMonths() {
        let db = ListenDb(directory: tempDir())
        var calls = 0
        db.onChange = { calls += 1 }
        XCTAssertEqual(2, db.importEntries([entry("a", nov), entry("b", oct)]))
        XCTAssertEqual(1, calls)
        XCTAssertEqual(0, db.importEntries([entry("a", nov)]))
        XCTAssertEqual(1, calls, "足さなかったときは知らせない")
        XCTAssertEqual(["2026-10", "2026-11"], db.takeChangedMonths())
        XCTAssertEqual([], db.takeChangedMonths())
        db.markAllChanged()
        XCTAssertEqual(["2026-10", "2026-11"], db.takeChangedMonths())
        // 中継から取り戻した分は、変更の印を付けない
        XCTAssertEqual(1, db.mergeOwn([entry("c", nov + 1), entry("a", nov)]))
        XCTAssertEqual([], db.takeChangedMonths())
    }

    func testMonthIsUtcAndHandlesEdges() {
        XCTAssertEqual("2026-11", ListenDb.monthOf(nov))
        XCTAssertEqual("2024-02", ListenDb.monthOf(1_709_251_199_999)) // 2024-02-29 23:59:59.999
        XCTAssertEqual("2024-03", ListenDb.monthOf(1_709_251_200_000))
        XCTAssertEqual("1970-01", ListenDb.monthOf(0))
        XCTAssertEqual("1969-12", ListenDb.monthOf(-1_000))
    }

    func testSpotifyImportKeepsOneOfNearbyDuplicatesAndPrefersExtended() {
        let dir = tempDir()
        let db = ListenDb(directory: dir)
        func spotify(_ id: String, _ at: Int64, device: String) -> ListenEntry {
            ListenEntry(id: id, deviceId: device, videoId: "spotify:t", title: "曲", artist: "X", album: nil, durationSeconds: nil, playedAtMs: at, listenedSeconds: 200, source: ListenStats.sourceSpotifyImport)
        }
        XCTAssertEqual(1, db.importSpotify([spotify("a", 1_000_000, device: "spotify:export")]))
        XCTAssertEqual(1, db.importSpotify([spotify("b", 1_030_000, device: "spotify:iOS")]))
        XCTAssertEqual(["b"], db.all.map(\.id))
        XCTAssertEqual(0, db.importSpotify([spotify("c", 1_010_000, device: "spotify:export")]))
        XCTAssertEqual(1, db.importSpotify([spotify("d", 1_500_000, device: "spotify:iOS")]))
        XCTAssertEqual(2, ListenDb(directory: dir).count)
    }

    func testImportSortsAndRemoveAndClear() {
        let dir = tempDir()
        let db = ListenDb(directory: dir)
        XCTAssertEqual(2, db.importEntries([entry("b", 2_000), entry("a", 1_000)]))
        XCTAssertEqual(["a", "b"], db.all.map(\.id))
        XCTAssertEqual(0, db.importEntries([entry("a", 1_000)]))
        XCTAssertEqual(1, db.removeWhere { $0.id == "a" })
        XCTAssertEqual(["b"], db.all.map(\.id))
        _ = db.takeChangedMonths()
        db.clear()
        XCTAssertEqual(0, ListenDb(directory: dir).count)
        XCTAssertEqual(["1970-01"], db.takeChangedMonths(), "消した月は、空の塊を書くために印が残る")
        XCTAssertEqual(db.deviceId, ListenDb(directory: dir).deviceId, "全消去しても端末 ID は変えない")
    }

    func testRemoteBlocksAreUnionedByIdAndKeptApart() {
        let db = ListenDb(directory: tempDir())
        db.importEntries([entry("a", nov)])
        db.replaceRemote(blockDevice: "dev-b", blockKey: "2026-11", entries: [entry("a", nov), entry("r1", nov + 5, device: "guid-b"), entry("r2", nov + 9, device: "guid-b")])
        XCTAssertEqual(["a", "r1", "r2"], db.all.map(\.id), "同じ ID は 1 件にする")
        XCTAssertEqual(1, db.count)
        // 塊ごとの置き換え
        db.replaceRemote(blockDevice: "dev-b", blockKey: "2026-11", entries: [entry("r2", nov + 9, device: "guid-b")])
        XCTAssertEqual(["a", "r2"], db.all.map(\.id))
        db.replaceRemote(blockDevice: "dev-b", blockKey: "2026-11", entries: [])
        XCTAssertEqual(["a"], db.all.map(\.id))
        // 全消去は自分の記録だけ消し、ほかの端末の分は残る
        db.replaceRemote(blockDevice: "dev-c", blockKey: "2026-10", entries: [entry("c1", oct, device: "guid-c")])
        db.clear()
        XCTAssertEqual(["c1"], db.all.map(\.id))
    }

    func testSyncStateRoundTripsAndForgets() {
        let dir = tempDir()
        let db = ListenDb(directory: dir)
        db.setSync(StatsSyncRow(blockDevice: "me", blockKey: "2026-11", version: 3, contentHash: "h", storeId: "s", membersHash: "m"))
        db.setSync(StatsSyncRow(blockDevice: "me", blockKey: "2026-11", version: 4, contentHash: nil, storeId: "s", membersHash: nil))
        db.setSync(StatsSyncRow(blockDevice: "dev-b", blockKey: "2026-11.1", version: 1, contentHash: nil, storeId: nil, membersHash: nil))
        let rows = ListenDb(directory: dir).syncRows().sorted { $0.blockDevice < $1.blockDevice }
        XCTAssertEqual(2, rows.count)
        XCTAssertEqual(StatsSyncRow(blockDevice: "dev-b", blockKey: "2026-11.1", version: 1, contentHash: nil, storeId: nil, membersHash: nil), rows[0])
        XCTAssertEqual(StatsSyncRow(blockDevice: "me", blockKey: "2026-11", version: 4, contentHash: nil, storeId: "s", membersHash: nil), rows[1])
        db.forgetSync()
        XCTAssertEqual([], db.syncRows())
    }

    func testJsonlMigratesInOneGoRenamesAndKeepsTheDeviceId() throws {
        let dir = tempDir()
        let lines = [
            legacyLine(entry("a", nov)), "壊れた行", legacyLine(entry("a", nov)), legacyLine(entry("s1", oct, device: "spotify:OS", source: ListenStats.sourceSpotifyImport)),
        ]
        try (lines.joined(separator: "\n") + "\n").write(to: dir.appendingPathComponent("listens.jsonl"), atomically: true, encoding: .utf8)
        try "guid-old\n".write(to: dir.appendingPathComponent("listens-device.txt"), atomically: true, encoding: .utf8)
        let db = ListenDb(directory: dir)
        XCTAssertEqual("guid-old", db.deviceId)
        XCTAssertEqual(["s1", "a"], db.all.map(\.id), "重複と壊れた行は捨てる")
        XCTAssertEqual("spotify:macOS", db.all[0].deviceId, "Spotify の端末名のゆれをそろえる")
        XCTAssertFalse(FileManager.default.fileExists(atPath: dir.appendingPathComponent("listens.jsonl").path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: dir.appendingPathComponent("listens.jsonl.migrated").path))
        // 移行した分は、同期へ全部の月が変更として出る（markAllChanged か fullScan で拾う）
        XCTAssertEqual(["2026-10", "2026-11"], db.ownMonths())
        // 2 回目の起動では移し直さない（足した分が消えない）
        db.importEntries([entry("n", nov + 1)])
        let again = ListenDb(directory: dir)
        XCTAssertEqual(3, again.count)
        XCTAssertEqual("guid-old", again.deviceId)
    }

    func testAMigrationThatDiedHalfwayIsRedoneFromTheJsonl() throws {
        let dir = tempDir()
        let legacy = dir.appendingPathComponent("listens.jsonl")
        try (legacyLine(entry("a", nov)) + "\n" + legacyLine(entry("b", oct)) + "\n").write(to: legacy, atomically: true, encoding: .utf8)
        _ = ListenDb(directory: dir)
        // 途中で落ちた状態: 印が無く、移した途中の行（と、jsonl が残っている）
        try FileManager.default.moveItem(at: dir.appendingPathComponent("listens.jsonl.migrated"), to: legacy)
        sql(dir, "DELETE FROM meta WHERE key='ready'; DELETE FROM listens WHERE id='b'; INSERT INTO listens VALUES('stray','d','v','t','a',NULL,NULL,1,1,'s','1970-01');")
        let db = ListenDb(directory: dir)
        XCTAssertEqual(["b", "a"], db.all.map(\.id), "途中の行を捨てて、jsonl から作り直す")
        XCTAssertFalse(FileManager.default.fileExists(atPath: legacy.path))
    }

    func testAFreshInstallWithoutJsonlStartsEmptyWithAnId() {
        let dir = tempDir()
        let db = ListenDb(directory: dir)
        XCTAssertEqual(0, db.count)
        XCTAssertEqual(32, db.deviceId.count)
        XCTAssertEqual(db.deviceId, ListenDb(directory: dir).deviceId)
    }
}
