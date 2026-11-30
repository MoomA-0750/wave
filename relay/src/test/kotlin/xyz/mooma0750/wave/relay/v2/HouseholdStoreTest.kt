package xyz.mooma0750.wave.relay.v2

import xyz.mooma0750.wave.handoff.crypto.EnvelopeSealer
import xyz.mooma0750.wave.handoff.crypto.WaveCrypto
import xyz.mooma0750.wave.handoff.v2.ChainRecord
import xyz.mooma0750.wave.handoff.v2.ChainVerification
import xyz.mooma0750.wave.handoff.v2.DeviceSigner
import xyz.mooma0750.wave.handoff.v2.DocKind
import xyz.mooma0750.wave.handoff.v2.DocSealer
import xyz.mooma0750.wave.handoff.v2.MemberChain
import xyz.mooma0750.wave.handoff.v2.MemberKeys
import xyz.mooma0750.wave.handoff.v2.RelayV2
import xyz.mooma0750.wave.handoff.v2.Role
import xyz.mooma0750.wave.handoff.v2.StateKind
import xyz.mooma0750.wave.handoff.v2.VerifiedChain
import java.io.File
import java.nio.file.Files
import java.security.interfaces.ECPublicKey
import java.util.Base64
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertNotEquals
import kotlin.test.assertNull

class RelayTestDevice(
    role: Role = Role.Player,
) : DeviceSigner {
    private val identity = WaveCrypto.generateEphemeralKeyPair()
    val kx = WaveCrypto.generateEphemeralKeyPair()
    override val identityPub: ByteArray = WaveCrypto.encodePublicKey(identity.public)
    override val deviceId: String = EnvelopeSealer.deviceId(identityPub)
    val publicKeyB64: String = Base64.getUrlEncoder().withoutPadding().encodeToString(identityPub)
    val keys: MemberKeys = MemberChain.memberKeys(this, kx.public as ECPublicKey, role)

    override fun sign(
        label: String,
        message: ByteArray,
    ): ByteArray = WaveCrypto.sign(identity.private, label, message)
}

class HouseholdStoreTest {
    private var now = 1_000L
    private val dir = Files.createTempDirectory("household").toFile()
    private val file = File(dir, "household.json")
    private val a = RelayTestDevice()
    private val b = RelayTestDevice()
    private val pc = RelayTestDevice(Role.Controller)

    private fun store() = HouseholdStore(file, listOf(a.publicKeyB64), nowMs = { now })

    private fun verified(records: List<ChainRecord>): VerifiedChain = (MemberChain.verify(records) as ChainVerification.Ok).chain

    /** A がグループを作り、B と PC を加えた店。 */
    private fun household(): Pair<HouseholdStore, VerifiedChain> {
        val s = store()
        val genesis = MemberChain.genesis(a, a.keys)
        assertIs<HouseholdStore.ChainResult.Ok>(s.createHousehold(a.deviceId, genesis))
        val addB = MemberChain.add(a, verified(listOf(genesis)), b.keys)
        assertIs<HouseholdStore.ChainResult.Ok>(s.append(a.deviceId, addB))
        val addPc = MemberChain.add(b, verified(listOf(genesis, addB)), pc.keys)
        assertIs<HouseholdStore.ChainResult.Ok>(s.append(b.deviceId, addPc))
        return s to verified(listOf(genesis, addB, addPc))
    }

    private fun doc(
        signer: DeviceSigner,
        chain: VerifiedChain,
        kind: DocKind,
        version: Long,
    ) = DocSealer.seal(signer, chain, kind, version, null, now, "x".encodeToByteArray())

    private fun put(
        s: HouseholdStore,
        signer: RelayTestDevice,
        chain: VerifiedChain,
        expect: Long,
        kind: StateKind = StateKind.Cursor,
    ) = s.put(signer.deviceId, RelayV2.StatePut("r$expect", kind, expect, doc(signer, chain, if (kind == StateKind.Cursor) DocKind.Cursor else DocKind.Queue, expect + 1)))

    private val claimId = "0f8fad5b-d9cb-469f-a165-70867728950e"

    @Test
    fun onlyBootstrapCreatesAndOnlyMembersAuthenticate() {
        val s = store()
        assertNull(s.authKey(b.deviceId))
        assertEquals(HouseholdStore.ChainResult.Rejected("not_bootstrap"), s.createHousehold(b.deviceId, MemberChain.genesis(b, b.keys)))
        val (withHousehold, _) = household()
        assertNull(withHousehold.authKey(RelayTestDevice().deviceId))
        assertEquals(b.identityPub.toList(), WaveCrypto.encodePublicKey(withHousehold.authKey(b.deviceId)!!).toList())
    }

