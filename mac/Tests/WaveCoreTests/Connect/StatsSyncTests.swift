import Foundation
import XCTest

@testable import WaveCore

private let nov: Int64 = 1_794_700_800_000  // 2026-11-15 UTC
private let oct: Int64 = 1_792_022_400_000  // 2026-10-15 UTC

private func entry(_ id: String, _ at: Int64, device: String = "guid-a", title: String = "曲") -> ListenEntry {
    ListenEntry(
        id: id, deviceId: device, videoId: "v-\(id)", title: title, artist: "X", album: nil, durationSeconds: 200, playedAtMs: at, listenedSeconds: 100,
        source: ListenStats.sourceYouTubeMusic)
}

private func tempDir() -> URL {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent("wave-statssync-\(UUID().uuidString)")
    try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
}

/// 聴取ログの同期（ADR-0018）。Windows 版の StatsSync と同じ筋を、偽の中継と ConnectClient で確かめる。
final class StatsSyncTests: XCTestCase {
    private var now: Int64 = 1_000_000
    private var relay: FakeRelay!
    private var a: SimDevice!
    private var b: SimDevice!
    private var dirs: [URL] = []

    override func setUp() {
        relay = FakeRelay(nowMs: { [unowned self] in self.now })
        a = SimDevice("A", relay: { [unowned self] in self.relay }, clock: { [unowned self] in self.now })
        b = SimDevice("B", relay: { [unowned self] in self.relay }, clock: { [unowned self] in self.now })
        a.enableStats()
        b.enableStats()
        dirs = [a.statsDirectory!, b.statsDirectory!]
    }

    override func tearDown() {
        for d in dirs { try? FileManager.default.removeItem(at: d) }
    }

    /// A がグループを作り、B を加える（どちらも聴取ログの同期は入）。
    private func setUpHousehold() throws {
        a.client.beginCreateHousehold()
        a.connect()
        try relay.run()
        XCTAssertTrue(relay.fromClient(a.deviceId, .householdCreate(.init(genesis: try MemberChain.genesis(signer: a.keys, keys: a.memberKeys)))))
        try relay.run()
        let responder = Pairing.Responder(
            identity: a.keys, deviceName: "A", accountId: "account-1", nowMs: { [unowned self] in self.now },
            confirmExtension: ConnectJSON.encode(try XCTUnwrap(a.client.currentJoinInfo())))
        let initiator = try Pairing.Initiator(
            offer: try XCTUnwrap(Pairing.decodeOffer(Pairing.encodeOffer(responder.offer))), identity: b.keys, deviceName: b.name,
            accountId: "account-1", helloExtension: ConnectJSON.encode(b.memberKeys))
        let confirm = try responder.onHello(try initiator.hello()).get()
        let confirmed = try initiator.onConfirm(confirm).get()
        let onA = try responder.onCodeEntered(confirmed.code).get()
        let memberKeys = try XCTUnwrap(ConnectJSON.decode(MemberKeys.self, from: try XCTUnwrap(onA.peerExtension)))
        XCTAssertTrue(
            relay.fromClient(
                a.deviceId, .chainAppend(.init(record: try MemberChain.add(signer: a.keys, chain: try XCTUnwrap(a.client.verifiedChain()), target: memberKeys)))))
        try relay.run()
        b.client.expectJoin(
            try XCTUnwrap(ConnectJSON.decode(ConnectClient.JoinInfo.self, from: try XCTUnwrap(confirmed.pair.peerExtension))), inviterDeviceId: a.deviceId)
        b.connect()
        try relay.run()
        XCTAssertTrue(b.events.contains(.joined))
    }

    /// まとめ書きの待ちが過ぎるまで時計を進めて、届けきる。
    private func settle(_ devices: SimDevice...) throws {
        now += StatsSync.debounceMs + 1_000
        for d in devices { try d.client.tick() }
        try relay.run()
    }

    private func ids(_ d: SimDevice) -> [String] { d.listens!.all.map(\.id) }

