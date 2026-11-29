package xyz.mooma0750.wave.stats

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import xyz.mooma0750.wave.core.music.MusicRepository
import xyz.mooma0750.wave.core.music.Song
import xyz.mooma0750.wave.core.session.CallResult
import xyz.mooma0750.wave.core.stats.Day
import xyz.mooma0750.wave.core.stats.ListenEntry
import xyz.mooma0750.wave.core.stats.ListenStats
import xyz.mooma0750.wave.core.stats.StatsPeriod
import xyz.mooma0750.wave.core.stats.StatsSummary
import xyz.mooma0750.wave.core.stats.Zone

enum class StatsMode { Week, Month, Year, All, Custom }

/** 曲の行。note は「3 回」「HH:mm」のような右の添え書き。 */
data class StatsSongRow(
    val entry: ListenEntry,
    val song: Song,
    val number: Int,
    val noteCount: Int? = null,
    val noteTimeMs: Long? = null,
)

data class StatsArtistRow(
    val name: String,
    val plays: Int,
    val seconds: Long,
    val rep: ListenEntry,
    val thumbnailUrl: String?,
)

data class StatsUiState(
    val mode: StatsMode = StatsMode.Month,
    val from: Day,
    val to: Day,
    val loaded: Boolean = false,
    val empty: Boolean = false,
    val summary: StatsSummary? = null,
    val topSongs: List<StatsSongRow> = emptyList(),
    val topArtists: List<StatsArtistRow> = emptyList(),
    /** 履歴（新しい順）のうち、画面に出している分。 */
    val history: List<StatsSongRow> = emptyList(),
    val historyTotal: Int = 0,
    val deviceId: String = "",
    val resolving: Boolean = false,
)

