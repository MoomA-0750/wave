package xyz.mooma0750.wave.handoff.v2

import xyz.mooma0750.wave.handoff.crypto.WaveCrypto
import java.util.Base64

/** 同期の記録 1 行。blockDevice は塊を書いた端末（Connect の端末 ID）、blockKey は `YYYY-MM[.N]`。 */
data class SyncRow(
    val blockDevice: String,
    val blockKey: String,
    val version: Long,
    val contentHash: String?,
    val storeId: String?,
    val membersHash: String?,
)

/** StatsSync が使う保存の窓口（Android は SQLite が実装する。試験では [InMemoryStatsStorage]）。呼ぶ側は 1 本の流れから呼ぶ。 */
interface IStatsStorage {
    /** 手元の記録が変わった月（`YYYY-MM`、UTC）を取り出す（取り出すと空になる）。 */
    fun takeChangedMonths(): Collection<String>

    /** 自分の記録がある全ての月を「変わった」にする。 */
    fun markAllChanged()

    fun ownMonths(): List<String>

    /** 自分が書いた記録（listens）の、その月ぶん。古い順（playedAtMs, id）。 */
    fun ownEntries(month: String): List<ListenEntry>

    fun syncRows(): List<SyncRow>

    fun setSync(row: SyncRow)

    fun forgetSync()

    /** ほかの端末の塊を丸ごと置き換える（消した・入れ替えた行も伝わる）。 */
    fun replaceRemote(
        blockDevice: String,
        blockKey: String,
        entries: List<ListenEntry>,
    )

    /** 中継にあった自分の塊の記録を、まだ手元に無いものだけ足す（端末のデータを失った後の復元）。足した件数。変更の印は付けない。 */
    fun mergeOwn(entries: List<ListenEntry>): Int
}

/** 試験用のメモリ実装（Windows の ListenDb と同じ決まり）。 */
class InMemoryStatsStorage : IStatsStorage {
    val own = LinkedHashMap<String, ListenEntry>()
    val remote = HashMap<Pair<String, String>, List<ListenEntry>>()
    private val rows = LinkedHashMap<Pair<String, String>, SyncRow>()
    private val changed = LinkedHashSet<String>()

    /** 自分の記録を足す。足したか。 */
    fun add(entry: ListenEntry): Boolean {
        if (entry.id in own) return false
        own[entry.id] = entry
        changed += StatsSync.monthOf(entry.playedAtMs)
        return true
    }

    fun remove(id: String) {
        val e = own.remove(id) ?: return
        changed += StatsSync.monthOf(e.playedAtMs)
    }

    fun clear() {
        own.values.forEach { changed += StatsSync.monthOf(it.playedAtMs) }
        own.clear()
    }

    /** 自分の記録とほかの端末の塊の記録（同じ ID は自分のものを残す）。古い順。 */
    fun all(): List<ListenEntry> = (own.values + remote.values.flatten().filter { it.id !in own }).distinctBy { it.id }.sortedWith(compareBy({ it.playedAtMs }, { it.id }))

    override fun takeChangedMonths(): Collection<String> = changed.toList().also { changed.clear() }

    override fun markAllChanged() {
        changed += ownMonths()
    }

    override fun ownMonths(): List<String> = own.values.map { StatsSync.monthOf(it.playedAtMs) }.distinct().sorted()

    override fun ownEntries(month: String): List<ListenEntry> = own.values.filter { StatsSync.monthOf(it.playedAtMs) == month }.sortedWith(compareBy({ it.playedAtMs }, { it.id }))

    override fun syncRows(): List<SyncRow> = rows.values.toList()

    override fun setSync(row: SyncRow) {
        rows[row.blockDevice to row.blockKey] = row
    }

    override fun forgetSync() = rows.clear()

    override fun replaceRemote(
        blockDevice: String,
        blockKey: String,
        entries: List<ListenEntry>,
    ) {
        remote[blockDevice to blockKey] = entries.distinctBy { it.id }
    }

    override fun mergeOwn(entries: List<ListenEntry>): Int = entries.count { if (it.id in own) false else { own[it.id] = it; true } }
}