    @Test
    fun storeIdSurvivesRestartAndUnreadableFileStopsStartup() {
        val (s, chain) = household()
        s.claim(a.deviceId, claimId, doc(a, chain, DocKind.Command, 1))
        assertIs<HouseholdStore.PutResult.Ok>(put(s, a, chain, 0))
        val restarted = store()
        assertEquals(s.storeId, restarted.storeId)
        assertEquals(1L, restarted.latest().single().version)
        restarted.close()
        s.close()
        HouseholdStore.dbFileOf(file).writeText("not a database")
        assertFailsWith<Exception> { store() }
    }

    @Test
    fun writesNeedTheActiveDeviceAndACurrentHeader() {
        val (s, chain) = household()
        assertEquals(HouseholdStore.PutResult.Rejected("not_active"), put(s, a, chain, 0))
        assertIs<HouseholdStore.ClaimResult.Ok>(s.claim(a.deviceId, claimId, doc(a, chain, DocKind.Command, 1)))
        assertIs<HouseholdStore.PutResult.Ok>(put(s, a, chain, 0))
        // 版の CAS: 同じ expect をもう一度（返事が落ちて送り直した）→ 最新を返す
        val conflict = assertIs<HouseholdStore.PutResult.Conflict>(put(s, a, chain, 0))
        assertEquals(1L, conflict.latest?.version)
        // 見出しの書き手が送り手と違う、版が expect+1 でない、古い一覧
        assertEquals(HouseholdStore.PutResult.Rejected("writer_mismatch"), s.put(a.deviceId, RelayV2.StatePut("x", StateKind.Cursor, 1, doc(b, chain, DocKind.Cursor, 2))))
        assertEquals(HouseholdStore.PutResult.Rejected("version"), s.put(a.deviceId, RelayV2.StatePut("x", StateKind.Cursor, 1, doc(a, chain, DocKind.Cursor, 5))))
        val older = verified(s.chainFrom(0).take(2))
        assertEquals(HouseholdStore.PutResult.Rejected("stale_head"), s.put(a.deviceId, RelayV2.StatePut("x", StateKind.Cursor, 1, doc(a, older, DocKind.Cursor, 2))))
        // controller は書けない・claim できない
        assertEquals(HouseholdStore.ClaimResult.Rejected("not_player"), s.claim(pc.deviceId, claimId, doc(pc, chain, DocKind.Command, 1)))
        // キューは別の版
        assertIs<HouseholdStore.PutResult.Ok>(put(s, a, chain, 0, StateKind.Queue))
    }

    @Test
    fun claimMovesActiveInArrivalOrderWithoutCas() {
        val (s, chain) = household()
        val first = assertIs<HouseholdStore.ClaimResult.Ok>(s.claim(a.deviceId, claimId, doc(a, chain, DocKind.Command, 1))).activeChanged
        val second = assertIs<HouseholdStore.ClaimResult.Ok>(s.claim(b.deviceId, "1f8fad5b-d9cb-469f-a165-70867728950e", doc(b, chain, DocKind.Command, 1))).activeChanged
        assertEquals(b.deviceId, second.activeDeviceId)
        assertEquals(first.claimOrder + 1, second.claimOrder)
        assertEquals(HouseholdStore.PutResult.Rejected("not_active"), put(s, a, chain, 0))
        // yield の doc が送り手のものでなければ断る
        assertEquals(HouseholdStore.ClaimResult.Rejected("bad_command"), s.claim(a.deviceId, claimId, doc(b, chain, DocKind.Command, 1)))
    }

