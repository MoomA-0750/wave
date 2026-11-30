package xyz.mooma0750.wave.library

import xyz.mooma0750.wave.core.music.PlaylistOrder
import kotlinx.coroutines.job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.CoroutineScope
import android.util.Log
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import xyz.mooma0750.wave.WaveApplication
import xyz.mooma0750.wave.core.music.MusicRepository
import xyz.mooma0750.wave.core.music.PlaylistPage
import xyz.mooma0750.wave.core.music.PlaylistSummary
import xyz.mooma0750.wave.core.music.Song
import xyz.mooma0750.wave.core.session.CallResult
import xyz.mooma0750.wave.core.session.FailureKind

data class LibraryUiState(
    val playlists: List<PlaylistSummary> = emptyList(),
    val loading: Boolean = true,
    val failure: FailureKind? = null,
)

class LibraryViewModel(
    private val music: MusicRepository,
    private val cache: LibraryCache? = null,
) : ViewModel() {
    // 前に読んだ一覧があれば、まずそれを出す（裏で読み直して差し替える）
    private val mutableState = MutableStateFlow(cache?.playlists?.let { LibraryUiState(playlists = it, loading = false) } ?: LibraryUiState())
    val state: StateFlow<LibraryUiState> = mutableState.asStateFlow()

    private var refreshing: kotlinx.coroutines.Job? = null

    fun refresh() {
        if (refreshing?.isActive == true) return
        val cached = cache?.playlists != null || state.value.playlists.isNotEmpty()
        if (!cached) mutableState.update { it.copy(loading = true, failure = null) }
        refreshing = viewModelScope.launch {
            // 前の一覧が無ければ、ページが届くたびに出す
            when (val result = music.libraryPlaylists { page -> if (!cached) mutableState.update { it.copy(playlists = page, loading = page.isEmpty()) } }) {
                is CallResult.Ok -> {
                    Log.i(WaveApplication.LOG_TAG, "library playlists=${result.value.size}" + if (result.value.isEmpty()) " renderers=${music.lastRendererNames}" else "")
                    cache?.playlists = result.value
                    mutableState.update { it.copy(playlists = result.value, loading = false) }
                }
                is CallResult.Failed -> mutableState.update { it.copy(loading = false, failure = result.kind.takeIf { _ -> it.playlists.isEmpty() }) }
            }
        }
    }
}

data class PlaylistUiState(
    val title: String? = null,
    val songs: List<Song> = emptyList(),
    /** songs と同じ並びの、削除に使う ID。 */
    val setVideoIds: List<String?> = emptyList(),
    val editable: Boolean = false,
    val continuation: String? = null,
    val loading: Boolean = true,
    val failure: FailureKind? = null,
    /** プレイリストの中の絞り込み（手元で絞る）。 */
    val query: String = "",
    /** 絞り込みのために全ページを読んでいる途中。 */
    val loadingAll: Boolean = false,
    /** 上限まで読んでも続きがあった（絞り込みが全曲を見ていない）。 */
    val incomplete: Boolean = false,
    val order: PlaylistOrder = PlaylistOrder(),
    /** サーバーで並べ替えられるプレイリストか（できなければカスタムだけ）。 */
    val sortable: Boolean = false,
    /** 自分のプレイリストの「おすすめの曲」（YouTube Music の候補）。無ければ空。 */
    val suggestions: List<Song> = emptyList(),
    /** 「更新」で別の候補を読むトークン。 */
    val suggestionsReload: String? = null,
    val suggestionsLoading: Boolean = false,
)

/** プレイリストごとに選んだ並べ方（アプリの設定に持つ）。 */
interface PlaylistOrderStore {
    suspend fun get(playlistId: String): PlaylistOrder

    suspend fun set(
        playlistId: String,
        order: PlaylistOrder,
    )
}

