import Foundation

// MARK: 塊の本文（Windows 版の StatsBody・ListenEntry と同じ JSON）

extension ListenEntry: ConnectCodable {
    public func toJSON() -> JSON {
        .obj([
            "id": .string(id), "deviceId": .string(deviceId), "videoId": .string(videoId), "title": .string(title), "artist": .string(artist),
            "album": JSON(album), "durationSeconds": JSON(durationSeconds), "playedAtMs": JSON(playedAtMs), "listenedSeconds": JSON(listenedSeconds),
            "source": .string(source),
        ])
    }

    public static func fromJSON(_ json: JSON) throws -> ListenEntry {
        let r = try FieldReader(json)
        return ListenEntry(
            id: try r.string("id"), deviceId: try r.string("deviceId"), videoId: try r.string("videoId"), title: try r.string("title"),
            artist: try r.string("artist"), album: try r.optString("album"), durationSeconds: try r.optInt("durationSeconds"),
            playedAtMs: try r.long("playedAtMs"), listenedSeconds: try r.int("listenedSeconds"), source: try r.string("source"))
    }
}

/// 塊の本文（暗号化する側）。month は塊のキー（`YYYY-MM[.N]`）と同じでなければ取り込まない。
public struct StatsBody: Equatable, Sendable, ConnectCodable {
    public var v: Int
    public var month: String
    public var entries: [ListenEntry]

    public init(v: Int = 1, month: String, entries: [ListenEntry]) {
        self.v = v
        self.month = month
        self.entries = entries
    }

    public func toJSON() -> JSON { .obj(["v": JSON(v), "month": .string(month), "entries": JSON(items: entries)]) }

    public static func fromJSON(_ json: JSON) throws -> StatsBody {
        let r = try FieldReader(json)
        return StatsBody(v: try r.int("v", default: 1), month: try r.string("month"), entries: try r.array("entries", ListenEntry.self))
    }
}

// MARK: 同期（Windows 版の StatsSync と同じ動き）

/// 聴取ログを、中継のグループの端末の間で合わせる（ADR-0018、設計は docs/relay-sqlite-stats-design.md）。
/// 自分の記録を月ごとの塊にして、自分の塊にだけ版の CAS で書く。ほかの端末の塊は、開いて塊ごと置き換える。
/// 書き込みは 1 本ずつ。呼ぶ側は ConnectClient と同じ 1 本の流れから呼ぶ（スレッドをまたがない）。
public final class StatsSync {
    /// 1 つの塊の本文の目安の大きさ（バイト）。超える月は `YYYY-MM.N` に分ける（平文の上限は 1MB）。
    public static let chunkBytes = 500_000
    /// 記録してから書くまで待つ（まとめ書き）。
    public static let debounceMs: Int64 = 30_000
    /// 回数の上限（rate_limited）の後、書き直すまで待つ。
    public static let rateLimitedWaitMs: Int64 = 61_000

    private let signer: DeviceSigner
    private let opener: KxOpener
    private let send: (RelayV2) -> Bool
    private let chain: () -> VerifiedChain?
    private let storeId: () -> String?
    private let epochMs: () -> Int64
    private let newId: () -> String
    private let storage: StatsStorage
    private let enabled: () -> Bool
    private let onRemote: () -> Void
    private let me: String

    private var versions: [String: Int64] = [:]
    private var pendingMonths = Set<String>()
    private var queue: [String: (plain: Data, hash: String)] = [:]
    private var blocked = Set<String>()
    private var conflicts: [String: Int] = [:]
    private var deferred: [StatsBlock] = []
    private var synced = false
    private var fullScan = false
    private var inflight: String?
    private var inflightKey: String?
    private var inflightHash: String?
    private var inflightPlain: Data?
    private var dueAt: Int64?
    private var retryAt: Int64 = 0

    /// 直近に断られた・開けなかった理由（記録用。値は含めない）。
    public private(set) var lastProblem: String?

    public init(
        signer: DeviceSigner, opener: KxOpener, send: @escaping (RelayV2) -> Bool, chain: @escaping () -> VerifiedChain?,
        storeId: @escaping () -> String?, epochMs: @escaping () -> Int64, newId: @escaping () -> String, storage: StatsStorage,
        enabled: @escaping () -> Bool, onRemote: @escaping () -> Void = {}
    ) {
        self.signer = signer
        self.opener = opener
        self.send = send
        self.chain = chain
        self.storeId = storeId
        self.epochMs = epochMs
        self.newId = newId
        self.storage = storage
        self.enabled = enabled
        self.onRemote = onRemote
        me = signer.deviceId
    }

    /// 返事を待っている書き込みの requestId か。
    public func ownsRequest(_ requestId: String?) -> Bool { requestId != nil && requestId == inflight }

    private func haveList() -> [(String, Int64)] { versions.sorted { ordinalLess($0.key, $1.key) }.map { ($0.key, $0.value) } }

