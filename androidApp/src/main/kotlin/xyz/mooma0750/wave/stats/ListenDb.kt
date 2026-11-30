package xyz.mooma0750.wave.stats

import java.io.File
import java.util.UUID
import kotlinx.serialization.json.Json
import xyz.mooma0750.wave.core.stats.ListenEntry
import xyz.mooma0750.wave.core.stats.ListenLog
import xyz.mooma0750.wave.core.stats.ListenStats
import xyz.mooma0750.wave.core.stats.SpotifyHistoryImport
import xyz.mooma0750.wave.handoff.v2.IStatsStorage
import xyz.mooma0750.wave.handoff.v2.StatsSync
import xyz.mooma0750.wave.handoff.v2.SyncRow

/**
 * この端末の聴取ログの保存（SQLite、ADR-0018。Windows の ListenDb と同じ作り）。記録の追加は 1 行の INSERT で、全体を書き直さない。
 * 自分が書いた記録（listens）と、ほかの端末の塊から来た記録（remote_listens。塊ごとに丸ごと置き換える）を分けて持つ。
 * 中継との同期の窓口（[IStatsStorage]）も兼ねる。呼ぶのはどのスレッドからでもよい（1 つずつ順に実行する）。
 *
 * 前の保存（listens.jsonl・listen_device_id）は、初回に全件を 1 つのトランザクションで移して `.migrated` に改名する。
 * 「移行済み」の印（meta.ready）は最後に入れるので、途中で落ちたら次の起動でやり直す。
 */