    @Test
    fun transferConfirmsOnTheFirstCursorOrFallsBackToThePreviousActive() {
        val (s, chain) = household()
        s.claim(a.deviceId, claimId, doc(a, chain, DocKind.Command, 1))
        assertIs<HouseholdStore.PutResult.Ok>(put(s, a, chain, 0))
        // 版が進んでいたら断って最新を返す
        assertIs<HouseholdStore.ClaimResult.Conflict>(s.transfer(b.deviceId, "2f8fad5b-d9cb-469f-a165-70867728950e", 0, doc(b, chain, DocKind.Command, 1)))
        val transfer = assertIs<HouseholdStore.ClaimResult.Ok>(s.transfer(b.deviceId, "2f8fad5b-d9cb-469f-a165-70867728950e", 1, doc(b, chain, DocKind.Command, 1))).activeChanged
        assertEquals(a.deviceId, transfer.activeDeviceId)
        assertEquals(b.deviceId, transfer.pendingOwner)
        // 前の再生中の端末（A）の最後のカーソルを CAS で受ける。関係ない端末の yielded は断る
        assertEquals(HouseholdStore.PutResult.Rejected("not_pending_previous"), s.yielded(b.deviceId, RelayV2.Yielded("2f8fad5b-d9cb-469f-a165-70867728950e", 1, doc(b, chain, DocKind.Cursor, 2))))
        assertIs<HouseholdStore.PutResult.Ok>(s.yielded(a.deviceId, RelayV2.Yielded("2f8fad5b-d9cb-469f-a165-70867728950e", 1, doc(a, chain, DocKind.Cursor, 2))))
        // 遅れた2通目の yielded は CAS で負ける
        assertIs<HouseholdStore.PutResult.Conflict>(s.yielded(a.deviceId, RelayV2.Yielded("2f8fad5b-d9cb-469f-a165-70867728950e", 1, doc(a, chain, DocKind.Cursor, 2))))
        // B の最初のカーソルで確定
        val confirmed = assertIs<HouseholdStore.PutResult.Ok>(put(s, b, chain, 2))
        assertEquals(b.deviceId, confirmed.activeChanged?.activeDeviceId)
        assertEquals(b.deviceId, s.welcome(b.deviceId, emptyList()).activeDeviceId)

        // 次の transfer は、B が切れたら前の再生中の端末（B→A の方向では B）に戻る
        s.transfer(a.deviceId, "3f8fad5b-d9cb-469f-a165-70867728950e", 3, doc(a, chain, DocKind.Command, 1))
        assertNull(s.expirePending())
        val (expiredId, back) = assertIs<Pair<String, RelayV2.ActiveChanged>>(s.expirePending(disconnected = a.deviceId))
        assertEquals("3f8fad5b-d9cb-469f-a165-70867728950e", expiredId)
        assertEquals(b.deviceId, back.activeDeviceId)
        // 期限切れ
        s.transfer(a.deviceId, "4f8fad5b-d9cb-469f-a165-70867728950e", 3, doc(a, chain, DocKind.Command, 1))
        now += HouseholdStore.PENDING_MS + 1
        assertEquals("4f8fad5b-d9cb-469f-a165-70867728950e", s.expirePending()?.first)
        // 別の端末の release は受けない
        s.transfer(a.deviceId, "5f8fad5b-d9cb-469f-a165-70867728950e", 3, doc(a, chain, DocKind.Command, 1))
        assertNull(s.release(b.deviceId, "5f8fad5b-d9cb-469f-a165-70867728950e"))
        assertEquals(b.deviceId, s.release(a.deviceId, "5f8fad5b-d9cb-469f-a165-70867728950e")?.activeDeviceId)
    }

    @Test
    fun claimOrdersAndLatestStatesArriveInWelcomeAndSurviveRestart() {
        val (s, chain) = household()
        s.claim(a.deviceId, claimId, doc(a, chain, DocKind.Command, 1))
        assertIs<HouseholdStore.PutResult.Ok>(put(s, a, chain, 0))
        s.claim(b.deviceId, "1f8fad5b-d9cb-469f-a165-70867728950e", doc(b, chain, DocKind.Command, 1))
        val welcome = store().welcome(pc.deviceId, emptyList())
        assertEquals(mapOf(a.deviceId to 1L, b.deviceId to 2L), welcome.claimOrders)
        assertEquals(1, welcome.states.size)
        assertEquals(b.deviceId, welcome.activeDeviceId)
        // claim が transfer の途中を捨てたら、呼ぶ側が知らせられる
        s.transfer(a.deviceId, "2f8fad5b-d9cb-469f-a165-70867728950e", 1, doc(a, chain, DocKind.Command, 1))
        assertNull(s.takeDroppedPending())
        s.claim(b.deviceId, "3f8fad5b-d9cb-469f-a165-70867728950e", doc(b, chain, DocKind.Command, 1))
        assertEquals("2f8fad5b-d9cb-469f-a165-70867728950e", s.takeDroppedPending())
        assertNull(s.takeDroppedPending())
    }