    func testTwoDevicesConvergeByBlocksAndRemoteIsKeptApart() throws {
        try setUpHousehold()
        a.listens!.importEntries([entry("a1", nov), entry("a2", oct)])
        // まとめ書きの待ちの間は書かない
        try relay.run()
        XCTAssertTrue(relay.statsBlocks.isEmpty)
        try settle(a, b)
        XCTAssertEqual(Set(["\(a.deviceId)/2026-11", "\(a.deviceId)/2026-10"]), Set(relay.statsBlocks.keys))
        XCTAssertEqual(["a2", "a1"], ids(b))
        XCTAssertEqual(0, b.listens!.count, "ほかの端末の記録は自分の記録に混ぜない")
        // B の記録も A に届く
        b.listens!.importEntries([entry("b1", nov + 1000, device: "guid-b")])
        try settle(a, b)
        XCTAssertEqual(["a2", "a1", "b1"], ids(a))
        XCTAssertEqual(1, relay.statsVersion(b.deviceId, "2026-11"))
        // 内容が変わらなければ書き直さない
        var puts = 0
        relay.onFromClient = { _, message in if case .statsPut = message { puts += 1 } }
        try a.client.stats!.onChainUpdated()
        try relay.run()
        XCTAssertEqual(0, puts, "包み直す必要の無い塊を書き直している")
    }

    /// アプリを閉じる前の flush: まとめ書きの待ちを待たずに書き、受け側は onRemote で統計の画面へ知らせられる。
    func testFlushBeforeExitWritesWithoutWaitingAndNotifiesTheOtherDevice() throws {
        try setUpHousehold()
        a.listens!.importEntries([entry("a1", nov)])
        try relay.run()
        XCTAssertTrue(relay.statsBlocks.isEmpty, "待ちの間は書かない")
        let before = b.remoteStatsCount
        try a.client.stats!.flush()
        try relay.run()
        XCTAssertFalse(relay.statsBlocks.isEmpty, "flush で待たずに書く")
        XCTAssertEqual(["a1"], ids(b))
        XCTAssertGreaterThan(b.remoteStatsCount, before, "ほかの端末の塊が届いたら onRemote が呼ばれる")
    }

    func testReplaceAndEraseReachTheOtherDevice() throws {
        try setUpHousehold()
        a.listens!.importEntries([entry("a1", nov), entry("a3", nov + 5000), entry("a2", oct)])
        try settle(a, b)
        XCTAssertEqual(["a2", "a1", "a3"], ids(b))
        // 消した行は、塊ごとの置き換えで相手からも消える
        XCTAssertEqual(1, a.listens!.removeWhere { $0.id == "a1" })
        try settle(a, b)
        XCTAssertEqual(["a2", "a3"], ids(b))
        XCTAssertEqual(2, relay.statsVersion(a.deviceId, "2026-11"))
        XCTAssertEqual(1, relay.statsVersion(a.deviceId, "2026-10"))
        // 全消去は空の塊で版を進める
        a.listens!.clear()
        try settle(a, b)
        XCTAssertEqual([], ids(b))
        XCTAssertEqual(3, relay.statsVersion(a.deviceId, "2026-11"))
        XCTAssertEqual(2, relay.statsVersion(a.deviceId, "2026-10"))
        // 消した後に別の月へ記録しても、古い塊は戻らない
        a.listens!.importEntries([entry("a9", nov + 9000)])
        try settle(a, b)
        XCTAssertEqual(["a9"], ids(b))
    }

    func testADeviceThatConnectsLaterCatchesUpAndWritesAfterReinstall() throws {
        try setUpHousehold()
        b.disconnect()
        a.listens!.importEntries([entry("a1", nov)])
        try settle(a)
        XCTAssertEqual([], ids(b))
        b.connect()
        try relay.run()
        XCTAssertEqual(["a1"], ids(b))
        // B はデータを失って（保存を消して）入れ直した。中継にある自分の塊を先に取り込み、そこへ新しい記録を足して書く
        b.listens!.importEntries([entry("b1", nov + 1, device: "guid-b")])
        try settle(a, b)
        b.disconnect()
        let fresh = tempDir()
        dirs.append(fresh)
        b.restart()
        b.enableStats(directory: fresh)
        b.listens!.importEntries([entry("b2", nov + 2, device: "guid-b")])
        b.connect()
        try relay.run()
        try settle(a, b)
        XCTAssertEqual(["b1", "b2"], b.listens!.ownEntries.map(\.id), "中継にあった自分の記録を取り戻していない")
        XCTAssertEqual(["a1", "b1", "b2"], ids(a))
        XCTAssertEqual(2, relay.statsVersion(b.deviceId, "2026-11"))
    }