class ListenDb(
    private val sql: ListenSql,
    legacyJsonl: File? = null,
    legacyDeviceFile: File? = null,
) : IStatsStorage {
    private val gate = Any()
    private val changedMonths = LinkedHashSet<String>()

    val deviceId: String

    init {
        sql.exec("CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL)")
        sql.exec(
            "CREATE TABLE IF NOT EXISTS listens(id TEXT PRIMARY KEY, device_id TEXT NOT NULL, video_id TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT, " +
                "duration INTEGER, played_at_ms INTEGER NOT NULL, listened_s INTEGER NOT NULL, source TEXT NOT NULL, month TEXT NOT NULL)",
        )
        sql.exec("CREATE INDEX IF NOT EXISTS listens_month ON listens(month)")
        sql.exec(
            "CREATE TABLE IF NOT EXISTS remote_listens(block_device TEXT NOT NULL, block_key TEXT NOT NULL, id TEXT NOT NULL, device_id TEXT NOT NULL, video_id TEXT NOT NULL, " +
                "title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT, duration INTEGER, played_at_ms INTEGER NOT NULL, listened_s INTEGER NOT NULL, source TEXT NOT NULL, " +
                "PRIMARY KEY(block_device, block_key, id))",
        )
        sql.exec("CREATE INDEX IF NOT EXISTS remote_listens_id ON remote_listens(id)")
        sql.exec(
            "CREATE TABLE IF NOT EXISTS sync_state(block_device TEXT NOT NULL, block_key TEXT NOT NULL, version INTEGER NOT NULL, content_hash TEXT, store_id TEXT, members_hash TEXT, " +
                "PRIMARY KEY(block_device, block_key))",
        )
        if (scalar("SELECT value FROM meta WHERE key='ready'") == null) {
            val oldEntries = readLegacy(legacyJsonl)
            val oldDevice = legacyDeviceFile?.takeIf { it.exists() }?.readText()?.trim()?.takeIf { it.isNotEmpty() }
            sql.transaction {
                sql.exec("DELETE FROM listens")
                oldEntries.forEach { insert(it) }
                sql.exec("INSERT OR REPLACE INTO meta(key, value) VALUES('device_id', ?)", listOf(oldDevice ?: UUID.randomUUID().toString().replace("-", "")))
                sql.exec("INSERT OR REPLACE INTO meta(key, value) VALUES('ready', '1')")
            }
            // コミットの後に改名する。ここで落ちても、次の起動は印があるので JSON を無視する
            if (legacyJsonl != null && legacyJsonl.exists()) legacyJsonl.renameTo(File(legacyJsonl.path + ".migrated"))
        }
        deviceId = scalar("SELECT value FROM meta WHERE key='device_id'")!!
        // 取り込み済みの Spotify の端末名のゆれ（OS / osx / ios など）をそろえる（記録の ID は変えない）
        val spotify = sql.query("SELECT id, device_id FROM listens WHERE source=?", listOf(ListenStats.SOURCE_SPOTIFY_IMPORT)) { it.string(0) to it.string(1) }
        for ((id, device) in spotify) {
            val fixed = SpotifyHistoryImport.normalizeDevice(device)
            if (fixed != device) sql.exec("UPDATE listens SET device_id=? WHERE id=?", listOf(fixed, id))
        }
    }

    /** 前の保存の全件。読めない行（書きかけの末尾など）は飛ばす。ファイルが読めなければ例外で止める（空の DB を作って JSON を退けない）。 */
    private fun readLegacy(file: File?): List<ListenEntry> {
        if (file == null || !file.exists()) return emptyList()
        val out = ArrayList<ListenEntry>()
        file.forEachLine { line ->
            if (line.isBlank()) return@forEachLine
            runCatching { json.decodeFromString(ListenEntry.serializer(), line) }.getOrNull()?.let { out += it }
        }
        return out
    }

    // --- 読む ---

    /** 自分の記録とほかの端末の塊の記録（同じ ID は自分のものを残す）。古い順。 */
    fun entries(): List<ListenEntry> =
        synchronized(gate) {
            sql.query(
                "SELECT id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source FROM (" +
                    "SELECT $COLUMNS FROM listens UNION ALL SELECT $COLUMNS FROM remote_listens WHERE id NOT IN (SELECT id FROM listens)) GROUP BY id ORDER BY played_at_ms, id",
                read = ::readEntry,
            )
        }

    fun ownCount(): Int = synchronized(gate) { scalar("SELECT COUNT(*) FROM listens")!!.toInt() }

    /** 自分の記録の全件（古い順）。 */
    fun ownEntries(): List<ListenEntry> = synchronized(gate) { sql.query("SELECT $COLUMNS FROM listens ORDER BY played_at_ms, id", read = ::readEntry) }

    // --- 書く（自分の記録） ---

    /** 1 回聴いた。同じ ID は足さない。足したか。 */
    fun add(entry: ListenEntry): Boolean =
        synchronized(gate) {
            val added = insert(entry)
            if (added) changedMonths += StatsSync.monthOf(entry.playedAtMs)
            added
        }

    /** まとめて足す（取り込み）。足した件数。 */
    fun addMany(entries: List<ListenEntry>): Int = synchronized(gate) { sql.transaction { addAll(entries) } }

    /** Spotify の履歴を足す（近傍の重複は 1 回にし、重なったら端末名の付いた拡張版を残す）。足した件数。 */
    fun importSpotify(incoming: List<ListenEntry>): Int =
        synchronized(gate) {
            val current = sql.query("SELECT $COLUMNS FROM listens WHERE source=?", listOf(ListenStats.SOURCE_SPOTIFY_IMPORT), ::readEntry)
            val (drop, fresh) = ListenLog.planSpotify(current, incoming)
            sql.transaction {
                removeIds(drop)
                addAll(fresh)
            }
        }

    /** 条件に合う自分の記録を消す（取り込みの作り直し用）。消した件数。 */
    fun removeWhere(match: (ListenEntry) -> Boolean): Int =
        synchronized(gate) {
            val ids = ownEntries().filter(match).map { it.id }.toSet()
            sql.transaction { removeIds(ids) }
        }

    /** 自分の記録を全部消す（設定の「統計を全消去」）。同期は、書いてあった塊を空にして書く。ほかの端末から来た記録は残る。 */
    fun clear() {
        synchronized(gate) {
            sql.transaction {
                changedMonths += sql.query("SELECT DISTINCT month FROM listens") { it.string(0) }
                sql.exec("DELETE FROM listens")
            }
        }
    }

    // --- IStatsStorage ---

    override fun takeChangedMonths(): Collection<String> =
        synchronized(gate) {
            val taken = changedMonths.toList()
            changedMonths.clear()
            taken
        }

    override fun markAllChanged() {
        synchronized(gate) { changedMonths += sql.query("SELECT DISTINCT month FROM listens") { it.string(0) } }
    }

    override fun ownMonths(): List<String> = synchronized(gate) { sql.query("SELECT DISTINCT month FROM listens ORDER BY month") { it.string(0) } }

    override fun ownEntries(month: String): List<ListenEntry> =
        synchronized(gate) { sql.query("SELECT $COLUMNS FROM listens WHERE month=? ORDER BY played_at_ms, id", listOf(month), ::readEntry) }

    override fun syncRows(): List<SyncRow> =
        synchronized(gate) {
            sql.query("SELECT block_device, block_key, version, content_hash, store_id, members_hash FROM sync_state") {
                SyncRow(it.string(0), it.string(1), it.long(2), it.stringOrNull(3), it.stringOrNull(4), it.stringOrNull(5))
            }
        }

    override fun setSync(row: SyncRow) {
        synchronized(gate) {
            sql.exec(
                "INSERT OR REPLACE INTO sync_state(block_device, block_key, version, content_hash, store_id, members_hash) VALUES(?,?,?,?,?,?)",
                listOf(row.blockDevice, row.blockKey, row.version, row.contentHash, row.storeId, row.membersHash),
            )
        }
    }

    override fun forgetSync() {
        synchronized(gate) { sql.exec("DELETE FROM sync_state") }
    }

    /** ほかの端末の塊を丸ごと置き換える（消した・入れ替えた行も伝わる）。 */
    override fun replaceRemote(
        blockDevice: String,
        blockKey: String,
        entries: List<ListenEntry>,
    ) {
        synchronized(gate) {
            sql.transaction {
                sql.exec("DELETE FROM remote_listens WHERE block_device=? AND block_key=?", listOf(blockDevice, blockKey))
                for (e in entries) {
                    sql.exec(
                        "INSERT OR IGNORE INTO remote_listens(block_device, block_key, id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                        listOf(blockDevice, blockKey, e.id, e.deviceId, e.videoId, e.title, e.artist, e.album, e.durationSeconds, e.playedAtMs, e.listenedSeconds, e.source),
                    )
                }
            }
        }
    }

    /** 中継にあった自分の塊の記録を、まだ手元に無いものだけ足す（端末のデータを失った後の復元）。変更の印は付けない（内容が変わらなければ書き直さない）。 */
    override fun mergeOwn(entries: List<ListenEntry>): Int = synchronized(gate) { sql.transaction { entries.count { insert(it) } } }

    // --- 下請け ---

    private fun addAll(entries: List<ListenEntry>): Int {
        var added = 0
        for (e in entries) {
            if (!insert(e)) continue
            added++
            changedMonths += StatsSync.monthOf(e.playedAtMs)
        }
        return added
    }

    private fun removeIds(ids: Collection<String>): Int {
        var removed = 0
        for (id in ids) {
            val month = sql.query("SELECT month FROM listens WHERE id=?", listOf(id)) { it.string(0) }.firstOrNull() ?: continue
            sql.exec("DELETE FROM listens WHERE id=?", listOf(id))
            changedMonths += month
            removed++
        }
        return removed
    }

    private fun insert(e: ListenEntry): Boolean =
        sql.exec(
            "INSERT OR IGNORE INTO listens(id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source, month) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
            listOf(e.id, e.deviceId, e.videoId, e.title, e.artist, e.album, e.durationSeconds, e.playedAtMs, e.listenedSeconds, e.source, StatsSync.monthOf(e.playedAtMs)),
        ) > 0

    private fun readEntry(r: SqlRow): ListenEntry =
        ListenEntry(r.string(0), r.string(1), r.string(2), r.string(3), r.string(4), r.stringOrNull(5), r.longOrNull(6)?.toInt(), r.long(7), r.long(8).toInt(), r.string(9))

    private fun scalar(query: String): String? = sql.query(query) { it.stringOrNull(0) }.firstOrNull()

    private companion object {
        const val COLUMNS = "id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source"
        val json = Json { ignoreUnknownKeys = true }
    }
}
