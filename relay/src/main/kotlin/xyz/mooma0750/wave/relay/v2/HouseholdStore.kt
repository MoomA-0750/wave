package xyz.mooma0750.wave.relay.v2

import kotlinx.serialization.json.Json
import xyz.mooma0750.wave.handoff.crypto.EnvelopeSealer
import xyz.mooma0750.wave.handoff.crypto.WaveCrypto
import xyz.mooma0750.wave.handoff.v2.ChainRecord
import xyz.mooma0750.wave.handoff.v2.ChainVerification
import xyz.mooma0750.wave.handoff.v2.DocKind
import xyz.mooma0750.wave.handoff.v2.LibraryState
import xyz.mooma0750.wave.handoff.v2.MemberChain
import xyz.mooma0750.wave.handoff.v2.RelayV2
import xyz.mooma0750.wave.handoff.v2.Role
import xyz.mooma0750.wave.handoff.v2.SealedDoc
import xyz.mooma0750.wave.handoff.v2.StateKind
import xyz.mooma0750.wave.handoff.v2.StatsBlock
import xyz.mooma0750.wave.handoff.v2.docKind
import xyz.mooma0750.wave.handoff.v2.StoredState
import xyz.mooma0750.wave.handoff.v2.VerifiedChain
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.interfaces.ECPublicKey
import java.util.Base64

/**
 * 中継 v2 のグループ（Phase 6b、D-2・D-4・D-6・D-7）。グループは1つ（L-13）。サーバーは SealedDoc の中身を読まず、見出しと送り手の接続の端末 ID で判断する。
 * 状態の書き込みはファイルに書いてから返事をする。保存するのは最新のカーソルとキューだけ。storeId はファイルと一緒に永続化する。
 * transfer の途中（pending）はメモリだけに持つ（再起動で消えてよい）。
 */