    func testConflictIsOpenedMergedAndWrittenAgain() throws {
        try setUpHousehold()
        a.listens!.importEntries([entry("a1", nov)])
        // A の最初の書き込みの直前に、同じ端末のほかの書き手（入れ直した自分など）が先に書いていた
        let elder = entry("a0", nov - 1000)
        var injected = false
        relay.beforeStatsPut = { [unowned self] sender, put in
            guard sender == self.a.deviceId, !injected else { return }
            injected = true
            let plain = ConnectJSON.encodeToUTF8(StatsBody(month: put.month, entries: [elder]))
            let doc = try! DocSealer.seal(
                signer: self.a.keys, chain: self.a.client.verifiedChain()!, kind: .stats, version: put.expectVersion + 1, prevHash: nil,
                issuedAtEpochMs: self.now, plaintext: plain)
            self.relay.storeStatsBlock(device: sender, month: put.month, version: put.expectVersion + 1, doc: doc)
        }
        try settle(a, b)
        XCTAssertTrue(injected)
        XCTAssertEqual(2, relay.statsVersion(a.deviceId, "2026-11"), "食い違った後、開いて合わせて書き直していない")
        XCTAssertEqual(["a0", "a1"], a.listens!.ownEntries.map(\.id))
        XCTAssertEqual(["a0", "a1"], ids(b))
    }

    func testRateLimitedWaitsAndWritesAgainAfter61Seconds() throws {
        try setUpHousehold()
        relay.statsRateLimited = 1
        var puts = 0
        relay.onFromClient = { _, message in if case .statsPut = message { puts += 1 } }
        a.listens!.importEntries([entry("a1", nov)])
        try settle(a, b)
        XCTAssertEqual(1, puts)
        XCTAssertEqual(0, relay.statsVersion(a.deviceId, "2026-11"))
        // 60 秒たつ前は書き直さない
        now += 60_000
        try a.client.tick()
        try relay.run()
        XCTAssertEqual(1, puts, "待たずに書き直している")
        now += 2_000
        try a.client.tick()
        try relay.run()
        XCTAssertEqual(2, puts)
        XCTAssertEqual(1, relay.statsVersion(a.deviceId, "2026-11"))
        XCTAssertEqual(["a1"], ids(b))
    }

    func testAChangedStoreIdMakesTheDeviceForgetVersionsAndStartOver() throws {
        try setUpHousehold()
        a.listens!.importEntries([entry("a1", nov)])
        try settle(a, b)
        a.listens!.importEntries([entry("a2", nov + 1)])
        try settle(a, b)
        XCTAssertEqual(2, relay.statsVersion(a.deviceId, "2026-11"))
        // 中継の保存が作り直された
        var expects: [Int64] = []
        relay.onFromClient = { _, message in if case .statsPut(let put) = message { expects.append(put.expectVersion) } }
        relay.resetStoreKeepingChain()
        a.disconnect()
        a.connect()
        try relay.run()
        // 本人が受け入れるまでは、新しい保存へ書かない
        XCTAssertEqual([], expects)
        try a.client.acceptStoreReset()
        try relay.run()
        XCTAssertEqual([0], expects, "覚えていた版のまま書いている")
        XCTAssertEqual(1, relay.statsVersion(a.deviceId, "2026-11"))
        XCTAssertEqual(2, a.listens!.ownEntries.count)
    }

    func testDisabledSyncSendsAndReceivesNothing() throws {
        try setUpHousehold()
        a.syncListens = false
        var stats = 0
        relay.onFromClient = { id, message in
            switch message {
            case .statsGet, .statsPut: if id == self.a.deviceId { stats += 1 }
            default: break
            }
        }
        a.disconnect()
        a.connect()
        try relay.run()
        a.listens!.importEntries([entry("a1", nov)])
        try settle(a, b)
        XCTAssertEqual(0, stats)
        XCTAssertTrue(relay.statsBlocks.isEmpty)
    }

    func testAnOldRelayThatDoesNotKnowStatsLeavesTheLogAlone() throws {
        relay.supportsStats = false
        try setUpHousehold()
        a.listens!.importEntries([entry("a1", nov)])
        try settle(a, b)
        XCTAssertEqual(["a1"], ids(a))
        XCTAssertTrue(relay.statsBlocks.isEmpty)
    }

    func testBlocksArriveInSeveralRepliesAndEveryOneIsAdopted() throws {
        try setUpHousehold()
        b.disconnect()
        for m in 0..<5 { a.listens!.importEntries([entry("a\(m)", nov - Int64(m) * 40 * 86_400_000)]) }
        try settle(a)
        XCTAssertEqual(5, relay.statsBlocks.count)
        relay.statsPerReply = 2
        b.connect()
        try relay.run()
        XCTAssertEqual(5, ids(b).count)
    }
}