/**
 * 聴取ログを、中継のグループの端末の間で合わせる（ADR-0018、設計は docs/relay-sqlite-stats-design.md。Windows の StatsSync.cs と同じ流れ）。
 * 自分の記録を月ごとの塊にして、自分の塊にだけ版の CAS で書く。ほかの端末の塊は、開いて塊ごと置き換える。
 * 書き込みは 1 本ずつ。呼ぶ側は ConnectClient と同じ 1 本の流れから呼ぶ（スレッドをまたがない）。
 */
class StatsSync(
    private val signer: DeviceSigner,
    private val opener: KxOpener,
    private val send: (RelayV2) -> Boolean,
    /** 検証した今の一覧（無ければ書かない・開かない）。 */
    private val chain: () -> VerifiedChain?,
    /** 中継の保存の ID（ConnectClient が受け入れたもの）。 */
    private val storeId: () -> String?,
    private val epochMs: () -> Long,
    private val newId: () -> String,
    private val storage: IStatsStorage,
    /** 設定「聴取ログをほかの端末と同期」。切れていれば stats_get も送らない。 */
    private val enabled: () -> Boolean,
) {
    private class Queued(
        val plain: ByteArray,
        val hash: String,
    )

    private val me = signer.deviceId
    private val versions = HashMap<String, Long>()
    private val pendingMonths = LinkedHashSet<String>()
    private val queue = HashMap<String, Queued>()
    private val blocked = HashSet<String>()
    private val conflicts = HashMap<String, Int>()
    private val deferred = ArrayList<StatsBlock>()
    private var synced = false
    private var fullScan = false
    private var inflight: String? = null
    private var inflightKey: String? = null
    private var inflightItem: Queued? = null
    private var dueAt: Long? = null
    private var retryAt = 0L

    /** ほかの端末の塊が手元に入った（統計の画面を更新する）。 */
    var onRemoteChanged: () -> Unit = {}

    /** 直近に断られた・開けなかった理由（記録用。値は含めない）。 */
    var lastProblem: String? = null
        private set

    /** 書き込みを断られて止めた塊（大きすぎる・容量。設定画面に出す）。 */
    val blockedKeys: Set<String> get() = blocked

    fun ownsRequest(requestId: String?): Boolean = requestId != null && requestId == inflight

    /** つながった（welcome の後）。持っている版を知らせて、違うものを頼む。 */
    fun onConnected() {
        synced = false
        inflight = null
        if (!enabled()) return
        val sid = storeId() ?: return
        versions.clear()
        var rows = storage.syncRows()
        // 中継の保存が作り直された（storeId が違う）: 覚えていた版を捨てる（覚えた版のまま書くと食い違いが回り続ける）
        if (rows.any { it.storeId != null && it.storeId != sid }) {
            storage.forgetSync()
            rows = emptyList()
        }
        for (r in rows) versions["${r.blockDevice}/${r.blockKey}"] = r.version
        blocked.clear()
        conflicts.clear()
        queue.clear()
        fullScan = true
        send(RelayV2.StatsGet(HashMap(versions)))
    }

    fun onDisconnected() {
        synced = false
        inflight = null
    }

    /** 一覧が新しくなった（端末の追加・取り外し）。開けずにいた塊を開き直し、自分の塊を包み直す。 */
    fun onChainUpdated() {
        val waiting = deferred.toList()
        deferred.clear()
        for (block in waiting) adopt(block)
        fullScan = true
        queue.clear()
        flush()
    }

    /** 手元の記録が変わった。しばらくまとめてから書く。 */
    fun notifyChanged() {
        dueAt = epochMs() + DEBOUNCE_MS
    }

    /** 時間待ちの処理（まとめ書き・断られた後の再開）。定期的に呼ぶ。 */
    fun tick() {
        val now = epochMs()
        val due = dueAt
        if (due != null && now >= due) {
            dueAt = null
            flush()
        } else if (retryAt != 0L && now >= retryAt) {
            retryAt = 0
            flush()
        }
    }

    /** アプリを閉じる前など: 待たずに今書く。 */
    fun flushNow() {
        dueAt = null
        flush()
    }

    fun onMessage(message: RelayV2) {
        when (message) {
            is RelayV2.Stats -> {
                for (block in message.blocks) adopt(block)
                if (!synced && message.done) {
                    if (message.more) {
                        send(RelayV2.StatsGet(HashMap(versions)))
                    } else {
                        synced = true
                        flush()
                    }
                }
            }
            is RelayV2.StatsOk -> {
                val key = inflightKey ?: return
                if (message.requestId != inflight) return
                versions["$me/$key"] = message.version
                storage.setSync(SyncRow(me, key, message.version, inflightItem?.hash, storeId(), membersHash()))
                clear()
                flush()
            }
            is RelayV2.StatsConflict -> {
                val key = inflightKey ?: return
                if (message.requestId != inflight) return
                val item = inflightItem
                clear()
                conflicts[key] = (conflicts[key] ?: 0) + 1
                val latest = message.latest
                if (conflicts[key]!! > 3) {
                    blocked += key
                } else if (latest != null) {
                    // 中継の版が覚えていた版より古くても（中継が巻き戻った）、中継の言う版に合わせる
                    versions.remove("$me/$key")
                    adopt(latest)
                } else {
                    // 中継にこの塊が無い（失った）: 0 から同じものを書き直す（手元の記録の印の中身が同じでも書く）
                    versions["$me/$key"] = 0
                    if (item != null) queue[key] = item
                }
                flush()
            }
            is RelayV2.Error -> {
                val key = inflightKey ?: return
                if (message.requestId != inflight) return
                lastProblem = message.code
                // 回数の上限は待ってやり直す。それ以外（大きすぎる・容量・形）は、この接続では書き直さない
                if (message.code == "rate_limited") {
                    retryAt = epochMs() + RETRY_MS
                    inflightItem?.let { queue[key] = it }
                } else {
                    blocked += key
                }
                clear()
                flush()
            }
            else -> Unit
        }
    }

    private fun clear() {
        inflight = null
        inflightKey = null
        inflightItem = null
    }

    private fun membersHash(): String = hash((chain()?.members?.keys ?: emptySet<String>()).sorted().joinToString(",").encodeToByteArray())

    private fun hash(bytes: ByteArray): String = b64.encodeToString(WaveCrypto.sha256(bytes))

    /** 中継の塊を開いて取り込む。古い版・開けない・見出しや本文が合わないものは捨てる。 */
    private fun adopt(block: StatsBlock) {
        val key = "${block.deviceId}/${block.month}"
        val known = versions[key]
        if (known != null && block.version <= known) return
        val current =
            chain() ?: run {
                deferred += block
                lastProblem = "no_chain"
                return
            }
        val opened =
            when (val result = DocSealer.open(block.doc, current, opener)) {
                is DocOpen.Ok -> result
                is DocOpen.NeedChain -> {
                    deferred += block
                    lastProblem = "need_chain"
                    return
                }
                is DocOpen.Fork -> {
                    lastProblem = "fork"
                    return
                }
                is DocOpen.Rejected -> {
                    lastProblem = result.reason
                    return
                }
            }
        // 中継が付ける deviceId・month・version は署名されていないので、署名された見出しと本文で確かめる
        if (opened.header.kind != DocKind.Stats || opened.header.writerId != block.deviceId || opened.header.version != block.version) {
            lastProblem = "header"
            return
        }
        val body = runCatching { ConnectJson.json.decodeFromString(StatsBody.serializer(), opened.plaintext.decodeToString()) }.getOrNull()
        if (body == null || body.v != 1 || body.month != block.month) {
            lastProblem = "body"
            return
        }
        val entries = body.entries.filter { it.id.isNotEmpty() }
        val sid = storeId()
        versions[key] = block.version
        if (block.deviceId == me) {
            // 自分の塊が中継にあった（端末のデータを失った後・別の書き手に追い越された）: 手元に無い記録を足してから、合わせて書き直す
            storage.mergeOwn(entries)
            storage.setSync(SyncRow(me, block.month, block.version, hash(opened.plaintext), sid, null))
            fullScan = true
            queue.clear()
        } else {
            storage.replaceRemote(block.deviceId, block.month, entries)
            storage.setSync(SyncRow(block.deviceId, block.month, block.version, null, sid, null))
        }
        onRemoteChanged()
    }

    /** 書く必要のある塊（キー → 本文）を集める。 */
    private fun collect() {
        pendingMonths += storage.takeChangedMonths()
        val rows = storage.syncRows().filter { it.blockDevice == me }.associateBy { it.blockKey }
        if (fullScan) {
            fullScan = false
            pendingMonths += storage.ownMonths()
            for (r in rows.values) pendingMonths += monthOfKey(r.blockKey)
        }
        if (pendingMonths.isEmpty()) return
        val members = membersHash()
        for (month in pendingMonths.toList()) {
            val chunks = chunk(storage.ownEntries(month))
            val live = HashSet<String>()
            for (part in 0 until minOf(chunks.size, MAX_PARTS)) {
                val key = keyOf(month, part)
                live += key
                val plain = encode(key, chunks[part])
                val h = hash(plain)
                val row = rows[key]
                if (row != null && row.contentHash == h && row.membersHash == members) continue
                queue[key] = Queued(plain, h)
            }
            // 前は書いたが今は空になった塊（消した・入れ替えた）は、空の塊で書き直す（ほかの端末も消える）
            for ((key, row) in rows) {
                if (monthOfKey(key) != month || key in live) continue
                val plain = encode(key, emptyList())
                val h = hash(plain)
                if (row.contentHash == h && row.membersHash == members) continue
                queue[key] = Queued(plain, h)
            }
            pendingMonths.remove(month)
        }
    }

    private fun encode(
        key: String,
        entries: List<ListenEntry>,
    ): ByteArray = ConnectJson.json.encodeToString(StatsBody.serializer(), StatsBody(month = key, entries = entries)).encodeToByteArray()

    /** 手元に中継より新しいものがあれば、次の 1 本を書く。 */
    private fun flush() {
        if (!enabled() || !synced || inflight != null || storeId() == null) return
        if (retryAt > epochMs()) return
        val current = chain() ?: return
        if (me !in current.members) return
        collect()
        for (key in queue.keys.filter { it !in blocked }.sorted()) {
            val item = queue[key] ?: continue
            if (item.plain.size > DocSealer.MAX_PLAINTEXT) {
                // 1 つの塊に収まらない（本文の上限）。この接続では書かない
                blocked += key
                lastProblem = "too_large"
                queue.remove(key)
                continue
            }
            val version = versions["$me/$key"] ?: 0
            val requestId = newId()
            val doc = DocSealer.seal(signer, current, DocKind.Stats, version + 1, null, epochMs(), item.plain)
            if (!send(RelayV2.StatsPut(requestId, key, version, doc))) return
            inflight = requestId
            inflightKey = key
            inflightItem = item
            queue.remove(key)
            return
        }
    }

    companion object {
        /** 1 つの塊の本文の目安の大きさ（バイト）。超える月は `YYYY-MM.N` に分ける（平文の上限は 1MB）。 */
        const val CHUNK_BYTES = 500_000

        /** 記録してから書くまで待つ（まとめ書き）。 */
        const val DEBOUNCE_MS = 30_000L

        /** rate_limited の後に再開するまで待つ（中継の 1 分の窓より少し長く）。 */
        const val RETRY_MS = 61_000L

        private const val MAX_PARTS = 100

        private val b64 = Base64.getUrlEncoder().withoutPadding()

        /** UTC の月（`YYYY-MM`）。 */
        fun monthOf(playedAtMs: Long): String {
            val date = java.time.Instant.ofEpochMilli(playedAtMs).atOffset(java.time.ZoneOffset.UTC)
            return "%04d-%02d".format(date.year, date.monthValue)
        }

        private fun monthOfKey(key: String): String = key.substringBefore('.')

        private fun keyOf(
            month: String,
            part: Int,
        ): String = if (part == 0) month else "$month.$part"

        /** 1 つの月の記録を、本文が大きくなりすぎない塊に分ける。 */
        fun chunk(entries: List<ListenEntry>): List<List<ListenEntry>> {
            val chunks = ArrayList<List<ListenEntry>>()
            var current = ArrayList<ListenEntry>()
            var bytes = 0L
            for (e in entries) {
                val size = 160L + 3L * (e.id.length + e.videoId.length + e.title.length + e.artist.length + (e.album?.length ?: 0) + e.deviceId.length + e.source.length)
                if (current.isNotEmpty() && bytes + size > CHUNK_BYTES) {
                    chunks += current
                    current = ArrayList()
                    bytes = 0
                }
                current += e
                bytes += size
            }
            if (current.isNotEmpty()) chunks += current
            return chunks
        }
    }
}