class HouseholdStore(
    /** 保存先。`.json` で終わるなら、同名の `.sqlite` を DB にし、あれば JSON を 1 回だけ移す（ADR-0018）。 */
    private val file: File,
    bootstrapKeys: List<String>,
    private val nowMs: () -> Long = System::currentTimeMillis,
    private val limits: StatsLimits = StatsLimits(),
) {
    /** 統計の塊の上限（ADR-0018 の入口の守り。環境変数で変えられる）。 */
    data class StatsLimits(
        /** 1 回の stats_put の暗号文の長さ（文字）。 */
        val maxBlockChars: Int = 900_000,
        /** 1 グループの統計の合計（文字）。 */
        val maxGroupChars: Long = 256L * 1024 * 1024,
        /** 端末ごとの 1 分あたりの書き込み回数。 */
        val ratePerMinute: Int = 60,
        /** stats_get の端末ごとの 1 分あたりの回数。 */
        val getsPerMinute: Int = 10,
        /** stats_get 1 回の返事の暗号文の合計（文字）。 */
        val maxGetChars: Long = 32L * 1024 * 1024,
    )

    private val statsWrites = HashMap<String, ArrayDeque<Long>>()

    private class Pending(
        val claimId: String,
        val owner: String,
        val previousActive: String?,
        val untilMs: Long,
    )

    private val json = Json { ignoreUnknownKeys = true }
    private val b64 = Base64.getUrlEncoder().withoutPadding()
    private val bootstrap: Map<String, String> =
        bootstrapKeys.associate { key ->
            val bytes = requireNotNull(runCatching { Base64.getUrlDecoder().decode(key) }.getOrNull()) { "WAVE_RELAY_BOOTSTRAP_KEYS に読めない公開鍵があります" }
            requireNotNull(WaveCrypto.decodePublicKey(bytes)) { "WAVE_RELAY_BOOTSTRAP_KEYS に読めない公開鍵があります" }
            EnvelopeSealer.deviceId(bytes) to key
        }

    private lateinit var persisted: Persisted
    private var chain: VerifiedChain? = null
    private var pending: Pending? = null

    /** 直前の claim・transfer が黙って捨てた transfer（呼ぶ側が PendingExpired を配る）。 */
    private var droppedByClaim: String? = null

    /** 直前の claim・transfer が捨てた transfer の claimId を取り出す。 */
    @Synchronized
    fun takeDroppedPending(): String? = droppedByClaim.also { droppedByClaim = null }

    private val db: RelayDb

    /** 保存してあるグループの ID（グループが無い間は null）。 */
    private var householdId: String? = null

    init {
        // DB があるのに読めなければ起動を止める（storeId を作り直すと、全端末に「作り直された」と出る）
        val dbFile = dbFileOf(file)
        val legacy = if (file.name.endsWith(".json")) file else null
        db = RelayDb.open(dbFile)
        try {
            // 「DB がある」は storeId が入っていること（移行の途中で落ちた DB は、storeId が無いので移し直す）
            if (db.storeId() == null && legacy != null && legacy.exists()) {
                val old = json.decodeFromString(Persisted.serializer(), legacy.readText())
                db.importAll(old, householdIdOf(old.chain))
                Files.move(legacy.toPath(), File(legacy.path + ".migrated").toPath(), StandardCopyOption.REPLACE_EXISTING)
            } else if (legacy != null && legacy.exists()) {
                System.err.println("relay: ${legacy.name} は無視します（${dbFile.name} が既にあります）")
            }
            // 作ったばかりの DB・`household-reset` の後は新しい ID（端末には「作り直された」と出る。決定 L-12）
            if (db.storeId() == null) db.setStoreId(b64.encodeToString(WaveCrypto.randomBytes(16)))
            val loaded = db.load()
            persisted = loaded.persisted
            householdId = loaded.householdId
            if (persisted.chain.isNotEmpty()) {
                chain = (MemberChain.verify(persisted.chain) as? ChainVerification.Ok)?.chain ?: error("保存した鎖を検証できません")
            }
        } catch (e: Throwable) {
            db.close()
            throw e
        }
    }

    private fun householdIdOf(records: List<ChainRecord>): String? =
        if (records.isEmpty()) null else (MemberChain.verify(records.take(1)) as? ChainVerification.Ok)?.chain?.householdId ?: error("保存した鎖を検証できません")

    @Synchronized
    fun close() = db.close()

    val storeId: String
        @Synchronized get() = persisted.storeId

    @Synchronized
    fun welcome(
        deviceId: String,
        online: List<String>,
    ): RelayV2.Welcome {
        val current = chain
        return RelayV2.Welcome(deviceId, persisted.storeId, current?.householdId, current?.headSeq, current?.headHash, persisted.activeDeviceId, online, latest(), persisted.claimOrders)
    }

    /** 接続の認証に使う公開鍵。グループがあれば今の端末だけ、無ければ起動時の設定の鍵だけ。 */
    @Synchronized
    fun authKey(deviceId: String): ECPublicKey? {
        val current = chain
        if (current != null) return current.members[deviceId]?.identity
        val key = bootstrap[deviceId] ?: return null
        return WaveCrypto.decodePublicKey(Base64.getUrlDecoder().decode(key))
    }

    @Synchronized
    fun isMember(deviceId: String): Boolean = chain?.members?.containsKey(deviceId) == true

    @Synchronized
    fun members(): Set<String> = chain?.members?.keys.orEmpty()

    sealed interface ChainResult {
        data class Ok(
            val headSeq: Long,
            val headHash: String,
            val removed: String?,
            /** 外した端末が再生中だったので空にした（呼ぶ側が active_changed を配る）。 */
            val activeChanged: RelayV2.ActiveChanged? = null,
        ) : ChainResult

        data class Conflict(
            val headSeq: Long,
            val headHash: String,
        ) : ChainResult

        data class Rejected(
            val code: String,
        ) : ChainResult
    }

    @Synchronized
    fun createHousehold(
        sender: String,
        genesis: ChainRecord,
    ): ChainResult {
        if (chain != null) return ChainResult.Rejected("household_exists")
        if (sender !in bootstrap || genesis.signerId != sender) return ChainResult.Rejected("not_bootstrap")
        val verified = (MemberChain.verify(listOf(genesis)) as? ChainVerification.Ok)?.chain ?: return ChainResult.Rejected("invalid_record")
        save(persisted.copy(chain = listOf(genesis)))
        chain = verified
        return ChainResult.Ok(verified.headSeq, verified.headHash, null)
    }

    @Synchronized
    fun append(
        sender: String,
        record: ChainRecord,
    ): ChainResult {
        val current = chain ?: return ChainResult.Rejected("no_household")
        if (!current.members.containsKey(sender) || record.signerId != sender) return ChainResult.Rejected("not_member")
        if (record.seq != current.headSeq + 1 || record.prevHash != current.headHash) return ChainResult.Conflict(current.headSeq, current.headHash)
        val records = persisted.chain + record
        val verified = (MemberChain.verify(records, MemberChain.Head(current.headSeq, current.headHash)) as? ChainVerification.Ok)?.chain ?: return ChainResult.Rejected("invalid_record")
        val removed = record.removedDeviceId
        val previousActive = persisted.activeDeviceId
        // 外した端末が再生中のままなら空にする（D-11）
        val active = persisted.activeDeviceId?.takeIf { it != removed }
        save(persisted.copy(chain = records, activeDeviceId = active))
        chain = verified
        if (pending?.owner == removed) pending = null
        val changed = if (removed != null && removed == previousActive) RelayV2.ActiveChanged(null, null, persisted.claimOrder) else null
        return ChainResult.Ok(verified.headSeq, verified.headHash, removed, changed)
    }

    @Synchronized
    fun chainFrom(seq: Long): List<ChainRecord> = persisted.chain.drop(seq.coerceIn(0, Int.MAX_VALUE.toLong()).toInt())

    @Synchronized
    fun latest(): List<StoredState> = listOfNotNull(stateOf(StateKind.Cursor), stateOf(StateKind.Queue))

    sealed interface PutResult {
        data class Ok(
            val state: StoredState,
            /** transfer の新しい端末の最初のカーソルで、再生中の端末が確定した。 */
            val activeChanged: RelayV2.ActiveChanged?,
        ) : PutResult

        data class Conflict(
            val latest: StoredState?,
        ) : PutResult

        data class Rejected(
            val code: String,
        ) : PutResult
    }

    @Synchronized
    fun put(
        sender: String,
        message: RelayV2.StatePut,
    ): PutResult {
        val current = chain ?: return PutResult.Rejected("no_household")
        val member = current.members[sender] ?: return PutResult.Rejected("not_member")
        if (member.keys.role != Role.Player) return PutResult.Rejected("not_player")
        val canWrite = persisted.activeDeviceId == sender || pending?.owner == sender
        if (!canWrite) return PutResult.Rejected("not_active")
        headerProblem(sender, current, message.kind, message.expectVersion, message.doc)?.let { return PutResult.Rejected(it) }
        val stored = storedOf(message.kind)
        if ((stored?.version ?: 0L) != message.expectVersion) return PutResult.Conflict(stateOf(message.kind))
        val doc = StoredDoc(message.expectVersion + 1, message.doc, nowMs())
        var activeChanged: RelayV2.ActiveChanged? = null
        var next = if (message.kind == StateKind.Cursor) persisted.copy(cursor = doc) else persisted.copy(queue = doc)
        val waiting = pending
        if (message.kind == StateKind.Cursor && waiting?.owner == sender) {
            next = next.copy(activeDeviceId = sender)
            pending = null
            activeChanged = RelayV2.ActiveChanged(sender, waiting.claimId, next.claimOrder)
        }
        save(next)
        return PutResult.Ok(stateOf(message.kind)!!, activeChanged)
    }

    sealed interface LibraryResult {
        data class Ok(
            val state: LibraryState,
        ) : LibraryResult

        data class Conflict(
            val latest: LibraryState?,
        ) : LibraryResult

        data class Rejected(
            val code: String,
        ) : LibraryResult
    }

    /** 最新のライブラリ（まだ無ければ null）。 */
    @Synchronized
    fun library(): LibraryState? = persisted.library?.let { LibraryState(it.version, it.doc, persisted.storeId) }

    /** ライブラリを書く（ADR-0013）。グループのどの端末も書ける（再生中でなくてよい）。版の CAS。 */
    @Synchronized
    fun putLibrary(
        sender: String,
        message: RelayV2.LibraryPut,
    ): LibraryResult {
        val current = chain ?: return LibraryResult.Rejected("no_household")
        if (current.members[sender] == null) return LibraryResult.Rejected("not_member")
        val header = message.doc.header
        val problem =
            when {
                header.writerId != sender -> "writer_mismatch"
                header.householdId != current.householdId -> "household"
                header.kind != DocKind.Library -> "kind"
                header.version != message.expectVersion + 1 -> "version"
                header.headSeq > current.headSeq -> "future_head"
                header.headSeq < current.headSeq -> "stale_head"
                message.doc.recipients.size > MAX_RECIPIENTS -> "too_many_recipients"
                else -> null
            }
        if (problem != null) return LibraryResult.Rejected(problem)
        if ((persisted.library?.version ?: 0L) != message.expectVersion) return LibraryResult.Conflict(library())
        save(persisted.copy(library = StoredDoc(message.expectVersion + 1, message.doc, nowMs())))
        return LibraryResult.Ok(library()!!)
    }

    sealed interface StatsResult {
        data class Ok(
            val block: StatsBlock,
        ) : StatsResult

        data class Conflict(
            val latest: StatsBlock?,
        ) : StatsResult

        data class Rejected(
            val code: String,
        ) : StatsResult
    }

    private val statsGets = HashMap<String, ArrayDeque<Long>>()

    /** stats_get の回数の上限（端末ごと・1 分あたり）。受けられるか。 */
    @Synchronized
    fun allowStatsGet(sender: String): Boolean {
        val now = nowMs()
        val recent = statsGets.getOrPut(sender) { ArrayDeque() }
        while (recent.isNotEmpty() && recent.first() <= now - 60_000) recent.removeFirst()
        if (recent.size >= limits.getsPerMinute) return false
        recent.addLast(now)
        return true
    }

    class StatsPage(
        val blocks: List<StatsBlock>,
        /** 1 回の上限で打ち切った（端末は have を更新してもう一度頼む）。 */
        val more: Boolean,
    )

    /** 版が違う塊だけ（キーは `端末ID/月`）。まだ何も無ければ空。暗号文の合計が上限を超える手前で打ち切る。 */
    @Synchronized
    fun statsSince(have: Map<String, Long>): StatsPage {
        val hid = householdId ?: return StatsPage(emptyList(), false)
        val out = ArrayList<StatsBlock>()
        var chars = 0L
        for ((device, month, version) in db.statsVersions(hid)) {
            if (have["$device/$month"] == version) continue
            val block = db.statsBlock(hid, device, month)?.toBlock() ?: continue
            val size = block.doc.ciphertext.length.toLong()
            if (out.isNotEmpty() && chars + size > limits.maxGetChars) return StatsPage(out, true)
            out += block
            chars += size
        }
        return StatsPage(out, false)
    }

    /** 自分の統計の塊を書く（ADR-0018）。グループのどの端末も、自分の塊にだけ書ける。版の CAS。 */
    @Synchronized
    fun putStats(
        sender: String,
        message: RelayV2.StatsPut,
    ): StatsResult {
        val current = chain ?: return StatsResult.Rejected("no_household")
        if (current.members[sender] == null) return StatsResult.Rejected("not_member")
        val hid = householdId ?: return StatsResult.Rejected("no_household")
        val header = message.doc.header
        val problem =
            when {
                !MONTH.matches(message.month) -> "bad_month"
                header.writerId != sender -> "writer_mismatch"
                header.householdId != current.householdId -> "household"
                header.kind != DocKind.Stats -> "kind"
                header.version != message.expectVersion + 1 -> "version"
                header.headSeq > current.headSeq -> "future_head"
                header.headSeq < current.headSeq -> "stale_head"
                message.doc.recipients.size > MAX_RECIPIENTS -> "too_many_recipients"
                message.doc.ciphertext.length > limits.maxBlockChars -> "too_large"
                else -> null
            }
        if (problem != null) return StatsResult.Rejected(problem)
        val now = nowMs()
        val recent = statsWrites.getOrPut(sender) { ArrayDeque() }
        while (recent.isNotEmpty() && recent.first() <= now - 60_000) recent.removeFirst()
        if (recent.size >= limits.ratePerMinute) return StatsResult.Rejected("rate_limited")
        val stored = db.statsBlock(hid, sender, message.month)
        if ((stored?.version ?: 0L) != message.expectVersion) return StatsResult.Conflict(stored?.toBlock())
        val size = message.doc.ciphertext.length.toLong()
        if (db.statsBytes(hid, sender, message.month) + size > limits.maxGroupChars) return StatsResult.Rejected("quota")
        val row = StatsRow(sender, message.month, message.expectVersion + 1, message.doc, now)
        db.putStats(hid, row)
        recent.addLast(now)
        return StatsResult.Ok(row.toBlock())
    }

    private fun StatsRow.toBlock() = StatsBlock(deviceId, month, version, doc, receivedAtServerMs)

    sealed interface ClaimResult {
        data class Ok(
            val activeChanged: RelayV2.ActiveChanged,
        ) : ClaimResult

        data class Conflict(
            val latest: StoredState?,
        ) : ClaimResult

        data class Rejected(
            val code: String,
        ) : ClaimResult
    }

    /** 手元で新しく再生を始めた。CAS なしで届いた順に再生中の端末を替える（D-7）。 */
    @Synchronized
    fun claim(
        sender: String,
        claimId: String,
        yieldDoc: SealedDoc,
    ): ClaimResult {
        commandProblem(sender, claimId, yieldDoc)?.let { return ClaimResult.Rejected(it) }
        droppedByClaim = pending?.claimId
        pending = null
        val next = withNextClaimOrder(sender).copy(activeDeviceId = sender)
        save(next)
        return ClaimResult.Ok(RelayV2.ActiveChanged(sender, claimId, next.claimOrder))
    }

    /** 「ここで再生」。サーバーの最新のカーソルの版が basedOnVersion と同じときだけ、新しい端末の最初の書き込みを待つ（D-7）。 */
    @Synchronized
    fun transfer(
        sender: String,
        claimId: String,
        basedOnVersion: Long,
        yieldDoc: SealedDoc,
    ): ClaimResult {
        commandProblem(sender, claimId, yieldDoc)?.let { return ClaimResult.Rejected(it) }
        val cursor = persisted.cursor ?: return ClaimResult.Rejected("no_state")
        if (cursor.version != basedOnVersion) return ClaimResult.Conflict(stateOf(StateKind.Cursor))
        droppedByClaim = pending?.claimId
        pending = Pending(claimId, sender, persisted.activeDeviceId, nowMs() + PENDING_MS)
        val next = withNextClaimOrder(sender)
        save(next)
        return ClaimResult.Ok(RelayV2.ActiveChanged(next.activeDeviceId, claimId, next.claimOrder, pendingOwner = sender))
    }

    /** claim・transfer の命令を受けられない理由（グループが無い → player でない → 命令が正しくない の順）。受けられれば null。 */
    private fun commandProblem(
        sender: String,
        claimId: String,
        yieldDoc: SealedDoc,
    ): String? {
        val current = chain ?: return "no_household"
        if (current.members[sender]?.keys?.role != Role.Player) return "not_player"
        if (!commandFrom(sender, current, yieldDoc) || claimId.length !in 16..64) return "bad_command"
        return null
    }

    /** 次の順番を振り、端末ごとの順番に残す（保存はしない）。 */
    private fun withNextClaimOrder(sender: String): Persisted {
        val order = persisted.claimOrder + 1
        return persisted.copy(claimOrder = order, claimOrders = persisted.claimOrders + (sender to order))
    }

    /** 引き取られた端末の最後のカーソル。今の transfer の前の再生中の端末からだけ、state_put と同じ CAS で受ける。 */
    @Synchronized
    fun yielded(
        sender: String,
        message: RelayV2.Yielded,
    ): PutResult {
        val current = chain ?: return PutResult.Rejected("no_household")
        val waiting = pending ?: return PutResult.Rejected("no_pending")
        if (waiting.claimId != message.claimId || waiting.previousActive != sender) return PutResult.Rejected("not_pending_previous")
        headerProblem(sender, current, StateKind.Cursor, message.expectVersion, message.doc)?.let { return PutResult.Rejected(it) }
        val stored = persisted.cursor
        if ((stored?.version ?: 0L) != message.expectVersion) return PutResult.Conflict(stateOf(StateKind.Cursor))
        save(persisted.copy(cursor = StoredDoc(message.expectVersion + 1, message.doc, nowMs())))
        return PutResult.Ok(stateOf(StateKind.Cursor)!!, null)
    }

    @Synchronized
    fun release(
        sender: String,
        claimId: String,
    ): RelayV2.ActiveChanged? {
        val waiting = pending ?: return null
        if (waiting.claimId != claimId || waiting.owner != sender) return null
        return dropPending()
    }

    /** 期限を過ぎた、または持ち主が切れた transfer を捨てる。 */
    @Synchronized
    fun expirePending(disconnected: String? = null): Pair<String, RelayV2.ActiveChanged>? {
        val waiting = pending ?: return null
        if (waiting.untilMs >= nowMs() && waiting.owner != disconnected) return null
        return waiting.claimId to dropPending()
    }

    /**
     * 新しい端末が引き取れなかった: 前の再生中の端末に戻す（止まっていれば止まったまま。本人が再開できる）。
     * 空にすると、yield を受けずに鳴り続けている前の端末の書き込みまで断ってしまう
     */
    private fun dropPending(): RelayV2.ActiveChanged {
        val previous = pending?.previousActive
        pending = null
        save(persisted.copy(activeDeviceId = previous))
        return RelayV2.ActiveChanged(previous, null, persisted.claimOrder)
    }

    private fun headerProblem(
        sender: String,
        current: VerifiedChain,
        kind: StateKind,
        expectVersion: Long,
        doc: SealedDoc,
    ): String? {
        val header = doc.header
        val expectedKind = kind.docKind
        return when {
            header.writerId != sender -> "writer_mismatch"
            header.householdId != current.householdId -> "household"
            header.kind != expectedKind -> "kind"
            header.version != expectVersion + 1 -> "version"
            header.headSeq > current.headSeq -> "future_head"
            // 古い一覧で書かれた（外した端末に包んでいるかもしれない）。正直なサーバーが窓を狭めるだけ（D-2）
            header.headSeq < current.headSeq -> "stale_head"
            doc.recipients.size > MAX_RECIPIENTS -> "too_many_recipients"
            else -> null
        }
    }

    private fun commandFrom(
        sender: String,
        current: VerifiedChain,
        doc: SealedDoc,
    ): Boolean = doc.header.writerId == sender && doc.header.kind == DocKind.Command && doc.header.householdId == current.householdId

    private fun storedOf(kind: StateKind): StoredDoc? = if (kind == StateKind.Cursor) persisted.cursor else persisted.queue

    private fun stateOf(kind: StateKind): StoredState? =
        storedOf(kind)?.let { StoredState(kind, it.version, it.doc, persisted.storeId, it.receivedAtServerMs, nowMs(), persisted.activeDeviceId) }

    /** 書いてから入れ替える。書けなければ例外（メモリも変えない）。 */
    private fun save(next: Persisted) {
        val hid = householdId ?: householdIdOf(next.chain)
        if (hid != null) db.commit(hid, persisted, next)
        persisted = next
        householdId = hid
    }

    companion object {
        /** 保存先の指定から DB のファイルを決める。`.json` は同名の `.sqlite`。 */
        fun dbFileOf(file: File): File = if (file.name.endsWith(".json")) File(file.parentFile, file.name.removeSuffix(".json") + ".sqlite") else file

        /** `household-reset`: そのグループ（ID 省略はグループが 1 つのときだけ）の行を全部消す。消したか。 */
        fun reset(
            file: File,
            householdId: String?,
        ): String {
            val dbFile = dbFileOf(file)
            if (!dbFile.exists()) {
                // 移行前の JSON だけがある: そのグループを消す（次の起動で戻らないよう改名する）
                if (file.name.endsWith(".json") && file.exists()) {
                    Files.move(file.toPath(), File(file.path + ".reset").toPath(), StandardCopyOption.REPLACE_EXISTING)
                    return "household deleted"
                }
                return "no household"
            }
            RelayDb.open(dbFile).use { db ->
                val ids = db.householdIds()
                if (ids.isEmpty()) return "no household"
                val target = householdId ?: ids.singleOrNull() ?: return "複数のグループがあります。ID を指定してください: ${ids.joinToString()}"
                if (target !in ids) return "no such household"
                db.deleteHousehold(target)
                return "household deleted"
            }
        }

        const val PENDING_MS = 10_000L
        const val MAX_RECIPIENTS = 32

        /** `YYYY-MM`、塊が大きいときは `YYYY-MM.N`（N は 1〜99）。 */
        private val MONTH = Regex("""\d{4}-(0[1-9]|1[0-2])(\.[1-9]\d?)?""")
    }
}