    /// つながった（welcome の後）。持っている版を伝えて、違う塊だけ頼む。
    public func onConnected() {
        synced = false
        inflight = nil
        guard enabled(), let sid = storeId() else { return }
        versions.removeAll()
        var rows = storage.syncRows()
        // 中継の保存が作り直された（storeId が違う）: 覚えていた版を捨てる（覚えた版のまま書くと食い違いが回り続ける）
        if rows.contains(where: { $0.storeId != nil && $0.storeId != sid }) {
            storage.forgetSync()
            rows = []
        }
        for r in rows { versions["\(r.blockDevice)/\(r.blockKey)"] = r.version }
        blocked.removeAll()
        conflicts.removeAll()
        queue.removeAll()
        fullScan = true
        _ = send(.statsGet(.init(have: haveList())))
    }

    public func onDisconnected() {
        synced = false
        inflight = nil
    }

    /// 一覧が新しくなった（端末の追加・取り外し）。開けずにいた塊を開き直し、自分の塊を包み直す。
    public func onChainUpdated() throws {
        let waiting = deferred
        deferred.removeAll()
        for block in waiting { adopt(block) }
        fullScan = true
        queue.removeAll()
        try flush()
    }

    /// 手元の記録が変わった。しばらくまとめてから書く。
    public func notifyChanged() { dueAt = epochMs() + StatsSync.debounceMs }

    /// 時間待ちの処理（まとめ書き・断られた後の再開）。定期的に呼ぶ。
    public func tick() throws {
        let now = epochMs()
        if let due = dueAt, now >= due {
            dueAt = nil
            try flush()
        } else if retryAt != 0 && now >= retryAt {
            retryAt = 0
            try flush()
        }
    }

    public func onMessage(_ message: RelayV2) throws {
        switch message {
        case .stats(let stats):
            for block in stats.blocks { adopt(block) }
            if !synced && stats.done {
                if stats.more {
                    _ = send(.statsGet(.init(have: haveList())))
                } else {
                    synced = true
                    try flush()
                }
            }
        case .statsOk(let ok):
            guard ok.requestId == inflight, let key = inflightKey else { return }
            versions["\(me)/\(key)"] = ok.version
            storage.setSync(
                StatsSyncRow(blockDevice: me, blockKey: key, version: ok.version, contentHash: inflightHash, storeId: storeId(), membersHash: membersHash()))
            clear()
            try flush()
        case .statsConflict(let conflict):
            guard conflict.requestId == inflight, let key = inflightKey else { return }
            clear()
            conflicts[key, default: 0] += 1
            if conflicts[key]! > 3 {
                blocked.insert(key)
            } else if let latest = conflict.latest {
                adopt(latest)
            } else {
                versions["\(me)/\(key)"] = 0
            }
            try flush()
        case .error(let error):
            guard error.requestId == inflight, let key = inflightKey else { return }
            lastProblem = error.code
            // 回数の上限は待ってやり直す。それ以外（大きすぎる・容量・形）は、この接続では書き直さない
            if error.code == "rate_limited" {
                retryAt = epochMs() + StatsSync.rateLimitedWaitMs
                if let plain = inflightPlain, let hash = inflightHash { queue[key] = (plain, hash) }
            } else {
                blocked.insert(key)
            }
            clear()
            try flush()
        default:
            break
        }
    }

    private func clear() {
        inflight = nil
        inflightKey = nil
        inflightHash = nil
        inflightPlain = nil
    }

    private func membersHash() -> String {
        let keys = (chain()?.members.keys.map { $0 } ?? []).sorted(by: ordinalLess)
        return hash(Data(keys.joined(separator: ",").utf8))
    }

    private func hash(_ bytes: Data) -> String { B64.encode(WaveCrypto.sha256(bytes)) }

    /// 中継の塊を開いて取り込む。古い版・開けない・見出しや本文が合わないものは捨てる。
    private func adopt(_ block: StatsBlock) {
        let key = "\(block.deviceId)/\(block.month)"
        if let known = versions[key], block.version <= known { return }
        guard let current = chain() else {
            deferred.append(block)
            lastProblem = "no_chain"
            return
        }
        let header: DocHeader
        let plaintext: Data
        switch DocSealer.open(block.doc, chain: current, me: opener) {
        case .ok(let h, let p, _):
            header = h
            plaintext = p
        case .needChain:
            deferred.append(block)
            lastProblem = "need_chain"
            return
        case .fork:
            lastProblem = "fork"
            return
        case .rejected(let reason):
            lastProblem = reason
            return
        }
        // 中継が付ける deviceId・month・version は署名されていないので、署名された見出しと本文で確かめる
        if header.kind != .stats || header.writerId != block.deviceId || header.version != block.version {
            lastProblem = "header"
            return
        }
        guard let body = ConnectJSON.decode(StatsBody.self, from: plaintext), body.v == 1, body.month == block.month else {
            lastProblem = "body"
            return
        }
        let entries = body.entries.filter { !$0.id.isEmpty }
        let sid = storeId()
        versions[key] = block.version
        if block.deviceId == me {
            // 自分の塊が中継にあった（端末のデータを失った後・別の書き手に追い越された）: 手元に無い記録を足してから、合わせて書き直す
            storage.mergeOwn(entries)
            storage.setSync(StatsSyncRow(blockDevice: me, blockKey: block.month, version: block.version, contentHash: hash(plaintext), storeId: sid, membersHash: nil))
            fullScan = true
            queue.removeAll()
        } else {
            storage.replaceRemote(blockDevice: block.deviceId, blockKey: block.month, entries: entries)
            storage.setSync(StatsSyncRow(blockDevice: block.deviceId, blockKey: block.month, version: block.version, contentHash: nil, storeId: sid, membersHash: nil))
        }
        onRemote()
    }

