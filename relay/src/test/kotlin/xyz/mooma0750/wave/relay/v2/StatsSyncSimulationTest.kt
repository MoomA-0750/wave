package xyz.mooma0750.wave.relay.v2

import xyz.mooma0750.wave.handoff.v2.ChainVerification
import xyz.mooma0750.wave.handoff.v2.ConnectClient
import xyz.mooma0750.wave.handoff.v2.ListenEntry
import xyz.mooma0750.wave.handoff.v2.MemberChain
import xyz.mooma0750.wave.handoff.v2.RelayV2
import xyz.mooma0750.wave.handoff.v2.Role
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/** 聴取ログの同期（ADR-0018）を、本物のグループの状態（HouseholdStore）・振り分け（HouseholdRouter）と ConnectClient でつないで確かめる。 */
class StatsSyncSimulationTest {
    private var now = 1_000_000L
    private lateinit var relay: FakeRelay
    private val a = SimDevice("A", { relay }, { now }, withStats = true)
    private val b = SimDevice("B", { relay }, { now }, withStats = true)
    private val pc = SimDevice("PC", { relay }, { now }, role = Role.Controller, withStats = true)

    private fun setUp(limits: HouseholdStore.StatsLimits = HouseholdStore.StatsLimits()) {
        relay = FakeRelay(listOf(a.publicKeyB64), nowMs = { now })
        if (limits != HouseholdStore.StatsLimits()) {
            relay.store.close()
            relay.store = HouseholdStore(relay.file, listOf(a.publicKeyB64), { now }, limits)
        }
        val genesis = MemberChain.genesis(a, a.keys)
        relay.store.createHousehold(a.deviceId, genesis)
        a.client.beginCreateHousehold()
        val genesisInfo = ConnectClient.JoinInfo(MemberChain.hash(genesis), 0, MemberChain.hash(genesis), relay.store.storeId, 0, 0)
        listOf(b, pc).forEach { it.client.expectJoin(genesisInfo, a.deviceId) }
        var records = listOf(genesis)
        for (device in listOf(b, pc)) {
            val chain = (MemberChain.verify(records) as ChainVerification.Ok).chain
            val add = MemberChain.add(a, chain, device.keys)
            relay.store.append(a.deviceId, add)
            records = records + add
        }
        a.connect()
        b.connect()
        relay.run()
    }

    private fun entry(
        id: String,
        at: Long,
    ) = ListenEntry(id, "dev", "v-$id", "title $id", "artist", null, 200, at, 100, "youtube_music")

    /** 30 秒のまとめ書きを待って、届くものを全部届ける。 */
    private fun settle() {
        repeat(3) {
            now += 30_000
            listOf(a, b, pc).filter { relay.isConnected(it.deviceId) }.forEach { it.client.tick() }
            relay.run()
        }
    }

    /** 中継が預かっている塊（端末・月・版）。 */
    private fun blocks() = relay.store.statsSince(emptyMap()).blocks.map { Triple(it.deviceId, it.month, it.version) }

    private fun ids(device: SimDevice) = device.stats.all().map { it.id }.sorted()

    @Test
    fun twoDevicesEndUpWithTheSameListens() {
        setUp()
        a.stats.add(entry("a1", JAN))
        a.stats.add(entry("a2", FEB))
        a.client.stats!!.notifyChanged()
        b.stats.add(entry("b1", JAN + 1))
        b.client.stats!!.notifyChanged()
        settle()
        assertEquals(listOf("a1", "a2", "b1"), ids(a))
        assertEquals(listOf("a1", "a2", "b1"), ids(b))
        assertEquals(3, blocks().size)
    }

    @Test
    fun aDeviceThatJoinsLaterGetsEverythingAndControllersWriteToo() {
        setUp()
        a.stats.add(entry("a1", JAN))
        a.client.stats!!.notifyChanged()
        settle()
        pc.stats.add(entry("p1", JAN + 2))
        pc.client.stats!!.notifyChanged()
        pc.connect()
        relay.run()
        settle()
        assertEquals(listOf("a1", "p1"), ids(pc))
        assertEquals(listOf("a1", "p1"), ids(a))
        assertEquals(listOf("a1", "p1"), ids(b))
    }

