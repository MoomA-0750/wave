package xyz.mooma0750.wave.relay.v2

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import xyz.mooma0750.wave.handoff.v2.ChainRecord
import xyz.mooma0750.wave.handoff.v2.SealedDoc
import java.io.File
import java.sql.Connection
import java.sql.DriverManager

@Serializable
internal data class StoredDoc(
    val version: Long,
    val doc: SealedDoc,
    val receivedAtServerMs: Long,
)

/** 1 グループの保存する状態（メモリの写し）。 */
@Serializable
internal data class Persisted(
    val storeId: String,
    val chain: List<ChainRecord> = emptyList(),
    val cursor: StoredDoc? = null,
    val queue: StoredDoc? = null,
    val activeDeviceId: String? = null,
    val claimOrder: Long = 0,
    /** 端末ごとの最新の claim の順番。 */
    val claimOrders: Map<String, Long> = emptyMap(),
    /** ライブラリ（ADR-0013）。 */
    val library: StoredDoc? = null,
)

/** 統計の塊（端末ごと・月ごと。ADR-0018）。 */
internal data class StatsRow(
    val deviceId: String,
    val month: String,
    val version: Long,
    val doc: SealedDoc,
    val receivedAtServerMs: Long,
)

/**
 * 中継の保存（SQLite、WAL、ADR-0018 の 3）。表にはグループ ID を入れる（複数のグループへの備え）。今の動きは 1 グループだけ。
 * 書き込みは 1 トランザクションで、コミットしてから返事をする（synchronous=FULL）。呼ぶ側（HouseholdStore）が直列にする。
 */
