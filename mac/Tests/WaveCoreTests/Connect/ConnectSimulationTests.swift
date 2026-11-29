import Foundation
import XCTest

@testable import WaveCore

/// 端末なしの多端末テスト（Kotlin の ConnectSimulationTest の主要な筋）。偽の中継と ConnectClient を、決まった順の配送でつなぐ。
final class ConnectSimulationTests: XCTestCase {
    private var now: Int64 = 1_000_000
    private var relay: FakeRelay!
    private var a: SimDevice!
    private var b: SimDevice!
    private let snapshot = HandoffCodec.encode(InteropTests.sampleSnapshot())

    override func setUp() {
        relay = FakeRelay(nowMs: { [unowned self] in self.now })
        a = SimDevice("A", relay: { [unowned self] in self.relay }, clock: { [unowned self] in self.now })
        b = SimDevice("B", relay: { [unowned self] in self.relay }, clock: { [unowned self] in self.now })
    }

    private func joined(_ device: SimDevice) -> Bool { device.events.contains(.joined) }

    /// A がグループを作り、B がペアリング（拡張で鍵の記述と床を渡す）で加わる。
    private func setUpHousehold() throws {
        a.client.beginCreateHousehold()
        a.connect()
        try relay.run()
        XCTAssertTrue(relay.fromClient(a.deviceId, .householdCreate(.init(genesis: try MemberChain.genesis(signer: a.keys, keys: a.memberKeys)))))
        try relay.run()
        XCTAssertTrue(joined(a))
        XCTAssertNotNil(a.client.householdId)

        let responder = Pairing.Responder(
            identity: a.keys, deviceName: "A", accountId: "account-1", nowMs: { [unowned self] in self.now },
            confirmExtension: ConnectJSON.encode(try XCTUnwrap(a.client.currentJoinInfo())))
        let initiator = try Pairing.Initiator(
            offer: try XCTUnwrap(Pairing.decodeOffer(Pairing.encodeOffer(responder.offer))), identity: b.keys, deviceName: "B", accountId: "account-1",
            helloExtension: ConnectJSON.encode(b.memberKeys))
        let confirm = try responder.onHello(try initiator.hello()).get()
        let confirmed = try initiator.onConfirm(confirm).get()
        let onA = try responder.onCodeEntered(confirmed.code).get()
        // A: B をグループに加える
        let memberKeys = try XCTUnwrap(ConnectJSON.decode(MemberKeys.self, from: try XCTUnwrap(onA.peerExtension)))
        XCTAssertTrue(
            relay.fromClient(
                a.deviceId, .chainAppend(.init(record: try MemberChain.add(signer: a.keys, chain: try XCTUnwrap(a.client.verifiedChain()), target: memberKeys)))))
        try relay.run()
        // B: Confirm の床で加入を待ち、つなぐ
        b.client.expectJoin(
            try XCTUnwrap(ConnectJSON.decode(ConnectClient.JoinInfo.self, from: try XCTUnwrap(confirmed.pair.peerExtension))), inviterDeviceId: a.deviceId)
        b.connect()
        try relay.run()
        XCTAssertTrue(joined(b))
        XCTAssertEqual(a.client.householdId, b.client.householdId)
        XCTAssertEqual(2, a.client.members.count)
    }

    private func advance(_ ms: Int64) throws {
        now += ms
        relay.tick()
        try a.client.tick()
        try b.client.tick()
        try relay.run()
    }

