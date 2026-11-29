package xyz.mooma0750.wave.stats

import java.io.File
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import xyz.mooma0750.wave.core.music.Song
import xyz.mooma0750.wave.core.stats.ListenEntry
import xyz.mooma0750.wave.core.stats.ListenLog
import xyz.mooma0750.wave.core.stats.ListenStats
import xyz.mooma0750.wave.core.stats.SpotifyHistoryImport

/**
 * この端末の聴取ログ（ADR-0018 の 4）。端末の中に先に保存する（中継への同期は今回しない）。
 * `noBackupFilesDir/listens.jsonl`（1 行 1 件）。再生のたびに末尾へ 1 行足すだけで、全体は書き直さない。
 * 取り込み・上限の切り詰め・消去のときだけ、全体を書き直す（一時ファイルへ書いて置き換える）。上限は 30 万件。
 */
class ListenStore(
    dir: File,
) {
    private val file = File(dir, "listens.jsonl")
    private val deviceFile = File(dir, "listen_device_id")
    private val lock = Mutex()
    private var cached: MutableList<ListenEntry>? = null
    private var device: String? = null
    private val mutableVersion = MutableStateFlow(0)

    /** 記録が増える・変わるたびに増える（画面が読み直すキー）。 */
    val version: StateFlow<Int> = mutableVersion.asStateFlow()

    suspend fun deviceId(): String = lock.withLock { loadDevice() }

    suspend fun entries(): List<ListenEntry> = lock.withLock { load().toList() }

    /** 1回聴いた（30秒か曲長の半分に達した）。 */
    suspend fun record(
        song: Song,
        listenedSeconds: Int,
        nowMs: Long,
    ) {
        lock.withLock {
            val list = load()
            val id = loadDevice()
            val entry =
                ListenEntry(
                    "$id:$nowMs:${song.videoId}", id, song.videoId, song.title, song.artistsText, song.album?.title,
                    song.durationSeconds, nowMs, listenedSeconds.coerceAtLeast(0), ListenStats.sourceOf(song.videoId),
                )
            if (list.any { it.id == entry.id }) return
            list += entry
            if (list.size > ListenLog.LIMIT) {
                list.subList(0, list.size - ListenLog.LIMIT).clear()
                rewrite(list)
            } else {
                withContext(Dispatchers.IO) { runCatching { file.appendText(json.encodeToString(ListenEntry.serializer(), entry) + "\n") } }
            }
        }
        mutableVersion.value++
    }

    /** 外から来た記録（YouTube の履歴・Takeout）を足す。同じ ID は足さない。足した件数を返す。 */
    suspend fun import(incoming: List<ListenEntry>): Int = change { ListenLog.merge(it, incoming) }

    /** Spotify の履歴を足す（近傍の重複は 1 回にする）。足した件数を返す。 */
    suspend fun importSpotify(incoming: List<ListenEntry>): Int = change { ListenLog.mergeSpotify(it, incoming) }

    /** 条件に合う記録を消す（取り込みの作り直し用）。消した件数を返す。 */
    suspend fun removeWhere(match: (ListenEntry) -> Boolean): Int {
        val removed =
            lock.withLock {
                val list = load()
                val before = list.size
                if (list.removeAll(match)) rewrite(list)
                before - list.size
            }
        if (removed > 0) mutableVersion.value++
        return removed
    }

    /** 端末の中の聴取ログを全部消す。 */
    suspend fun clear() {
        lock.withLock {
            load().clear()
            rewrite(load())
        }
        mutableVersion.value++
    }

    private suspend fun change(op: (List<ListenEntry>) -> Pair<List<ListenEntry>, Int>): Int {
        val added =
            lock.withLock {
                val before = load().size
                val (merged, added) = op(load())
                if (added > 0 || merged.size != before) {
                    cached = merged.toMutableList()
                    rewrite(cached!!)
                }
                added
            }
        if (added > 0) mutableVersion.value++
        return added
    }

    private suspend fun load(): MutableList<ListenEntry> =
        cached ?: withContext(Dispatchers.IO) {
            val list = mutableListOf<ListenEntry>()
            var fixed = false
            runCatching {
                if (file.exists()) {
                    file.forEachLine { line ->
                        if (line.isBlank()) return@forEachLine
                        val e = runCatching { json.decodeFromString(ListenEntry.serializer(), line) }.getOrNull() ?: return@forEachLine
                        // 取り込み済みの Spotify の端末名のゆれ（OS / osx / ios など）をそろえる
                        val device = SpotifyHistoryImport.normalizeDevice(e.deviceId)
                        if (device != e.deviceId) fixed = true
                        list += if (device != e.deviceId) e.copy(deviceId = device) else e
                    }
                }
            }
            if (fixed) writeAll(list)
            list
        }.also { cached = it }

    private suspend fun loadDevice(): String =
        device ?: withContext(Dispatchers.IO) {
            runCatching { deviceFile.readText().trim() }.getOrNull()?.takeIf { it.isNotEmpty() }
                ?: UUID.randomUUID().toString().replace("-", "").also { runCatching { deviceFile.writeText(it) } }
        }.also { device = it }

    private suspend fun rewrite(list: List<ListenEntry>) = withContext(Dispatchers.IO) { writeAll(list) }

    private fun writeAll(list: List<ListenEntry>) {
        runCatching {
            val tmp = File(file.parentFile, "listens.jsonl.tmp")
            tmp.bufferedWriter().use { w ->
                for (e in list) {
                    w.write(json.encodeToString(ListenEntry.serializer(), e))
                    w.write("\n")
                }
            }
            if (!tmp.renameTo(file)) {
                file.delete()
                tmp.renameTo(file)
            }
        }
    }

    private companion object {
        val json = Json { ignoreUnknownKeys = true }
    }
}