internal class RelayDb private constructor(
    private val conn: Connection,
) : AutoCloseable {
    private val json = Json { ignoreUnknownKeys = true }

    class Loaded(
        val persisted: Persisted,
        val householdId: String?,
    )

    init {
        conn.createStatement().use { st ->
            st.execute("PRAGMA journal_mode=WAL")
            st.execute("PRAGMA synchronous=FULL")
            st.execute("PRAGMA foreign_keys=ON")
            st.execute("CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT")
            st.execute("CREATE TABLE IF NOT EXISTS chain_records(household_id TEXT NOT NULL, seq INTEGER NOT NULL, json TEXT NOT NULL, PRIMARY KEY(household_id, seq)) STRICT")
            st.execute(
                "CREATE TABLE IF NOT EXISTS household(household_id TEXT PRIMARY KEY, active_device_id TEXT, claim_order INTEGER NOT NULL, claim_orders_json TEXT NOT NULL) STRICT",
            )
            st.execute(
                "CREATE TABLE IF NOT EXISTS docs(household_id TEXT NOT NULL, kind TEXT NOT NULL, version INTEGER NOT NULL, doc_json TEXT NOT NULL, received_at_ms INTEGER NOT NULL, PRIMARY KEY(household_id, kind)) STRICT",
            )
            st.execute(
                "CREATE TABLE IF NOT EXISTS stats_blocks(household_id TEXT NOT NULL, device_id TEXT NOT NULL, month TEXT NOT NULL, version INTEGER NOT NULL, doc_json TEXT NOT NULL, doc_size INTEGER NOT NULL, received_at_ms INTEGER NOT NULL, PRIMARY KEY(household_id, device_id, month)) STRICT",
            )
        }
    }

    /** 保存の ID。無ければ null（作ったばかりの DB）。 */
    fun storeId(): String? = conn.prepareStatement("SELECT value FROM meta WHERE key='storeId'").use { ps -> ps.executeQuery().use { if (it.next()) it.getString(1) else null } }

    fun setStoreId(id: String) {
        conn.prepareStatement("INSERT OR REPLACE INTO meta(key,value) VALUES('storeId',?)").use {
            it.setString(1, id)
            it.executeUpdate()
        }
    }

    /** 保存してあるグループの ID（複数あれば例外）。 */
    fun householdIds(): List<String> = conn.createStatement().use { st -> st.executeQuery("SELECT DISTINCT household_id FROM chain_records ORDER BY household_id").use { rs -> buildList { while (rs.next()) add(rs.getString(1)) } } }

    fun load(): Loaded {
        val storeId = requireNotNull(storeId()) { "保存の ID がありません" }
        val ids = householdIds()
        check(ids.size <= 1) { "複数のグループは未対応です（${ids.size} 件）" }
        val hid = ids.firstOrNull() ?: return Loaded(Persisted(storeId), null)
        val chain =
            conn.prepareStatement("SELECT json FROM chain_records WHERE household_id=? ORDER BY seq").use { ps ->
                ps.setString(1, hid)
                ps.executeQuery().use { rs -> buildList { while (rs.next()) add(json.decodeFromString(ChainRecord.serializer(), rs.getString(1))) } }
            }
        var active: String? = null
        var order = 0L
        var orders: Map<String, Long> = emptyMap()
        conn.prepareStatement("SELECT active_device_id, claim_order, claim_orders_json FROM household WHERE household_id=?").use { ps ->
            ps.setString(1, hid)
            ps.executeQuery().use {
                if (it.next()) {
                    active = it.getString(1)
                    order = it.getLong(2)
                    orders = json.decodeFromString<Map<String, Long>>(it.getString(3))
                }
            }
        }
        val docs = HashMap<String, StoredDoc>()
        conn.prepareStatement("SELECT kind, version, doc_json, received_at_ms FROM docs WHERE household_id=?").use { ps ->
            ps.setString(1, hid)
            ps.executeQuery().use { while (it.next()) docs[it.getString(1)] = StoredDoc(it.getLong(2), json.decodeFromString(SealedDoc.serializer(), it.getString(3)), it.getLong(4)) }
        }
        return Loaded(Persisted(storeId, chain, docs["cursor"], docs["queue"], active, order, orders, docs["library"]), hid)
    }

    /** 古い写しと新しい写しの差を 1 トランザクションで書く。失敗したら巻き戻して例外。 */
    fun commit(
        householdId: String,
        old: Persisted,
        new: Persisted,
    ) = tx { commitRows(householdId, old, new) }

    private fun commitRows(
        householdId: String,
        old: Persisted,
        new: Persisted,
    ) {
        if (new.chain.size > old.chain.size) {
            conn.prepareStatement("INSERT INTO chain_records(household_id, seq, json) VALUES(?,?,?)").use { ps ->
                for (record in new.chain.drop(old.chain.size)) {
                    ps.setString(1, householdId)
                    ps.setLong(2, record.seq)
                    ps.setString(3, json.encodeToString(ChainRecord.serializer(), record))
                    ps.executeUpdate()
                }
            }
        }
        if (old.chain.isEmpty() || old.activeDeviceId != new.activeDeviceId || old.claimOrder != new.claimOrder || old.claimOrders != new.claimOrders) {
            conn.prepareStatement("INSERT OR REPLACE INTO household(household_id, active_device_id, claim_order, claim_orders_json) VALUES(?,?,?,?)").use { ps ->
                ps.setString(1, householdId)
                ps.setString(2, new.activeDeviceId)
                ps.setLong(3, new.claimOrder)
                ps.setString(4, json.encodeToString(new.claimOrders))
                ps.executeUpdate()
            }
        }
        putDoc(householdId, "cursor", old.cursor, new.cursor)
        putDoc(householdId, "queue", old.queue, new.queue)
        putDoc(householdId, "library", old.library, new.library)
    }

    private fun putDoc(
        householdId: String,
        kind: String,
        old: StoredDoc?,
        new: StoredDoc?,
    ) {
        if (new == null || new == old) return
        conn.prepareStatement("INSERT OR REPLACE INTO docs(household_id, kind, version, doc_json, received_at_ms) VALUES(?,?,?,?,?)").use { ps ->
            ps.setString(1, householdId)
            ps.setString(2, kind)
            ps.setLong(3, new.version)
            ps.setString(4, json.encodeToString(SealedDoc.serializer(), new.doc))
            ps.setLong(5, new.receivedAtServerMs)
            ps.executeUpdate()
        }
    }

    /** 初回の移行: 保存の ID・グループの全部を 1 トランザクションで入れる。 */
    fun importAll(
        persisted: Persisted,
        householdId: String?,
    ) = tx {
        setStoreId(persisted.storeId)
        if (householdId != null) commitRows(householdId, Persisted(persisted.storeId), persisted)
    }

    // --- 統計の塊 ---

    fun statsBlock(
        householdId: String,
        deviceId: String,
        month: String,
    ): StatsRow? =
        conn.prepareStatement("SELECT version, doc_json, received_at_ms FROM stats_blocks WHERE household_id=? AND device_id=? AND month=?").use { ps ->
            ps.setString(1, householdId)
            ps.setString(2, deviceId)
            ps.setString(3, month)
            ps.executeQuery().use { if (it.next()) StatsRow(deviceId, month, it.getLong(1), json.decodeFromString(SealedDoc.serializer(), it.getString(2)), it.getLong(3)) else null }
        }

    /** 版だけ（全部の塊の目録）。 */
    fun statsVersions(householdId: String): List<Triple<String, String, Long>> =
        conn.prepareStatement("SELECT device_id, month, version FROM stats_blocks WHERE household_id=? ORDER BY device_id, month").use { ps ->
            ps.setString(1, householdId)
            ps.executeQuery().use { rs -> buildList { while (rs.next()) add(Triple(rs.getString(1), rs.getString(2), rs.getLong(3))) } }
        }

    /** グループの統計の合計の大きさ（文字数）。自分の同じ塊の古い分は引く。 */
    fun statsBytes(
        householdId: String,
        excludeDevice: String,
        excludeMonth: String,
    ): Long =
        conn.prepareStatement("SELECT COALESCE(SUM(doc_size),0) FROM stats_blocks WHERE household_id=? AND NOT (device_id=? AND month=?)").use { ps ->
            ps.setString(1, householdId)
            ps.setString(2, excludeDevice)
            ps.setString(3, excludeMonth)
            ps.executeQuery().use { it.next(); it.getLong(1) }
        }

    fun putStats(
        householdId: String,
        row: StatsRow,
    ) = tx {
        val text = json.encodeToString(SealedDoc.serializer(), row.doc)
        conn.prepareStatement("INSERT OR REPLACE INTO stats_blocks(household_id, device_id, month, version, doc_json, doc_size, received_at_ms) VALUES(?,?,?,?,?,?,?)").use { ps ->
            ps.setString(1, householdId)
            ps.setString(2, row.deviceId)
            ps.setString(3, row.month)
            ps.setLong(4, row.version)
            ps.setString(5, text)
            ps.setLong(6, text.length.toLong())
            ps.setLong(7, row.receivedAtServerMs)
            ps.executeUpdate()
        }
    }

    /** そのグループの行と保存の ID を消す（`household-reset`。次の起動で新しい ID になる）。 */
    fun deleteHousehold(householdId: String) =
        tx {
            for (table in listOf("chain_records", "household", "docs", "stats_blocks")) {
                conn.prepareStatement("DELETE FROM $table WHERE household_id=?").use {
                    it.setString(1, householdId)
                    it.executeUpdate()
                }
            }
            conn.createStatement().use { it.executeUpdate("DELETE FROM meta WHERE key='storeId'") }
        }

    private inline fun tx(body: () -> Unit) {
        val auto = conn.autoCommit
        conn.autoCommit = false
        try {
            body()
            conn.commit()
        } catch (e: Throwable) {
            runCatching { conn.rollback() }
            throw e
        } finally {
            conn.autoCommit = auto
        }
    }

    override fun close() = conn.close()

    companion object {
        fun open(file: File): RelayDb {
            // ネイティブ部品の置き場（compose で /data/tmp。無ければ作る）
            System.getProperty("org.sqlite.tmpdir")?.let { File(it).mkdirs() }
            Class.forName("org.sqlite.JDBC")
            file.absoluteFile.parentFile?.mkdirs()
            return RelayDb(DriverManager.getConnection("jdbc:sqlite:${file.absolutePath}"))
        }
    }
}