    private static func monthOfKey(_ key: String) -> String { key.firstIndex(of: ".").map { String(key[..<$0]) } ?? key }

    private static func keyOf(_ month: String, _ part: Int) -> String { part == 0 ? month : "\(month).\(part)" }

    /// 1 つの月の記録を、本文が大きくなりすぎない塊に分ける。
    public static func chunk(_ entries: [ListenEntry]) -> [[ListenEntry]] {
        var chunks: [[ListenEntry]] = []
        var current: [ListenEntry] = []
        var bytes = 0
        for e in entries {
            let size = 160 + 3 * (e.id.utf16.count + e.videoId.utf16.count + e.title.utf16.count + e.artist.utf16.count + (e.album?.utf16.count ?? 0)
                + e.deviceId.utf16.count + e.source.utf16.count)
            if !current.isEmpty && bytes + size > chunkBytes {
                chunks.append(current)
                current = []
                bytes = 0
            }
            current.append(e)
            bytes += size
        }
        if !current.isEmpty { chunks.append(current) }
        return chunks
    }

    /// 書く必要のある塊（キー → 本文）を集める。
    private func collect() {
        for m in storage.takeChangedMonths() { pendingMonths.insert(m) }
        var rows: [String: StatsSyncRow] = [:]
        for r in storage.syncRows() where r.blockDevice == me { rows[r.blockKey] = r }
        if fullScan {
            fullScan = false
            for m in storage.ownMonths() { pendingMonths.insert(m) }
            for r in rows.values { pendingMonths.insert(StatsSync.monthOfKey(r.blockKey)) }
        }
        if pendingMonths.isEmpty { return }
        let members = membersHash()
        for month in pendingMonths.sorted() {
            let chunks = StatsSync.chunk(storage.ownEntries(month: month))
            var live = Set<String>()
            for part in 0..<min(chunks.count, 100) {
                let key = StatsSync.keyOf(month, part)
                live.insert(key)
                let plain = ConnectJSON.encodeToUTF8(StatsBody(month: key, entries: chunks[part]))
                let h = hash(plain)
                if let row = rows[key], row.contentHash == h, row.membersHash == members { continue }
                queue[key] = (plain, h)
            }
            // 前は書いたが今は空になった塊（消した・入れ替えた）は、空の塊で書き直す（ほかの端末も消える）
            for (key, row) in rows {
                if StatsSync.monthOfKey(key) != month || live.contains(key) { continue }
                let plain = ConnectJSON.encodeToUTF8(StatsBody(month: key, entries: []))
                let h = hash(plain)
                if row.contentHash == h && row.membersHash == members { continue }
                queue[key] = (plain, h)
            }
            pendingMonths.remove(month)
        }
    }

    /// 手元に中継より新しいものがあれば、次の 1 本を書く。
    public func flush() throws {
        guard enabled(), synced, inflight == nil, storeId() != nil else { return }
        if retryAt > epochMs() { return }
        guard let current = chain(), current.members[me] != nil else { return }
        collect()
        for key in queue.keys.filter({ !blocked.contains($0) }).sorted(by: ordinalLess) {
            guard let item = queue[key] else { continue }
            if item.plain.count > DocSealer.maxPlaintext {
                blocked.insert(key)
                lastProblem = "too_large"
                continue
            }
            let version = versions["\(me)/\(key)"] ?? 0
            let requestId = newId()
            let doc = try DocSealer.seal(
                signer: signer, chain: current, kind: .stats, version: version + 1, prevHash: nil, issuedAtEpochMs: epochMs(), plaintext: item.plain)
            if !send(.statsPut(.init(requestId: requestId, month: key, expectVersion: version, doc: doc))) { return }
            inflight = requestId
            inflightKey = key
            inflightHash = item.hash
            inflightPlain = item.plain
            queue.removeValue(forKey: key)
            return
        }
    }
}