    func testCreateJoinPlayTakeOverAndStop() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot, item: "00000000-0000-4000-8000-000000000001", position: 42_000)
        try relay.run()
        XCTAssertTrue(a.playing)
        XCTAssertTrue(a.client.isWriter)
        XCTAssertTrue(
            b.events.contains {
                if case .remoteChanged(let writer, let cursor, let matches) = $0 { return writer == a.deviceId && cursor.playing && matches }
                return false
            })
        XCTAssertEqual(a.deviceId, b.client.activeDeviceId)
        XCTAssertTrue(b.client.remotePlayingNow())
        // 表示用: B は A のキューを開ける
        let latest = try XCTUnwrap(b.client.latestQueueBody())
        XCTAssertEqual(a.deviceId, latest.writer)
        guard case .ok = HandoffCodec.decode(latest.queue.snapshot, expectedHandoffId: InteropTests.sampleSnapshot().handoffId) else {
            return XCTFail("キューが読めない")
        }
        XCTAssertEqual("00000000-0000-4000-8000-000000000001", b.client.latestCursorBody()?.cursor.currentItemId)

        // 少し進めてから B が引き取る
        a.positionMs = 50_000
        try a.pushCursor()
        try relay.run()
        XCTAssertTrue(try b.client.requestTransfer())
        try relay.run()
        XCTAssertFalse(a.playing, "引き取られた A が止まっていない")
        XCTAssertTrue(a.stoppedBy(b))
        XCTAssertTrue(b.playing)
        XCTAssertEqual(snapshot, b.queue)
        XCTAssertEqual("00000000-0000-4000-8000-000000000001", b.currentItemId)
        XCTAssertEqual(50_000, b.positionMs)
        XCTAssertTrue(b.events.contains(.transferCompleted(from: a.deviceId)))
        XCTAssertEqual(b.deviceId, a.client.activeDeviceId)
        XCTAssertTrue(b.client.isWriter)
        XCTAssertFalse(a.client.isWriter)

        // A でまた始めると B が止まる
        try a.startPlaying(snapshot)
        try relay.run()
        XCTAssertTrue(a.playing)
        XCTAssertFalse(b.playing)
        XCTAssertTrue(b.stoppedBy(a))
        XCTAssertEqual(a.deviceId, relay.activeDeviceId)
    }

    func testTakeOverFromAnOfflineDeviceUsesTheLastStateAfterThreeSeconds() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot, position: 10_000)
        try relay.run()
        // A が通信を失う（鳴り続けている）
        a.disconnect()
        now += 20_000
        XCTAssertTrue(try b.client.requestTransfer())
        try relay.run()
        XCTAssertFalse(b.playing)
        try advance(ConnectClient.transferWaitMs)
        XCTAssertTrue(b.playing)
        // 最後の状態は再生中だったので、サーバーの時計で経過を足す
        XCTAssertTrue(b.positionMs >= 10_000 + 20_000, "位置を外挿していない: \(b.positionMs)")
        XCTAssertEqual(b.deviceId, relay.activeDeviceId)
        // A がつながり直すと、B のカーソルを見て止まる
        XCTAssertTrue(a.playing)
        a.connect()
        try relay.run()
        XCTAssertFalse(a.playing, "つながり直した A が止まっていない")
        XCTAssertTrue(a.stoppedBy(b))
        XCTAssertTrue(b.playing)
    }

    func testConcurrentStartsLeaveOnlyTheLaterClaimPlaying() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot)
        try relay.run()
        try a.startPlaying(snapshot + " ")
        try b.startPlaying(snapshot)
        try relay.run()
        XCTAssertTrue(b.playing, "claim が後に届いた B が止まった")
        XCTAssertFalse(a.playing)
        XCTAssertTrue(b.client.isWriter)
        XCTAssertFalse(a.client.isWriter)
    }

    func testAnotherAccountCannotStopTheHousehold() throws {
        try setUpHousehold()
        b.tag = "tag-account-2"
        try a.startPlaying(snapshot)
        try relay.run()
        try b.startPlaying(snapshot)
        try relay.run()
        XCTAssertFalse(b.client.isWriter)
        XCTAssertTrue(a.playing, "別のアカウントの端末の再生で止まった")
        XCTAssertTrue(
            b.events.contains {
                if case .remoteChanged(let writer, _, let matches) = $0 { return writer == a.deviceId && !matches }
                return false
            })
        XCTAssertFalse(try b.client.requestTransfer())
    }

    func testRestartFromPersistedJsonKeepsTheHousehold() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot, position: 5_000)
        try relay.run()
        // B のプロセスが落ちて、保存（JSON）から起き直す
        b.disconnect()
        try relay.run()
        b.restart()
        XCTAssertEqual(a.client.householdId, b.client.householdId)
        b.connect()
        try relay.run()
        XCTAssertTrue(b.client.stateSettled)
        XCTAssertFalse(
            b.events.contains {
                switch $0 {
                case .storeReset, .chainForked, .chainInvalid: return true
                default: return false
                }
            })
        XCTAssertTrue(try b.client.requestTransfer())
        try relay.run()
        XCTAssertTrue(b.playing)
        XCTAssertFalse(a.playing)
    }

    func testDeviceThatWasNotExpectingAHouseholdRejectsIt() throws {
        try setUpHousehold()
        // 加入もグループを作るのも待っていない端末は、中継が見せたグループを信じない
        let stranger = SimDevice("C", relay: { [unowned self] in self.relay }, clock: { [unowned self] in self.now })
        stranger.connect()
        try relay.run()
        XCTAssertNil(stranger.client.householdId)
        XCTAssertTrue(stranger.events.contains(.chainInvalid(reason: "unexpected_household")))
    }

    func testRemoteControlReachesThePlayingDeviceOnce() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot)
        try relay.run()
        XCTAssertTrue(try b.client.sendControl(.pause))
        try relay.run()
        XCTAssertFalse(a.playing, "遠隔の一時停止に従っていない")
        XCTAssertTrue(a.client.isWriter, "一時停止しても書き手のまま")
        try a.pushCursor()
        try relay.run()
        XCTAssertTrue(try b.client.sendControl(.seek, positionMs: 90_000))
        try relay.run()
        XCTAssertEqual(90_000, a.positionMs)
        XCTAssertEqual(2, a.controls.count)
        XCTAssertFalse(try a.client.sendControl(.play))
        XCTAssertNotNil(b.client.remoteNowPosition())
    }

    private func queueItem(_ id: String) -> HandoffItem {
        HandoffItem(
            itemId: id, videoId: "video-\(id)", title: String(repeating: "とても長い曲の名前 ", count: 8) + id,
            artists: [HandoffRef(name: "アーティスト", browseId: "UC\(id)")], album: HandoffRef(name: "アルバム", browseId: "MPRE\(id)"),
            durationSeconds: 200, thumbnailUrl: "https://lh3.googleusercontent.com/" + String(repeating: "x", count: 120), origin: .userAdded)
    }

    func testQueueAddFromAnotherDeviceReachesThePlayingDevice() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot)
        try relay.run()
        XCTAssertTrue(try b.client.sendQueueAdd([queueItem("q1")], next: false))
        try relay.run()
        XCTAssertEqual(1, a.queueAdds.count)
        XCTAssertEqual(["q1"], a.queueAdds.first?.ids)
        XCTAssertEqual(false, a.queueAdds.first?.next)
        XCTAssertNil(a.queueAdds.first?.after)
        // 鳴らしている A 自身は送らない
        XCTAssertFalse(try a.client.sendQueueAdd([queueItem("q2")], next: true))
    }

    func testManySongsAreSplitAndChainedInOrder() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot)
        try relay.run()
        let songs = (1...30).map { queueItem("s\($0)") }
        XCTAssertTrue(try b.client.sendQueueAdd(songs, next: true))
        try relay.run()
        XCTAssertGreaterThan(a.queueAdds.count, 1, "1件の命令に収まらない曲数なのに分けていない")
        XCTAssertEqual(songs.map(\.itemId), a.queueAdds.flatMap(\.ids))
        XCTAssertNil(a.queueAdds.first?.after)
        for (prev, next) in zip(a.queueAdds, a.queueAdds.dropFirst()) { XCTAssertEqual(prev.ids.last, next.after) }
        XCTAssertTrue(a.queueAdds.allSatisfy(\.next))
    }

    func testVolumeIsSharedAndCanBeChangedFromAnotherDevice() throws {
        try setUpHousehold()
        a.volumePercent = 40
        try a.startPlaying(snapshot)
        try relay.run()
        XCTAssertEqual(40, b.client.remoteNowPosition()?.cursor.volumePercent)
        XCTAssertTrue(try b.client.sendVolume(75))
        try relay.run()
        XCTAssertEqual(75, a.volumePercent)
        try a.pushCursor()
        try relay.run()
        XCTAssertEqual(75, b.client.remoteNowPosition()?.cursor.volumePercent)
        XCTAssertTrue(try b.client.sendVolume(150))
        try relay.run()
        XCTAssertEqual(100, a.volumePercent)
        XCTAssertFalse(try a.client.sendVolume(10))
    }

    func testShuffleAndRepeatCanBeChangedFromAnotherDevice() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot)
        try relay.run()
        XCTAssertEqual(false, b.client.remoteNowPosition()?.cursor.shuffle)
        XCTAssertTrue(try b.client.sendShuffle(true))
        XCTAssertTrue(try b.client.sendRepeat(.one))
        try relay.run()
        XCTAssertEqual(true, a.shuffle)
        XCTAssertEqual(.one, a.repeatMode)
        try a.pushCursor()
        try relay.run()
        XCTAssertEqual(true, b.client.remoteNowPosition()?.cursor.shuffle)
        XCTAssertEqual(.one, b.client.remoteNowPosition()?.cursor.repeat)
        XCTAssertFalse(try a.client.sendShuffle(false))
    }

    func testShuffleAndRepeatAreNotSentToAnOlderDevice() throws {
        try setUpHousehold()
        a.shuffle = nil
        try a.startPlaying(snapshot)
        try relay.run()
        XCTAssertNil(b.client.remoteNowPosition()?.cursor.shuffle)
        XCTAssertFalse(try b.client.sendShuffle(true))
        XCTAssertFalse(try b.client.sendRepeat(.all))
    }

    func testShuffleAndRepeatJSONMatchesKotlin() throws {
        // Kotlin の ModeControlJsonTest と同じ文字列
        let shuffle = #"{"type":"control","commandId":"c1","from":"dev-b","to":"dev-a","action":"shuffle","positionMs":null,"basedOnVersion":7,"accountTag":"tag","onItemId":null,"volumePercent":null,"shuffle":true,"repeat":null}"#
        let repeatJSON = #"{"type":"control","commandId":"c2","from":"dev-b","to":"dev-a","action":"repeat","positionMs":null,"basedOnVersion":7,"accountTag":"tag","onItemId":null,"volumePercent":null,"shuffle":null,"repeat":"one"}"#
        guard case .control(let s)? = ConnectJSON.decode(CommandBody.self, from: shuffle) else { return XCTFail("読めない") }
        XCTAssertEqual(.shuffle, s.action)
        XCTAssertEqual(true, s.shuffle)
        guard case .control(let r)? = ConnectJSON.decode(CommandBody.self, from: repeatJSON) else { return XCTFail("読めない") }
        XCTAssertEqual(.repeat, r.action)
        XCTAssertEqual(.one, r.repeat)
        // Swift が書く形も Kotlin と同じ
        XCTAssertEqual(shuffle, ConnectJSON.encode(CommandBody.control(s)))
        XCTAssertEqual(repeatJSON, ConnectJSON.encode(CommandBody.control(r)))
    }

    func testVolumeJSONMatchesKotlin() throws {
        let kotlin = #"{"type":"control","commandId":"c1","from":"dev-b","to":"dev-a","action":"volume","positionMs":null,"basedOnVersion":7,"accountTag":"tag","onItemId":null,"volumePercent":35}"#
        guard case .control(let control)? = ConnectJSON.decode(CommandBody.self, from: kotlin) else { return XCTFail("読めない") }
        XCTAssertEqual(.volume, control.action)
        XCTAssertEqual(35, control.volumePercent)
    }

    func testQueueAddJSONMatchesKotlin() throws {
        // Android 版（kotlinx.serialization）が書く形
        let kotlin = #"{"type":"queue_add","commandId":"c1","from":"dev-b","to":"dev-a","items":[{"itemId":"i1","videoId":"v1","title":"曲","artists":[{"name":"人","browseId":"UC1"}],"album":null,"durationSeconds":200,"thumbnailUrl":null,"origin":"user"}],"next":true,"afterItemId":null,"basedOnVersion":7,"accountTag":"tag"}"#
        guard case .queueAdd(let add)? = ConnectJSON.decode(CommandBody.self, from: kotlin) else { return XCTFail("読めない") }
        XCTAssertEqual(["i1"], add.items.map(\.itemId))
        XCTAssertEqual(.userAdded, add.items.first?.origin)
        XCTAssertTrue(add.next)
        XCTAssertNil(add.afterItemId)
        XCTAssertEqual(7, add.basedOnVersion)
        // 書き戻しても同じ値で読める
        XCTAssertEqual(CommandBody.queueAdd(add), ConnectJSON.decode(CommandBody.self, from: ConnectJSON.encode(CommandBody.queueAdd(add))))
    }

    func testQueueEditFromAnotherDeviceReachesThePlayingDevice() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot)
        try relay.run()
        // 鳴っていない B のキューの画面で並べ替え・外す: 鳴らしている A が従う
        XCTAssertTrue(try b.client.sendQueueMove("q2", afterItemId: "q5"))
        XCTAssertTrue(try b.client.sendQueueMove("q3", afterItemId: nil))
        XCTAssertTrue(try b.client.sendQueueRemove(["q4", "q6"]))
        XCTAssertTrue(try b.client.sendQueueClearFlow("q1"))
        try relay.run()
        XCTAssertEqual(["q2", "q3"], a.queueMoves.map(\.itemId))
        XCTAssertEqual(["q5", nil], a.queueMoves.map(\.after))
        XCTAssertEqual([["q4", "q6"]], a.queueRemoves)
        XCTAssertEqual(["q1"], a.queueClearFlows)
        // 鳴らしている A 自身は送らない
        XCTAssertFalse(try a.client.sendQueueRemove(["q1"]))
    }

    func testQueueEditFromAnotherAccountOrReplayedIsIgnored() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot)
        try relay.run()
        b.tag = "tag-account-2"
        XCTAssertFalse(try b.client.sendQueueRemove(["q1"]))
        b.tag = "tag-account-1"
        var captured: RelayV2?
        relay.onFromClient = { [b] from, message in
            if from == b!.deviceId, case .control = message { captured = message }
        }
        XCTAssertTrue(try b.client.sendQueueRemove(["q1"]))
        try relay.run()
        XCTAssertEqual(1, a.queueRemoves.count)
        relay.inject(a.deviceId, try XCTUnwrap(captured))
        try relay.run()
        XCTAssertEqual(1, a.queueRemoves.count, "再送された外すに二度従った")
    }

    func testQueueEditJSONMatchesKotlin() throws {
        // Android 版（kotlinx.serialization）が書く形
        let kotlin = #"{"type":"queue_edit","commandId":"c1","from":"dev-b","to":"dev-a","op":"move","itemIds":["i2"],"afterItemId":"i5","basedOnVersion":7,"accountTag":"tag"}"#
        guard case .queueEdit(let edit)? = ConnectJSON.decode(CommandBody.self, from: kotlin) else { return XCTFail("読めない") }
        XCTAssertEqual(CommandBody.QueueEdit.move, edit.op)
        XCTAssertEqual(["i2"], edit.itemIds)
        XCTAssertEqual("i5", edit.afterItemId)
        XCTAssertEqual(7, edit.basedOnVersion)
        // afterItemId を省いた形（remove）も読める
        let removal = #"{"type":"queue_edit","commandId":"c2","from":"dev-b","to":"dev-a","op":"remove","itemIds":["i3","i4"],"basedOnVersion":7,"accountTag":"tag"}"#
        guard case .queueEdit(let remove)? = ConnectJSON.decode(CommandBody.self, from: removal) else { return XCTFail("読めない") }
        XCTAssertEqual(["i3", "i4"], remove.itemIds)
        XCTAssertNil(remove.afterItemId)
        // 書き戻しても同じ値で読める
        XCTAssertEqual(CommandBody.queueEdit(edit), ConnectJSON.decode(CommandBody.self, from: ConnectJSON.encode(CommandBody.queueEdit(edit))))
    }

    func testNextThatArrivesAfterTheSongAlreadyChangedIsIgnored() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot)
        try relay.run()
        // 曲の終わりぎわに「次へ」を押した。届く前に、鳴らしている端末は自分で次の曲へ進んだ
        XCTAssertTrue(try b.client.sendControl(.next))
        a.currentItemId = "item-1"
        try a.pushCursor()
        try relay.run()
        XCTAssertTrue(a.controls.isEmpty)
        // 今の曲を見て押した「次へ」には従う
        XCTAssertTrue(try b.client.sendControl(.next))
        try relay.run()
        XCTAssertEqual(1, a.controls.count)
    }

    func testRemoteControlFromAnotherAccountOrReplayedIsIgnored() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot)
        try relay.run()
        b.tag = "tag-account-2"
        XCTAssertFalse(try b.client.sendControl(.pause))
        b.tag = "tag-account-1"
        var captured: RelayV2?
        relay.onFromClient = { [b] from, message in
            if from == b!.deviceId, case .control = message { captured = message }
        }
        XCTAssertTrue(try b.client.sendControl(.pause))
        try relay.run()
        XCTAssertEqual(1, a.controls.count)
        relay.inject(a.deviceId, try XCTUnwrap(captured))
        try relay.run()
        XCTAssertEqual(1, a.controls.count)
    }

    func testRemoteControlHeldBackForMoreThanFiveMinutesIsIgnored() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot)
        try relay.run()
        var held: RelayV2?
        relay.onFromClient = { [b] from, message in
            if from == b!.deviceId, case .control = message { held = message }
        }
        a.playing = false
        try a.pushCursor()
        try relay.run()
        XCTAssertTrue(try b.client.sendControl(.play))
        // 中継が届けるのを6分遅らせる（送った分も差し込んだ分も、届くのは6分後）
        now += 6 * 60 * 1000
        relay.inject(a.deviceId, try XCTUnwrap(held))
        try relay.run()
        XCTAssertTrue(a.controls.isEmpty)
        XCTAssertFalse(a.playing)
    }

    func testChoosingAnotherDeviceMovesPlaybackThere() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot)
        try relay.run()
        XCTAssertTrue(try a.client.requestRemoteTransfer(b.deviceId))
        try relay.run()
        XCTAssertTrue(b.playing, "選んだ B で鳴っていない")
        XCTAssertFalse(a.playing)
        XCTAssertTrue(b.client.isWriter)
    }

    func testChoosingASongWhileAnotherDevicePlaysPlaysItThere() throws {
        try setUpHousehold()
        try a.startPlaying(snapshot)
        try relay.run()
        var moved = InteropTests.sampleSnapshot()
        moved.currentItemId = moved.items[moved.items.count - 1].itemId
        let other = HandoffCodec.encode(moved)
        b.queue = other
        b.currentItemId = moved.currentItemId
        b.positionMs = 0
        try b.client.setLocalQueue(other)
        try b.pushCursor()
        XCTAssertTrue(try b.client.playOn(a.deviceId))
        try relay.run()
        XCTAssertTrue(a.playing, "A で鳴っていない")
        XCTAssertEqual(other, a.queue)
        XCTAssertFalse(b.playing)
        XCTAssertTrue(a.client.isWriter)
    }

    func testDeviceNamesReachTheWholeHousehold() throws {
        try setUpHousehold()
        XCTAssertTrue(try b.client.sendProfile("Bee"))
        try relay.run()
        XCTAssertTrue(a.events.contains(.profile(deviceId: b.deviceId, name: "Bee", kind: nil)))
    }
}
