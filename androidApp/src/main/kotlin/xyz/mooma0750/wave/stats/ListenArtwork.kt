package xyz.mooma0750.wave.stats

import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.MapSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.json.Json
import xyz.mooma0750.wave.core.music.AlbumRef
import xyz.mooma0750.wave.core.music.ArtistRef
import xyz.mooma0750.wave.core.music.MusicRepository
import xyz.mooma0750.wave.core.music.Song
import xyz.mooma0750.wave.core.session.CallResult
import xyz.mooma0750.wave.core.stats.ListenEntry

/**
 * 統計の行に出すアートワークと、再生できる曲の解決（Windows の ListenArtwork.cs と同じ）。聴取ログには画像が入っていない
 * （Spotify の取り込みは曲名とアーティストだけ）ので、画面に出す行だけを YouTube Music で検索して見つけ、結果を
 * `noBackupFilesDir/listen-art.json` に覚える（同じ曲は二度検索しない。通信の失敗は覚えない）。
 */
class ListenArtwork(
    dir: File,
    private val music: MusicRepository,
) {
    @Serializable
    private data class Cached(
        val videoId: String? = null,
        val album: String? = null,
        val albumId: String? = null,
        val thumb: String? = null,
        val duration: Int? = null,
    )

    private val file = File(dir, "listen-art.json")
    private val limit = Semaphore(8)
    private val lock = Any()
    private var cache: MutableMap<String, Cached> = load()
    private var dirty = false

    private fun load(): MutableMap<String, Cached> =
        runCatching { json.decodeFromString(serializer, file.readText()).toMutableMap() }.getOrNull() ?: mutableMapOf()

    /** 検索せずに、今わかっている範囲で作った曲。覚えてあればアートワーク付き（known）、無ければ記録の中身だけ。 */
    fun quick(e: ListenEntry): Pair<Song, Boolean> {
        val hit = synchronized(lock) { cache[key(e)] }
        return build(e, hit ?: Cached()) to (hit != null)
    }

    /** この記録の曲（アートワーク付き）。見つからなければ記録の中身だけの曲。 */
    suspend fun song(e: ListenEntry): Song {
        var hit = synchronized(lock) { cache[key(e)] }
        if (hit == null) {
            val found = search(e)
            hit = found ?: Cached()
            if (found != null) {
                synchronized(lock) {
                    cache[key(e)] = found
                    dirty = true
                }
            }
        }
        return build(e, hit)
    }

    /** 検索して見つかった曲か（YouTube Music の曲として再生できるか）。Spotify の取り込みで見つからなかった曲は false。 */
    fun playable(e: ListenEntry): Boolean = quick(e).first.let { !it.videoId.startsWith("spotify:") }

    private suspend fun search(e: ListenEntry): Cached? =
        limit.withPermit {
            val result = music.searchSongs("${e.title} ${e.artist}")
            if (result !is CallResult.Ok) return@withPermit null // 通信の失敗は覚えない（次に開いたとき探し直す）
            val songs = result.value.songs
            val title = e.title.trim()
            val firstArtist = e.artist.split(',')[0].trim()
            val match =
                songs.firstOrNull { real(e.videoId) && it.videoId == e.videoId }
                    ?: songs.firstOrNull { it.title.trim().equals(title, ignoreCase = true) && it.artistsText.contains(firstArtist, ignoreCase = true) }
                    ?: songs.firstOrNull { it.title.trim().equals(title, ignoreCase = true) }
            if (match == null) Cached() else Cached(match.videoId, match.album?.title, match.album?.browseId, match.thumbnailUrl, match.durationSeconds)
        }

    /** 本人が選んだ対応づけ（この曲名・アーティストは、この YouTube Music の曲）を覚える。検索の結果より優先する。 */
    fun setMatch(
        e: ListenEntry,
        song: Song,
    ) {
        synchronized(lock) {
            cache[key(e)] = Cached(song.videoId, song.album?.title, song.album?.browseId, song.thumbnailUrl, song.durationSeconds)
            dirty = true
        }
        save()
    }

    /** 覚えた結果をファイルに書く（画面の行を解決し終えたあとに呼ぶ）。 */
    fun save() {
        val text =
            synchronized(lock) {
                if (!dirty) return
                dirty = false
                json.encodeToString(serializer, cache)
            }
        runCatching { file.writeText(text) }
    }

    private fun build(
        e: ListenEntry,
        hit: Cached,
    ): Song {
        val id = hit.videoId ?: e.videoId
        val album = e.album ?: hit.album
        return Song(
            id,
            e.title,
            listOf(ArtistRef(e.artist, null)),
            album?.takeIf { it.isNotEmpty() }?.let { AlbumRef(it, hit.albumId) },
            e.durationSeconds ?: hit.duration,
            hit.thumb ?: if (real(e.videoId)) "https://i.ytimg.com/vi/${e.videoId}/hqdefault.jpg" else null,
        )
    }

    suspend fun saveOffMain() = withContext(Dispatchers.IO) { save() }

    private companion object {
        val json = Json { ignoreUnknownKeys = true }
        val serializer = MapSerializer(String.serializer(), Cached.serializer())

        fun key(
            title: String,
            artist: String,
        ) = title.trim().lowercase() + "\u0001" + artist.trim().lowercase()

        fun key(e: ListenEntry) = key(e.title, e.artist)

        fun real(videoId: String) = !videoId.startsWith("spotify:") && !videoId.startsWith("ext:")
    }
}