/** 統計と再生履歴の画面の中身（Windows の StatsPage と同じ規則。集計は core の ListenStats）。 */
class StatsViewModel(
    private val store: ListenStore,
    private val artwork: ListenArtwork,
    private val music: MusicRepository,
    private val sync: ListenHistorySync,
) : ViewModel() {
    private val zone: Zone = localZone()
    private val today = zone.dayOf(System.currentTimeMillis())
    private val mutableState = MutableStateFlow(StatsUiState(from = today.plusDays(-30), to = today))
    val state: StateFlow<StatsUiState> = mutableState.asStateFlow()

    private var entries: List<ListenEntry> = emptyList()
    private var recent: List<ListenEntry> = emptyList()
    private var shown = 0
    private var rank = 0
    private val asked = HashSet<String>()
    private var pending = 0
    private var job: Job? = null

    init {
        viewModelScope.launch { store.version.collect { refresh() } }
        // 開いたときにも履歴を取り込む（裏でも定期的に取り込んでいる。ListenHistorySync）
        viewModelScope.launch { runCatching { sync.run() } }
    }

    fun select(mode: StatsMode) {
        mutableState.update { it.copy(mode = mode) }
        refresh()
    }

    /** どの日も選べる。開始日を終了日より後にしたら終了日を同じ日に合わせる。 */
    fun setFrom(day: Day) {
        mutableState.update { it.copy(from = day, to = if (day > it.to) day else it.to, mode = StatsMode.Custom) }
        refresh()
    }

    /** 終了日を開始日より前にしたら、開始日を同じ日に合わせる。 */
    fun setTo(day: Day) {
        mutableState.update { it.copy(to = day, from = if (day < it.from) day else it.from, mode = StatsMode.Custom) }
        refresh()
    }

    fun loadMore() {
        if (shown >= recent.size) return
        shown = (shown + HISTORY_STEP).coerceAtMost(recent.size)
        publishHistory()
    }

    private fun refresh() {
        job?.cancel()
        job =
            viewModelScope.launch {
                entries = store.entries()
                val s = mutableState.value
                val now = System.currentTimeMillis()
                val summary =
                    if (s.mode == StatsMode.Custom) {
                        ListenStats.summarize(entries, s.from, s.to, now, zone)
                    } else {
                        ListenStats.summarize(
                            entries,
                            when (s.mode) {
                                StatsMode.Week -> StatsPeriod.Week
                                StatsMode.Month -> StatsPeriod.Month
                                StatsMode.Year -> StatsPeriod.Year
                                else -> StatsPeriod.All
                            },
                            now,
                            zone,
                        )
                    }
                val (since, until) =
                    when (s.mode) {
                        StatsMode.Custom -> ListenStats.rangeMs(s.from, s.to, zone)
                        StatsMode.Week -> now - 7 * Zone.DAY_MS to now
                        StatsMode.Month -> now - 30 * Zone.DAY_MS to now
                        StatsMode.Year -> now - 365 * Zone.DAY_MS to now
                        StatsMode.All -> Long.MIN_VALUE to now
                    }
                recent = entries.filter { it.playedAtMs in since..until }.sortedByDescending { it.playedAtMs }
                shown = 0
                rank = 0
                val firstOf = LinkedHashMap<String, ListenEntry>()
                for (e in entries) firstOf.putIfAbsent(e.videoId, e)
                val artistRep = HashMap<String, ListenEntry>()
                for (e in entries) artistRep.putIfAbsent(e.artist, e)
                val top = summary.topSongs.mapIndexedNotNull { i, r -> firstOf[r.key]?.let { StatsSongRow(it, artwork.quick(it).first, i + 1, noteCount = r.plays) } }
                val artists =
                    summary.topArtists.mapNotNull { r -> artistRep[r.key]?.let { StatsArtistRow(r.name, r.plays, r.seconds, it, artwork.quick(it).first.thumbnailUrl) } }
                mutableState.update {
                    it.copy(
                        loaded = true,
                        empty = entries.isEmpty(),
                        summary = summary,
                        topSongs = top,
                        topArtists = artists,
                        history = emptyList(),
                        historyTotal = recent.size,
                        deviceId = "",
                    )
                }
                val device = store.deviceId()
                mutableState.update { it.copy(deviceId = device) }
                shown = HISTORY_STEP.coerceAtMost(recent.size)
                publishHistory()
                resolve(top.map { it.entry } + artists.map { it.rep })
            }
    }

    private fun publishHistory() {
        val rows = recent.take(shown).mapIndexed { i, e -> StatsSongRow(e, artwork.quick(e).first, i + 1, noteTimeMs = e.playedAtMs) }
        mutableState.update { it.copy(history = rows) }
        resolve(recent.take(shown).map { it })
    }

    /** 覚えていない曲は裏で探し、見つかった行から差し替える（待たせない。同時 8 件。通信の失敗は覚えない）。 */
    private fun resolve(list: List<ListenEntry>) {
        for (e in list) {
            if (artwork.quick(e).second) continue
            val key = e.title.trim().lowercase() + "\u0001" + e.artist.trim().lowercase()
            if (!asked.add(key)) continue
            pending++
            mutableState.update { it.copy(resolving = true) }
            viewModelScope.launch {
                try {
                    artwork.song(e)
                } catch (c: CancellationException) {
                    throw c
                } catch (_: Exception) {
                    asked.remove(key)
                }
                if (--pending <= 0) {
                    pending = 0
                    artwork.saveOffMain()
                    mutableState.update { it.copy(resolving = false) }
                }
                reapply()
            }
        }
    }

    /** 覚えた結果で、出ている行の曲とアートワークを差し替える。 */
    private fun reapply() {
        mutableState.update { s ->
            s.copy(
                topSongs = s.topSongs.map { it.copy(song = artwork.quick(it.entry).first) },
                topArtists = s.topArtists.map { it.copy(thumbnailUrl = artwork.quick(it.rep).first.thumbnailUrl) },
                history = s.history.map { it.copy(song = artwork.quick(it.entry).first) },
            )
        }
    }

    /** 本人が選んだ対応づけを覚える。同じ曲名・アーティストの行がすべて差し変わる。 */
    fun setMatch(
        e: ListenEntry,
        song: Song,
    ) {
        artwork.setMatch(e, song)
        reapply()
    }

    suspend fun searchSongs(query: String): List<Song>? = (music.searchSongs(query) as? CallResult.Ok)?.value?.songs

    /** 名前から YouTube Music のアーティストを探す（同じ名前を優先し、無ければ最初の候補）。 */
    private val artistIds = HashMap<String, String>()

    suspend fun artistId(name: String): String? {
        artistIds[name]?.let { return it }
        val items = (music.searchArtists(name) as? CallResult.Ok)?.value?.items ?: return null
        val hit = items.firstOrNull { it.name.trim().equals(name.trim(), ignoreCase = true) } ?: items.firstOrNull() ?: return null
        artistIds[name] = hit.browseId
        return hit.browseId
    }

    data class ArtistPlay(
        val songs: List<Song>,
        val playlistId: String?,
        val continuation: String?,
    )

    /** そのアーティストの曲（アーティストのページの再生と同じ: 人気の曲から、続けて「すべての曲」）。見つからなければ null。 */
    suspend fun artistPlay(name: String): ArtistPlay? {
        val id = artistId(name) ?: return null
        val page = (music.artist(id) as? CallResult.Ok)?.value ?: return null
        if (page.topSongs.isEmpty()) return null
        val all = page.allSongsPlaylistId?.let { (music.playlist(it) as? CallResult.Ok)?.value }?.takeIf { it.songs.isNotEmpty() }
        return if (all != null) ArtistPlay(all.songs, page.allSongsPlaylistId, all.continuation) else ArtistPlay(page.topSongs, null, null)
    }

    private companion object {
        const val HISTORY_STEP = 100
    }
}