    @Test
    fun transfersAreNumberedLikeClaimsAndRejectionsKeepTheirOrder() {
        val (s, chain) = household()
        s.claim(a.deviceId, claimId, doc(a, chain, DocKind.Command, 1))
        assertIs<HouseholdStore.PutResult.Ok>(put(s, a, chain, 0))
        // transfer も claim と同じ順番を振り、端末ごとの順番に残す（同時に始めた判断に使う）
        val ok = assertIs<HouseholdStore.ClaimResult.Ok>(s.transfer(b.deviceId, "1f8fad5b-d9cb-469f-a165-70867728950e", 1, doc(b, chain, DocKind.Command, 1)))
        assertEquals(2L, ok.activeChanged.claimOrder)
        assertEquals(mapOf(a.deviceId to 1L, b.deviceId to 2L), s.welcome(pc.deviceId, emptyList()).claimOrders)
        // 断る理由の順番: グループが無い → player でない → 命令が正しくない
        val stranger = RelayTestDevice()
        assertEquals(HouseholdStore.ClaimResult.Rejected("not_player"), s.claim(pc.deviceId, "short", doc(pc, chain, DocKind.Command, 1)))
        assertEquals(HouseholdStore.ClaimResult.Rejected("not_player"), s.claim(stranger.deviceId, "short", doc(b, chain, DocKind.Command, 1)))
        assertEquals(HouseholdStore.ClaimResult.Rejected("not_player"), s.transfer(pc.deviceId, "short", 1, doc(pc, chain, DocKind.Command, 1)))
        assertEquals(HouseholdStore.ClaimResult.Rejected("bad_command"), s.claim(b.deviceId, "short", doc(b, chain, DocKind.Command, 1)))
        assertEquals(HouseholdStore.ClaimResult.Rejected("bad_command"), s.transfer(b.deviceId, "short", 1, doc(b, chain, DocKind.Command, 1)))
        assertEquals(HouseholdStore.ClaimResult.Rejected("no_household"), HouseholdStore(File(dir, "empty.json"), listOf(a.publicKeyB64), nowMs = { now }).claim(a.deviceId, claimId, doc(a, chain, DocKind.Command, 1)))
    }

    @Test
    fun chainAppendIsLinearAndRemovalClearsActive() {
        val (s, chain) = household()
        s.claim(b.deviceId, claimId, doc(b, chain, DocKind.Command, 1))
        // 同じ頭に2つ積もうとすると、2つ目は Conflict
        val removePc = MemberChain.remove(a, chain, pc.deviceId)
        val addOther = MemberChain.add(b, chain, RelayTestDevice().keys)
        assertIs<HouseholdStore.ChainResult.Ok>(s.append(a.deviceId, removePc))
        assertIs<HouseholdStore.ChainResult.Conflict>(s.append(b.deviceId, addOther))
        // 外された端末は認証できない
        assertNull(s.authKey(pc.deviceId))
        // 再生中の端末を外すと空になる
        val afterPc = verified(s.chainFrom(0))
        assertIs<HouseholdStore.ChainResult.Ok>(s.append(a.deviceId, MemberChain.remove(a, afterPc, b.deviceId)))
        assertNull(s.welcome(a.deviceId, emptyList()).activeDeviceId)
        // グループの外の署名は断る
        assertEquals(HouseholdStore.ChainResult.Rejected("not_member"), s.append(b.deviceId, MemberChain.add(b, verified(s.chainFrom(0)), RelayTestDevice().keys)))
        assertNotEquals(chain.headHash, s.welcome(a.deviceId, emptyList()).headHash)
    }

    @Test
    fun legacyJsonIsMigratedOnceAndKeptAsMigrated() {
        val (s, chain) = household()
        s.claim(a.deviceId, claimId, doc(a, chain, DocKind.Command, 1))
        assertIs<HouseholdStore.PutResult.Ok>(put(s, a, chain, 0))
        val persisted = RelayDb.open(HouseholdStore.dbFileOf(file)).use { it.load().persisted }
        val dir2 = Files.createTempDirectory("legacy").toFile()
        val legacy = File(dir2, "household.json")
        legacy.writeText(kotlinx.serialization.json.Json.encodeToString(Persisted.serializer(), persisted))
        val migrated = HouseholdStore(legacy, listOf(a.publicKeyB64), nowMs = { now })
        assertEquals(s.storeId, migrated.storeId)
        assertEquals(3, migrated.chainFrom(0).size)
        assertEquals(1L, migrated.latest().single().version)
        assertEquals(false, legacy.exists())
        assertEquals(true, File(dir2, "household.json.migrated").exists())
        migrated.close()
        // 再起動しても同じ（JSON は読まない）
        val again = HouseholdStore(legacy, listOf(a.publicKeyB64), nowMs = { now })
        assertEquals(s.storeId, again.storeId)
        assertEquals(3, again.chainFrom(0).size)
    }

