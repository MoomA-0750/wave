package xyz.mooma0750.wave.handoff.v2

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

/** StatsSync を、版の CAS だけをする中継（stats のところだけ）とつないで確かめる。 */
class StatsSyncTest {
    private var now = 1_000_000L
    private var store = "store-1"

    private class Peer(
        val device: TestDevice,
    ) {
        val storage = InMemoryStatsStorage()
        val inbox = ArrayDeque<RelayV2>()
        var subscribed = false
        var enabled = true
        var ids = 0
        lateinit var sync: StatsSync
    }

    private class Hub(
        val now: () -> Long,
    ) {
        val blocks = LinkedHashMap<Pair<String, String>, StatsBlock>()
        val peers = LinkedHashMap<String, Peer>()
        val puts = ArrayList<Pair<String, RelayV2.StatsPut>>()
        val gets = ArrayList<RelayV2.StatsGet>()

        /** null 以外を返すと、その返事だけを返して書かない。 */
        var reject: (String, RelayV2.StatsPut) -> RelayV2? = { _, _ -> null }

        fun handle(
            name: String,
            message: RelayV2,
        ) {
            val peer = peers.getValue(name)
            val from = peer.device.deviceId
            when (message) {
                is RelayV2.StatsGet -> {
                    gets += message
                    peer.subscribed = true
                    val fresh = blocks.values.filter { message.have["${it.deviceId}/${it.month}"] != it.version }
                    peer.inbox += RelayV2.Stats(fresh, done = true)
                }
                is RelayV2.StatsPut -> {
                    puts += from to message
                    if (message.doc.header.writerId != from) return run { peer.inbox += RelayV2.Error("writer_mismatch", message.requestId) }
                    reject(from, message)?.let { return run { peer.inbox += it } }
                    val current = blocks[from to message.month]
                    val version = current?.version ?: 0
                    if (version != message.expectVersion) {
                        peer.inbox += RelayV2.StatsConflict(message.requestId, message.month, current)
                        return
                    }
                    val block = StatsBlock(from, message.month, version + 1, message.doc, now())
                    blocks[from to message.month] = block
                    peer.inbox += RelayV2.StatsOk(message.requestId, message.month, version + 1)
                    peers.filter { it.key != name && it.value.subscribed }.forEach { it.value.inbox += RelayV2.Stats(listOf(block), done = true) }
                }
                else -> Unit
            }
        }

        fun run() {
            var guard = 0
            while (peers.values.any { it.inbox.isNotEmpty() }) {
                check(guard++ < 10_000) { "メッセージが止まらない" }
                for (p in peers.values.toList()) p.inbox.removeFirstOrNull()?.let(p.sync::onMessage)
            }
        }
    }

    private val hub = Hub { now }

    private fun peer(
        device: TestDevice,
        chain: VerifiedChain,
        storage: InMemoryStatsStorage? = null,
        name: String = device.deviceId,
    ): Peer {
        val p = Peer(device)
        if (storage != null) {
            p.storage.own.putAll(storage.own)
        }
        p.sync = StatsSync(device, device, { hub.handle(name, it); true }, { chain }, { store }, { now }, { "req-${name.take(4)}-${++p.ids}" }, p.storage, { p.enabled })
        hub.peers[name] = p
        return p
    }

    private fun twoDevices(): Triple<Peer, Peer, VerifiedChain> {
        val a = TestDevice()
        val b = TestDevice()
        val genesis = MemberChain.genesis(a, a.keys)
        val chain = listOf(genesis, MemberChain.add(a, listOf(genesis).verified(), b.keys)).verified()
        return Triple(peer(a, chain), peer(b, chain), chain)
    }

    private fun connect(vararg peers: Peer) {
        peers.forEach { it.sync.onConnected() }
        hub.run()
    }

    private fun entry(
        id: String,
        at: Long,
        device: String = "dev",
    ) = ListenEntry(id, device, "v-$id", "title $id", "artist", null, 200, at, 100, "youtube_music")

    private fun settle() {
        now += StatsSync.DEBOUNCE_MS
        hub.peers.values.forEach { it.sync.tick() }
        hub.run()
    }

    @Test
    fun twoDevicesConvergePerBlock() {
        val (a, b, _) = twoDevices()
        connect(a, b)
        a.storage.add(entry("a1", JAN))
        a.storage.add(entry("a2", FEB))
        a.sync.notifyChanged()
        b.storage.add(entry("b1", JAN + 5))
        b.sync.notifyChanged()
        settle()
        assertEquals(listOf("a1", "a2", "b1"), a.storage.all().map { it.id }.sorted())
        assertEquals(listOf("a1", "a2", "b1"), b.storage.all().map { it.id }.sorted())
        // 塊は端末ごと・月ごと
        assertEquals(setOf(a.device.deviceId to "2026-01", a.device.deviceId to "2026-02", b.device.deviceId to "2026-01"), hub.blocks.keys)
        // 同じ中身は書き直さない
        val puts = hub.puts.size
        a.sync.notifyChanged()
        settle()
        assertEquals(puts, hub.puts.size)
    }