class PlaylistViewModel(
    private val music: MusicRepository,
    private val playlistId: String,
    initialTitle: String?,
    initialQuery: String? = null,
    private val orders: PlaylistOrderStore,
    /** 読めなかったときに出す、取ってある曲（ダウンロードしたプレイリストは通信なしで開ける、ADR-0016 の 18）。 */
    private val offline: (() -> List<Song>?)? = null,
    /** 外へ出られる通信が無いか。無ければ、取ってある曲を通信せずにすぐ出す（通信を待たせない）。 */
    private val isOffline: () -> Boolean = { false },
) : ViewModel() {
    private companion object {
        /** 1ページ100曲。中を探すときに読むページ数の上限。 */
        const val MAX_PAGES = 50
    }

    private val mutableState = MutableStateFlow(PlaylistUiState(title = initialTitle, query = initialQuery.orEmpty()))
    val state: StateFlow<PlaylistUiState> = mutableState.asStateFlow()

    /** 「もっと読む」と「全部読む」が同じ続きを2回読まないように、続きは1つずつ読む。 */
    private var pages = NextPageLoader()

    /** 読み込みの入れ物。並べ方を変えたら取り替えて、前の並べ方の続きを読み足さない。 */
    private var loads = newLoads()

    private fun newLoads() = CoroutineScope(viewModelScope.coroutineContext + SupervisorJob(viewModelScope.coroutineContext.job))

    private suspend fun appendNextPage(): CallResult<PlaylistPage>? =
        pages.next(
            currentToken = { state.value.continuation },
            fetch = { token -> music.playlist(playlistId, token) },
            apply = { result ->
                if (result is CallResult.Ok) {
                    mutableState.update {
                        it.copy(songs = it.songs + result.value.songs, setVideoIds = it.setVideoIds + result.value.setVideoIds, continuation = result.value.continuation)
                    }
                }
            },
        )

    init {
        // 前に選んだ並べ方を明示して読む（サーバーが覚えている並べ方は読めないので、画面の表示と揃える）
        loads.launch {
            val order = orders.get(playlistId)
            mutableState.update { it.copy(order = order) }
            loadFirstPage(order)
        }
    }

    /**
     * 並べ方を変える。最初のページから読み直す（読み込んだ曲・絞り込みの途中の読み込みは捨てる。絞り込みの語は残す）。
     * 自分のプレイリストでは、選んだ並べ方をサーバーが覚える（公式アプリの並びも変わる）。
     */
    fun setOrder(order: PlaylistOrder) {
        if (order == state.value.order) return
        viewModelScope.launch { orders.set(playlistId, order) }
        loads.cancel()
        loads = newLoads()
        pages = NextPageLoader()
        mutableState.update { PlaylistUiState(title = it.title, editable = it.editable, query = it.query, sortable = it.sortable, order = order) }
        loadFirstPage(order)
    }

    private fun loadFirstPage(order: PlaylistOrder) {
        loads.launch {
            if (isOffline()) {
                val local = offline?.invoke()
                if (local != null) {
                    mutableState.update { it.copy(songs = local, setVideoIds = emptyList(), continuation = null, loading = false, failure = null) }
                    return@launch
                }
            }
            when (val result = music.playlist(playlistId, order = order)) {
                is CallResult.Ok -> {
                    Log.i(WaveApplication.LOG_TAG, "playlist songs=${result.value.songs.size} continuation=${result.value.continuation != null} sortable=${result.value.sortable} order=${order.encode()}" + if (result.value.songs.isEmpty()) " renderers=${music.lastRendererNames}" else "")
                    mutableState.update {
                        it.copy(
                            title = result.value.title ?: it.title,
                            songs = result.value.songs,
                            setVideoIds = result.value.setVideoIds,
                            editable = result.value.editable,
                            continuation = result.value.continuation,
                            loading = false,
                            // 並べ替えた応答にもメニューは付く。カスタムで開いたときの値を、並べ替えた後も残す
                            sortable = it.sortable || result.value.sortable,
                        )
                    }
                    if (result.value.editable) result.value.suggestionsContinuation?.let(::loadSuggestions)
                }
                is CallResult.Failed -> {
                    val local = offline?.invoke()
                    if (local != null) {
                        mutableState.update { it.copy(songs = local, setVideoIds = emptyList(), continuation = null, loading = false, failure = null) }
                    } else {
                        mutableState.update { it.copy(loading = false, failure = result.kind) }
                    }
                }
            }
            // 絞り込みを入れて開いたら、その場で残りのページも読む。カスタムの降順・長さは全部読んでから手元で並べる
            if (state.value.query.isNotBlank() || order.arrangedLocally) loadAll()
        }
    }

    /**
     * 中を探す。読み込んだぶんだけでは足りないので、絞り込みを始めたら残りのページも読む（上限 MAX_PAGES）。
     */
    fun setQuery(query: String) {
        mutableState.update { it.copy(query = query) }
        if (query.isNotBlank()) loadAll()
    }

    fun loadAll() {
        if (state.value.loadingAll) return
        if (state.value.continuation == null) {
            // 1ページで全部だった。カスタムの降順・長さなら、ここで並べる
            if (state.value.order.arrangedLocally) mutableState.update(::arrangedLocally)
            return
        }
        mutableState.update { it.copy(loadingAll = true) }
        loads.launch {
            var read = 0
            while (state.value.continuation != null) {
                if (read >= MAX_PAGES) {
                    mutableState.update { it.copy(incomplete = true) }
                    break
                }
                read++
                when (appendNextPage()) {
                    null -> break
                    is CallResult.Failed -> {
                        mutableState.update { it.copy(incomplete = true) }
                        break
                    }
                    is CallResult.Ok -> Unit
                }
            }
            mutableState.update {
                if (it.order.arrangedLocally) {
                    arrangedLocally(it).copy(loadingAll = false, continuation = null)
                } else {
                    it.copy(loadingAll = false)
                }
            }
            Log.i(WaveApplication.LOG_TAG, "playlist load all songs=${state.value.songs.size} incomplete=${state.value.incomplete}")
        }
    }

    /** 読んだ曲を、手元で並べる並べ方（カスタムの降順・長さ）で並べる。曲とプレイリストの項目の ID は一緒に動かす。 */
    private fun arrangedLocally(state: PlaylistUiState): PlaylistUiState {
        val (songs, setVideoIds) = state.order.arrange(state.songs, state.setVideoIds)
        return state.copy(songs = songs, setVideoIds = setVideoIds)
    }

    /** 「おすすめの曲」を読む（最初は最初のページの続き、「更新」では候補の reloadContinuation）。読めなければ前のまま。 */
    private fun loadSuggestions(token: String) {
        mutableState.update { it.copy(suggestionsLoading = true) }
        viewModelScope.launch {
            val result = music.playlistSuggestions(token)
            val found = (result as? CallResult.Ok)?.value
            Log.i(WaveApplication.LOG_TAG, "playlist suggestions songs=${found?.songs?.size} ok=${result is CallResult.Ok}")
            mutableState.update {
                if (found != null) {
                    it.copy(suggestions = found.songs, suggestionsReload = found.reloadContinuation, suggestionsLoading = false)
                } else {
                    it.copy(suggestionsLoading = false)
                }
            }
        }
    }

    /** 「更新」: 別の候補に替える。 */
    fun refreshSuggestions() {
        val token = state.value.suggestionsReload ?: return
        if (state.value.suggestionsLoading) return
        loadSuggestions(token)
    }

    /** 候補を足せた: 候補から外し、曲の並びの最後に出す（外すための ID は読み直すまで分からない）。 */
    fun suggestionAdded(song: Song) {
        mutableState.update {
            it.copy(
                suggestions = it.suggestions.filterNot { s -> s.videoId == song.videoId },
                songs = if (it.continuation == null) it.songs + song else it.songs,
                setVideoIds = if (it.continuation == null) it.setVideoIds + null else it.setVideoIds,
            )
        }
    }

    fun loadMore() {
        val current = state.value
        if (current.continuation == null || current.loading) return
        mutableState.update { it.copy(loading = true) }
        loads.launch {
            when (appendNextPage()) {
                // 続きを読めなかった: この先は読まない。全曲は見ていないので、中を探している途中なら「全部は読めなかった」と出す（レビュー 2026-09-26 低）
                is CallResult.Failed -> mutableState.update { it.copy(loading = false, continuation = null, incomplete = true) }
                else -> mutableState.update { it.copy(loading = false) }
            }
        }
    }
}