    @Test
    fun brokenLegacyJsonStopsStartupAndLeavesItInPlace() {
        val dir2 = Files.createTempDirectory("legacy").toFile()
        val legacy = File(dir2, "household.json")
        legacy.writeText("{broken")
        assertFailsWith<Exception> { HouseholdStore(legacy, listOf(a.publicKeyB64)) }
        assertEquals(true, legacy.exists())
    }

    @Test
    fun householdResetDeletesOnlyThatHouseholdAndAnotherStoreIdFollows() {
        val (s, _) = household()
        val oldStoreId = s.storeId
        s.close()
        val hid = RelayDb.open(HouseholdStore.dbFileOf(file)).use { it.householdIds().single() }
        assertEquals("no such household", HouseholdStore.reset(file, "other"))
        assertEquals("household deleted", HouseholdStore.reset(file, hid))
        assertEquals("no household", HouseholdStore.reset(file, null))
        val fresh = store()
        assertEquals(0, fresh.members().size)
        assertEquals(false, fresh.storeId == oldStoreId)
    }

    @Test
    fun aDbWithTwoHouseholdsStopsStartup() {
        val (s, _) = household()
        s.close()
        java.sql.DriverManager.getConnection("jdbc:sqlite:${HouseholdStore.dbFileOf(file).absolutePath}").use { c ->
            c.createStatement().use { it.executeUpdate("INSERT INTO chain_records(household_id, seq, json) VALUES('other', 0, '{}')") }
        }
        assertFailsWith<IllegalStateException> { store() }
    }

    private fun statsPut(
        s: HouseholdStore,
        signer: RelayTestDevice,
        chain: VerifiedChain,
        month: String,
        expect: Long,
        payload: String = "x",
    ) = s.putStats(signer.deviceId, RelayV2.StatsPut("r$expect", month, expect, DocSealer.seal(signer, chain, DocKind.Stats, expect + 1, null, now, payload.encodeToByteArray())))

    @Test
    fun statsBlocksAreWrittenOnlyByTheirOwnerWithCasAndSurviveRestart() {
        val (s, chain) = household()
        assertIs<HouseholdStore.StatsResult.Ok>(statsPut(s, a, chain, "2026-11", 0))
        assertIs<HouseholdStore.StatsResult.Ok>(statsPut(s, b, chain, "2026-11", 0))
        val second = assertIs<HouseholdStore.StatsResult.Ok>(statsPut(s, a, chain, "2026-11", 1))
        assertEquals(2L, second.block.version)
        // 同じ版でもう一度 → 最新を返す
        assertEquals(2L, assertIs<HouseholdStore.StatsResult.Conflict>(statsPut(s, a, chain, "2026-11", 1)).latest?.version)
        // 他人の塊には書けない（見出しの書き手が違う）
        assertEquals(
            HouseholdStore.StatsResult.Rejected("writer_mismatch"),
            s.putStats(a.deviceId, RelayV2.StatsPut("x", "2026-11", 2, DocSealer.seal(b, chain, DocKind.Stats, 3, null, now, "x".encodeToByteArray()))),
        )
        // 月の形・種類・古い一覧
        assertEquals(HouseholdStore.StatsResult.Rejected("bad_month"), statsPut(s, a, chain, "2026-13", 0))
        assertEquals(HouseholdStore.StatsResult.Rejected("bad_month"), statsPut(s, a, chain, "../x", 0))
        assertIs<HouseholdStore.StatsResult.Ok>(statsPut(s, a, chain, "2026-10.2", 0))
        assertEquals(
            HouseholdStore.StatsResult.Rejected("kind"),
            s.putStats(a.deviceId, RelayV2.StatsPut("x", "2026-09", 0, DocSealer.seal(a, chain, DocKind.Library, 1, null, now, "x".encodeToByteArray()))),
        )
        val older = verified(s.chainFrom(0).take(2))
        assertEquals(HouseholdStore.StatsResult.Rejected("stale_head"), statsPut(s, a, older, "2026-09", 0))
        // 差分: 持っている版と同じものは返さない
        assertEquals(3, s.statsSince(emptyMap()).blocks.size)
        assertEquals(listOf("2026-10.2", "2026-11"), s.statsSince(mapOf("${a.deviceId}/2026-11" to 1L, "${b.deviceId}/2026-11" to 1L)).blocks.map { it.month }.sorted())
        assertEquals(1, s.statsSince(mapOf("${a.deviceId}/2026-11" to 2L, "${a.deviceId}/2026-10.2" to 1L)).blocks.size)
        s.close()
        val restarted = store()
        assertEquals(3, restarted.statsSince(emptyMap()).blocks.size)
        assertEquals(2L, restarted.statsSince(emptyMap()).blocks.single { it.deviceId == a.deviceId && it.month == "2026-11" }.version)
    }