    @Test
    fun remoteBlockIsReplacedNotAppended() {
        val (a, b, _) = twoDevices()
        connect(a, b)
        a.storage.add(entry("a1", JAN))
        a.storage.add(entry("a2", JAN + 1))
        a.sync.notifyChanged()
        settle()
        assertEquals(listOf("a1", "a2"), b.storage.all().map { it.id })
        // A が 1 件消して入れ替える → B からも消える
        a.storage.remove("a1")
        a.storage.add(entry("a3", JAN + 2))
        a.sync.notifyChanged()
        settle()
        assertEquals(listOf("a2", "a3"), b.storage.all().map { it.id })
        assertEquals(2L, hub.blocks.getValue(a.device.deviceId to "2026-01").version)
    }

    @Test
    fun clearingAdvancesTheBlockWithAnEmptyOne() {
        val (a, b, _) = twoDevices()
        connect(a, b)
        a.storage.add(entry("a1", JAN))
        a.sync.notifyChanged()
        settle()
        assertEquals(1, b.storage.all().size)
        a.storage.clear()
        a.sync.notifyChanged()
        settle()
        assertEquals(0, b.storage.all().size)
        assertEquals(2L, hub.blocks.getValue(a.device.deviceId to "2026-01").version)
        // 再起動して覚えていた版から続けても、空のまま食い違わない
        val again = a.storage
        val puts = hub.puts.size
        a.sync.onConnected()
        hub.run()
        assertEquals(puts, hub.puts.size)
        assertEquals(0, again.own.size)
    }

    @Test
    fun aConflictIsOpenedAndMergedBeforeRewriting() {
        val (a, b, chain) = twoDevices()
        connect(a, b)
        // 同じ端末の別の書き手（データを失う前の自分）が、先に版 1 を書いていた
        val body = StatsBody(month = "2026-01", entries = listOf(entry("old", JAN)))
        val doc = DocSealer.seal(a.device, chain, DocKind.Stats, 1, null, now, ConnectJson.json.encodeToString(StatsBody.serializer(), body).encodeToByteArray())
        hub.blocks[a.device.deviceId to "2026-01"] = StatsBlock(a.device.deviceId, "2026-01", 1, doc, now)
        a.storage.add(entry("new", JAN + 1))
        a.sync.notifyChanged()
        settle()
        assertEquals(setOf("old", "new"), a.storage.own.keys)
        val stored = hub.blocks.getValue(a.device.deviceId to "2026-01")
        assertTrue(stored.version >= 2)
        assertEquals(setOf("old", "new"), b.storage.all().map { it.id }.toSet())
    }

    @Test
    fun aFreshDeviceRestoresItsOwnBlockBeforeWriting() {
        val (a, b, chain) = twoDevices()
        connect(a, b)
        a.storage.add(entry("a1", JAN))
        a.sync.notifyChanged()
        settle()
        // A のデータが失われた（同じ鍵のまま、保存だけ空）
        val reborn = peer(a.device, chain, name = "A-reborn")
        reborn.sync.onConnected()
        reborn.storage.add(entry("a2", JAN + 1))
        reborn.sync.notifyChanged()
        hub.run()
        settle()
        assertEquals(setOf("a1", "a2"), reborn.storage.own.keys)
        assertEquals(setOf("a1", "a2"), b.storage.all().map { it.id }.toSet())
    }

    @Test
    fun rateLimitedResumesAfter61Seconds() {
        val (a, b, _) = twoDevices()
        connect(a, b)
        var limited = true
        hub.reject = { _, put -> if (limited) RelayV2.Error("rate_limited", put.requestId) else null }
        a.storage.add(entry("a1", JAN))
        a.sync.notifyChanged()
        settle()
        assertEquals(1, hub.puts.size)
        assertEquals("rate_limited", a.sync.lastProblem)
        limited = false
        now += 60_000
        a.sync.tick()
        hub.run()
        assertEquals(1, hub.puts.size, "61 秒たつ前に書き直した")
        now += 2_000
        a.sync.tick()
        hub.run()
        assertEquals(2, hub.puts.size)
        assertEquals(1, b.storage.all().size)
    }

    @Test
    fun tooLargeStopsThatBlockWithoutLooping() {
        val (a, b, _) = twoDevices()
        connect(a, b)
        hub.reject = { _, put -> RelayV2.Error("too_large", put.requestId) }
        a.storage.add(entry("a1", JAN))
        a.sync.notifyChanged()
        settle()
        settle()
        assertEquals(1, hub.puts.size)
        assertEquals(setOf("2026-01"), a.sync.blockedKeys)
    }