/// StatsSync 単体（偽の送り先で、中継の返事を手で差し込む）。見出し・本文の検証と、storeId の扱い。
final class StatsSyncUnitTests: XCTestCase {
    private let me = ConnectTestSupport.TestDevice()
    private let other = ConnectTestSupport.TestDevice()
    private var now: Int64 = 5_000_000
    private var sent: [RelayV2] = []
    private var storeId: String? = "store-1"
    private var db: ListenDb!
    private var dir: URL!
    private var chain: VerifiedChain!
    private var sync: StatsSync!

    override func setUpWithError() throws {
        dir = tempDir()
        db = ListenDb(directory: dir)
        let genesis = try MemberChain.genesis(signer: me, keys: me.keys)
        let added = try MemberChain.add(signer: me, chain: [genesis].verified(), target: other.keys)
        chain = try [genesis, added].verified()
        sync = StatsSync(
            signer: me, opener: me, send: { [unowned self] in
                self.sent.append($0)
                return true
            }, chain: { [unowned self] in self.chain }, storeId: { [unowned self] in self.storeId }, epochMs: { [unowned self] in self.now },
            newId: { UUID().uuidString.lowercased() }, storage: db, enabled: { true })
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: dir)
    }

    private func start() throws {
        sync.onConnected()
        try sync.onMessage(.stats(.init(blocks: [], done: true)))
    }

    private func block(by writer: ConnectTestSupport.TestDevice, key: String, version: Int64, body: StatsBody, headerVersion: Int64? = nil) throws -> StatsBlock {
        let doc = try DocSealer.seal(
            signer: writer, chain: chain, kind: .stats, version: headerVersion ?? version, prevHash: nil, issuedAtEpochMs: now, plaintext: ConnectJSON.encodeToUTF8(body))
        return StatsBlock(deviceId: writer.deviceId, month: key, version: version, doc: doc, receivedAtServerMs: now)
    }

    private func lastPut() -> RelayV2.StatsPut? {
        for message in sent.reversed() { if case .statsPut(let put) = message { return put } }
        return nil
    }

    func testBlocksWithAMismatchedHeaderOrBodyAreDropped() throws {
        try start()
        let e = entry("r1", nov, device: "guid-o")
        let good = try block(by: other, key: "2026-11", version: 1, body: StatsBody(month: "2026-11", entries: [e]))
        // 中継が月を入れ替えた（本文の month と食い違う）
        var swapped = good
        swapped.month = "2026-10"
        // 中継が版を進めて見せた（署名された見出しの版と違う）
        var inflated = good
        inflated.version = 5
        // 中継が書き手を入れ替えた
        var liar = good
        liar.deviceId = me.deviceId
        // 見出しの kind が違う（ライブラリの文書）
        let wrongKind = StatsBlock(
            deviceId: other.deviceId, month: "2026-11", version: 1,
            doc: try DocSealer.seal(
                signer: other, chain: chain, kind: .library, version: 1, prevHash: nil, issuedAtEpochMs: now,
                plaintext: ConnectJSON.encodeToUTF8(StatsBody(month: "2026-11", entries: [e]))),
            receivedAtServerMs: now)
        try sync.onMessage(.stats(.init(blocks: [swapped, inflated, liar, wrongKind], done: true)))
        XCTAssertEqual([], db.all.map(\.id))
        try sync.onMessage(.stats(.init(blocks: [good], done: true)))
        XCTAssertEqual(["r1"], db.all.map(\.id))
        XCTAssertEqual(0, db.count)
        // 同じ版か古い版は取り込み直さない
        let older = try block(by: other, key: "2026-11", version: 1, body: StatsBody(month: "2026-11", entries: []))
        try sync.onMessage(.stats(.init(blocks: [older], done: true)))
        XCTAssertEqual(["r1"], db.all.map(\.id))
        // 新しい版は塊ごと置き換える
        let newer = try block(by: other, key: "2026-11", version: 2, body: StatsBody(month: "2026-11", entries: []))
        try sync.onMessage(.stats(.init(blocks: [newer], done: true)))
        XCTAssertEqual([], db.all.map(\.id))
    }

    func testConflictOpensTheLatestMergesAndWritesAgainWithTheNextVersion() throws {
        try start()
        db.importEntries([entry("a1", nov)])
        sync.notifyChanged()
        now += StatsSync.debounceMs
        try sync.tick()
        let first = try XCTUnwrap(lastPut())
        XCTAssertEqual(0, first.expectVersion)
        let latest = try block(by: me, key: "2026-11", version: 1, body: StatsBody(month: "2026-11", entries: [entry("a0", nov - 1)]))
        try sync.onMessage(.statsConflict(.init(requestId: first.requestId, month: "2026-11", latest: latest)))
        let second = try XCTUnwrap(lastPut())
        XCTAssertNotEqual(first.requestId, second.requestId)
        XCTAssertEqual(1, second.expectVersion)
        guard case .ok(_, let plain, _) = DocSealer.open(second.doc, chain: chain, me: me) else { return XCTFail("開けない") }
        let body = try XCTUnwrap(ConnectJSON.decode(StatsBody.self, from: plain))
        XCTAssertEqual("2026-11", body.month)
        XCTAssertEqual(["a0", "a1"], body.entries.map(\.id))
        // 何度も食い違うなら、その塊は止める（書き込みが回り続けない）
        var requestId = second.requestId
        for _ in 0..<4 {
            try sync.onMessage(.statsConflict(.init(requestId: requestId, month: "2026-11", latest: nil)))
            guard let put = lastPut(), put.requestId != requestId else { break }
            requestId = put.requestId
        }
        let count = sent.count
        try sync.onMessage(.statsConflict(.init(requestId: requestId, month: "2026-11", latest: nil)))
        XCTAssertEqual(count, sent.count)
    }

    func testRateLimitedThenResumesAfter61SecondsAndOtherRefusalsStopTheBlock() throws {
        try start()
        db.importEntries([entry("a1", nov), entry("a2", oct)])
        sync.notifyChanged()
        now += StatsSync.debounceMs
        try sync.tick()
        let first = try XCTUnwrap(lastPut())
        XCTAssertEqual("2026-10", first.month, "月の古い順に書く")
        try sync.onMessage(.error(.init(code: "rate_limited", requestId: first.requestId)))
        let putsBefore = sent.count
        now += 60_000
        try sync.tick()
        XCTAssertEqual(putsBefore, sent.count)
        now += 1_001
        try sync.tick()
        let again = try XCTUnwrap(lastPut())
        XCTAssertEqual("2026-10", again.month)
        XCTAssertNotEqual(first.requestId, again.requestId)
        // 大きすぎる・容量超えは、その塊を止めて次の塊へ進む（書き直しを回し続けない）
        try sync.onMessage(.error(.init(code: "too_large", requestId: again.requestId)))
        let next = try XCTUnwrap(lastPut())
        XCTAssertEqual("2026-11", next.month)
        XCTAssertEqual("too_large", sync.lastProblem)
        try sync.onMessage(.error(.init(code: "quota", requestId: next.requestId)))
        let finished = sent.count
        try sync.onMessage(.statsOk(.init(requestId: "other", month: "2026-10", version: 1)))
        XCTAssertEqual(finished, sent.count)
    }

    func testAnotherStoreIdForgetsVersionsAndStartsFromZero() throws {
        try start()
        db.importEntries([entry("a1", nov)])
        sync.notifyChanged()
        now += StatsSync.debounceMs
        try sync.tick()
        let put = try XCTUnwrap(lastPut())
        try sync.onMessage(.statsOk(.init(requestId: put.requestId, month: put.month, version: 7)))
        XCTAssertEqual(7, db.syncRows().first?.version)
        // 同じ保存へつなぎ直すと、覚えた版を渡す
        sent.removeAll()
        sync.onConnected()
        guard case .statsGet(let same)? = sent.first else { return XCTFail("stats_get が無い") }
        XCTAssertEqual(["\(me.deviceId)/2026-11"], same.have.map(\.0))
        XCTAssertEqual([7], same.have.map(\.1))
        // 保存が作り直されたら忘れる
        storeId = "store-2"
        sent.removeAll()
        sync.onConnected()
        guard case .statsGet(let fresh)? = sent.first else { return XCTFail("stats_get が無い") }
        XCTAssertEqual(0, fresh.have.count)
        XCTAssertEqual([], db.syncRows().map(\.version))
        try sync.onMessage(.stats(.init(blocks: [], done: true)))
        XCTAssertEqual(0, lastPut()?.expectVersion)
    }

    func testChunkSplitsAMonthIntoBlocksOfAboutHalfAMegabyte() {
        let long = String(repeating: "あ", count: 3_000)
        let entries = (0..<400).map { entry("e\($0)", nov + Int64($0), title: long) }
        let chunks = StatsSync.chunk(entries)
        XCTAssertGreaterThan(chunks.count, 1)
        XCTAssertEqual(entries.map(\.id), chunks.flatMap { $0 }.map(\.id))
        for chunk in chunks {
            XCTAssertLessThanOrEqual(ConnectJSON.encodeToUTF8(StatsBody(month: "2026-11", entries: chunk)).count, DocSealer.maxPlaintext)
        }
    }
}