    @Test
    fun statsLimitsAnswerWithoutExecuting() {
        val s = HouseholdStore(File(dir, "limits.json"), listOf(a.publicKeyB64), nowMs = { now }, limits = HouseholdStore.StatsLimits(maxBlockChars = 6_000, maxGroupChars = 14_000, ratePerMinute = 3))
        val genesis = MemberChain.genesis(a, a.keys)
        s.createHousehold(a.deviceId, genesis)
        val chain = verified(listOf(genesis))
        assertEquals(HouseholdStore.StatsResult.Rejected("too_large"), statsPut(s, a, chain, "2026-01", 0, "y".repeat(10_000)))
        assertIs<HouseholdStore.StatsResult.Ok>(statsPut(s, a, chain, "2026-01", 0, "y".repeat(3_000)))
        assertIs<HouseholdStore.StatsResult.Ok>(statsPut(s, a, chain, "2026-02", 0, "y".repeat(3_000)))
        // 合計（暗号文の文字数）の上限
        assertEquals(HouseholdStore.StatsResult.Rejected("quota"), statsPut(s, a, chain, "2026-03", 0, "y".repeat(3_000)))
        // 同じ塊の書き直しは古い分を引いて数える
        assertIs<HouseholdStore.StatsResult.Ok>(statsPut(s, a, chain, "2026-01", 1, "y".repeat(3_000)))
        // 1 分あたりの回数
        assertEquals(HouseholdStore.StatsResult.Rejected("rate_limited"), statsPut(s, a, chain, "2026-02", 1))
        now += 61_000
        assertIs<HouseholdStore.StatsResult.Ok>(statsPut(s, a, chain, "2026-02", 1))
    }

    @Test
    fun aDbLeftEmptyByAnInterruptedMigrationIsMigratedAgain() {
        val (s, chain) = household()
        val persisted = RelayDb.open(HouseholdStore.dbFileOf(file)).use { it.load().persisted }
        val dir2 = Files.createTempDirectory("legacy").toFile()
        val legacy = File(dir2, "household.json")
        legacy.writeText(kotlinx.serialization.json.Json.encodeToString(Persisted.serializer(), persisted))
        // 途中で落ちた移行: 空の DB（表だけ）が残っている
        RelayDb.open(HouseholdStore.dbFileOf(legacy)).close()
        val migrated = HouseholdStore(legacy, listOf(a.publicKeyB64), nowMs = { now })
        assertEquals(s.storeId, migrated.storeId)
        assertEquals(3, migrated.chainFrom(0).size)
        assertEquals(chain.headSeq, 2L)
    }

    @Test
    fun resetBeforeMigrationRenamesTheJsonSoItDoesNotComeBack() {
        val dir2 = Files.createTempDirectory("legacy").toFile()
        val legacy = File(dir2, "household.json")
        legacy.writeText("{}")
        assertEquals("household deleted", HouseholdStore.reset(legacy, null))
        assertEquals(false, legacy.exists())
    }

    @Test
    fun statsGetIsRateLimitedAndCutAtTheReplyCap() {
        val s = HouseholdStore(File(dir, "gets.json"), listOf(a.publicKeyB64), nowMs = { now }, limits = HouseholdStore.StatsLimits(getsPerMinute = 2, maxGetChars = 8_000))
        val genesis = MemberChain.genesis(a, a.keys)
        s.createHousehold(a.deviceId, genesis)
        val chain = verified(listOf(genesis))
        for (m in listOf("2026-01", "2026-02", "2026-03")) assertIs<HouseholdStore.StatsResult.Ok>(statsPut(s, a, chain, m, 0, "y".repeat(3_000)))
        val page = s.statsSince(emptyMap())
        assertEquals(true, page.more)
        assertEquals(1, page.blocks.size)
        assertEquals(true, s.allowStatsGet(a.deviceId))
        assertEquals(true, s.allowStatsGet(a.deviceId))
        assertEquals(false, s.allowStatsGet(a.deviceId))
    }
}