    @Test
    fun aDifferentStoreIdMakesTheDeviceForgetItsVersions() {
        val (a, b, _) = twoDevices()
        connect(a, b)
        a.storage.add(entry("a1", JAN))
        a.sync.notifyChanged()
        settle()
        assertEquals(setOf("store-1"), a.storage.syncRows().map { it.storeId }.toSet())
        // 中継が作り直された（新しい保存。塊は無い）
        hub.blocks.clear()
        store = "store-2"
        hub.gets.clear()
        a.sync.onConnected()
        assertEquals(emptyMap(), hub.gets.single().have)
        hub.run()
        // 覚えていた版（1）のまま書かず、0 から書き直す
        assertEquals(1L, hub.blocks.getValue(a.device.deviceId to "2026-01").version)
        assertEquals(setOf("store-2"), a.storage.syncRows().map { it.storeId }.toSet())
    }

    @Test
    fun blocksWhoseHeaderOrBodyDoNotMatchAreDropped() {
        val (a, b, chain) = twoDevices()
        connect(a, b)
        fun seal(
            writer: TestDevice,
            kind: DocKind,
            month: String,
            version: Long = 1,
        ) = DocSealer.seal(writer, chain, kind, version, null, now, ConnectJson.json.encodeToString(StatsBody.serializer(), StatsBody(month = month, entries = listOf(entry("x", JAN)))).encodeToByteArray())

        // 中継が月を入れ替えた（本文の月と塊の月が違う）
        a.sync.onMessage(RelayV2.Stats(listOf(StatsBlock(b.device.deviceId, "2026-02", 1, seal(b.device, DocKind.Stats, "2026-01"), now))))
        assertEquals("body", a.sync.lastProblem)
        // 種類が違う・書き手が違う・版が違う
        a.sync.onMessage(RelayV2.Stats(listOf(StatsBlock(b.device.deviceId, "2026-01", 1, seal(b.device, DocKind.Library, "2026-01"), now))))
        assertEquals("header", a.sync.lastProblem)
        a.sync.onMessage(RelayV2.Stats(listOf(StatsBlock(b.device.deviceId, "2026-01", 3, seal(b.device, DocKind.Stats, "2026-01", version = 2), now))))
        assertEquals("header", a.sync.lastProblem)
        assertEquals(0, a.storage.all().size)
        // 正しいものは入る。古い版は捨てる
        a.sync.onMessage(RelayV2.Stats(listOf(StatsBlock(b.device.deviceId, "2026-01", 2, seal(b.device, DocKind.Stats, "2026-01", version = 2), now))))
        assertEquals(1, a.storage.all().size)
        a.sync.onMessage(RelayV2.Stats(listOf(StatsBlock(b.device.deviceId, "2026-01", 1, seal(b.device, DocKind.Stats, "2026-01"), now))))
        assertNotNull(a.storage.remote[b.device.deviceId to "2026-01"])
    }

    @Test
    fun disabledSyncSendsNothing() {
        val (a, b, _) = twoDevices()
        a.enabled = false
        a.storage.add(entry("a1", JAN))
        a.sync.onConnected()
        a.sync.notifyChanged()
        settle()
        assertEquals(0, hub.gets.size)
        assertEquals(0, hub.puts.size)
        assertEquals(0, b.storage.all().size)
    }

    @Test
    fun aBlockThatGrowsTooBigIsSplitIntoParts() {
        val big = (0 until 4000).map { ListenEntry("id-$it", "dev", "v$it", "t".repeat(60), "a".repeat(60), "b".repeat(60), 200, JAN + it, 100, "youtube_music") }
        val chunks = StatsSync.chunk(big)
        assertTrue(chunks.size > 1)
        assertEquals(big, chunks.flatten())
        val (a, b, _) = twoDevices()
        connect(a, b)
        big.forEach { a.storage.add(it) }
        a.sync.notifyChanged()
        // 1 本ずつ返事を待って書く（キーは 月、月.1、…）
        settle()
        assertEquals(chunks.size, hub.blocks.keys.count { it.first == a.device.deviceId })
        assertTrue(hub.blocks.keys.any { it.second == "2026-01.1" })
        assertEquals(4000, b.storage.all().size)
    }

    @Test
    fun monthIsUtc() {
        assertEquals("2026-01", StatsSync.monthOf(JAN))
        assertEquals("2025-12", StatsSync.monthOf(JAN - 1))
        assertEquals("2026-02", StatsSync.monthOf(FEB))
    }


    private companion object {
        const val JAN = 1_767_225_600_000L // 2026-01-01T00:00:00Z
        const val FEB = 1_769_904_000_000L // 2026-02-01T00:00:00Z
    }
}