    @Test
    fun removalAndEraseReachTheOtherDevice() {
        setUp()
        a.stats.add(entry("a1", JAN))
        a.stats.add(entry("a2", JAN + 1))
        a.client.stats!!.notifyChanged()
        settle()
        assertEquals(listOf("a1", "a2"), ids(b))
        a.stats.remove("a1")
        a.client.stats!!.notifyChanged()
        settle()
        assertEquals(listOf("a2"), ids(b))
        a.stats.clear()
        a.client.stats!!.notifyChanged()
        settle()
        assertEquals(emptyList(), ids(b))
        assertEquals(3L, blocks().single { it.third > 0 }.third)
    }

    @Test
    fun aDeviceThatWasOfflineCatchesUpWithOnlyTheDifference() {
        setUp()
        a.stats.add(entry("a1", JAN))
        a.client.stats!!.notifyChanged()
        settle()
        b.disconnect()
        a.stats.add(entry("a2", FEB))
        a.client.stats!!.notifyChanged()
        settle()
        assertEquals(listOf("a1"), ids(b))
        var blocksSent = 0
        relay.drop = { _, message ->
            if (message is RelayV2.Stats) blocksSent += message.blocks.size
            false
        }
        b.connect()
        relay.run()
        assertEquals(listOf("a1", "a2"), ids(b))
        // 持っている版を知らせるので、返ってくるのは新しい塊（2 月）だけ
        assertEquals(1, blocksSent)
    }

    @Test
    fun rateLimitedWritesResumeAfterAMinute() {
        setUp(HouseholdStore.StatsLimits(ratePerMinute = 1))
        a.stats.add(entry("a1", JAN))
        a.stats.add(entry("a2", FEB))
        a.client.stats!!.notifyChanged()
        now += 30_000
        a.client.tick()
        relay.run()
        // 2 つ目の塊は断られた（1 分に 1 回）。待っている間は書き直さない
        assertEquals(1, blocks().count { it.third > 0 })
        assertEquals("rate_limited", a.client.stats!!.lastProblem)
        assertEquals(listOf("a1"), ids(b))
        now += 62_000
        a.client.tick()
        relay.run()
        assertEquals(2, blocks().count { it.third > 0 })
        assertEquals(listOf("a1", "a2"), ids(b))
    }

    @Test
    fun aRebuiltRelayIsWrittenFromTheStartWithoutLooping() {
        setUp()
        a.stats.add(entry("a1", JAN))
        a.client.stats!!.notifyChanged()
        settle()
        assertEquals(listOf("a1"), ids(b))
        // 中継の統計だけが失われた（同じ保存のまま）
        relay.store.close()
        java.sql.DriverManager.getConnection("jdbc:sqlite:${HouseholdStore.dbFileOf(relay.file).absolutePath}").use { c ->
            c.createStatement().use { it.executeUpdate("DELETE FROM stats_blocks") }
        }
        relay.store = HouseholdStore(relay.file, listOf(a.publicKeyB64), { now })
        var puts = 0
        relay.dropIncoming = { _, message ->
            if (message is RelayV2.StatsPut) puts++
            false
        }
        // 覚えた版（1）で書くと食い違う。つなぎ直すと中継に無いと分かるので、版 0 から書き直す（食い違いを待たずに済む）
        a.disconnect()
        a.connect()
        relay.run()
        a.stats.add(entry("a2", JAN + 1))
        a.client.stats!!.notifyChanged()
        settle()
        assertTrue(puts <= 3, "書き込みが回り続けている puts=$puts")
        // 中継に塊ができ直した（版は 0 から数え直し）。同じ保存のまま版だけが巻き戻る作りはここでは扱わない（本物は storeId が変わる）
        assertEquals(listOf(Triple(a.deviceId, "2026-01", 1L)), blocks())
    }

    @Test
    fun oldClientsThatNeverAskGetNoStatsMessages() {
        setUp()
        val seen = ArrayList<RelayV2>()
        relay.connect("not-member") { seen += it }
        a.stats.add(entry("a1", JAN))
        a.client.stats!!.notifyChanged()
        settle()
        assertTrue(seen.none { it is RelayV2.Stats })
    }

    private companion object {
        const val JAN = 1_767_225_600_000L
        const val FEB = 1_769_904_000_000L
    }
}
