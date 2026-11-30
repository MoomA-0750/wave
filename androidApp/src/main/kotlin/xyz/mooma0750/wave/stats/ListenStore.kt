package xyz.mooma0750.wave.stats

import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import xyz.mooma0750.wave.core.music.Song
import xyz.mooma0750.wave.core.stats.ListenEntry
import xyz.mooma0750.wave.core.stats.ListenStats
import xyz.mooma0750.wave.handoff.v2.IStatsStorage

/**
 * この端末の聴取ログ（ADR-0018 の 4）。保存は SQLite（[ListenDb]。`noBackupFilesDir/listens.db`）で、再生のたびに 1 行足すだけ。
 * 中継への同期（StatsSync）は [storage] を通して同じ DB を使う。統計は、自分の記録とほかの端末から届いた記録を合わせたもの。
 * 前の保存（listens.jsonl）は初回に移す。
 */
class ListenStore(
    private val open: () -> ListenDb,
) {
    constructor(dir: File, sqlOpen: (File) -> ListenSql = AndroidListenSql::open) :
        this({ ListenDb(sqlOpen(File(dir, "listens.db")), File(dir, "listens.jsonl"), File(dir, "listen_device_id")) })

    private val db: ListenDb by lazy(open)
    private val mutableVersion = MutableStateFlow(0)

    /** 記録が増える・変わるたびに増える（画面が読み直すキー）。 */
    val version: StateFlow<Int> = mutableVersion.asStateFlow()

    /** 同期が使う保存の窓口（StatsSync）。 */
    val storage: IStatsStorage get() = db

    /** 自分の記録が変わった（同期へ知らせる。呼ばれるスレッドは決まっていない）。 */
    @Volatile
    var onLocalChange: () -> Unit = {}

    suspend fun deviceId(): String = io { db.deviceId }

    /** 自分の記録とほかの端末から届いた記録を合わせたもの（古い順）。 */
    suspend fun entries(): List<ListenEntry> = io { db.entries() }

    /** 1回聴いた（30秒か曲長の半分に達した）。 */
    suspend fun record(
        song: Song,
        listenedSeconds: Int,
        nowMs: Long,
    ) {
        io {
            val id = db.deviceId
            val entry =
                ListenEntry(
                    "$id:$nowMs:${song.videoId}", id, song.videoId, song.title, song.artistsText, song.album?.title,
                    song.durationSeconds, nowMs, listenedSeconds.coerceAtLeast(0), ListenStats.sourceOf(song.videoId),
                )
            db.add(entry)
        }.let { if (it) changed() }
    }

    /** 外から来た記録（YouTube の履歴・Takeout）を足す。同じ ID は足さない。足した件数を返す。 */
    suspend fun import(incoming: List<ListenEntry>): Int = io { db.addMany(incoming) }.also { if (it > 0) changed() }

    /** Spotify の履歴を足す（近傍の重複は 1 回にする）。足した件数を返す。 */
    suspend fun importSpotify(incoming: List<ListenEntry>): Int = io { db.importSpotify(incoming) }.also { if (it > 0) changed() }

    /** 条件に合う記録を消す（取り込みの作り直し用）。消した件数を返す。 */
    suspend fun removeWhere(match: (ListenEntry) -> Boolean): Int = io { db.removeWhere(match) }.also { if (it > 0) changed() }

    /** この端末が書いた聴取ログを全部消す（ほかの端末へも、空の塊を書いて伝える）。 */
    suspend fun clear() {
        io { db.clear() }
        changed()
    }

    /** ほかの端末の塊が入った（画面を読み直す）。 */
    fun remoteChanged() {
        mutableVersion.value++
    }

    private fun changed() {
        mutableVersion.value++
        onLocalChange()
    }

    private suspend fun <T> io(block: () -> T): T = withContext(Dispatchers.IO) { block() }
}
