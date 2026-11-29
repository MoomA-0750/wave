package xyz.mooma0750.wave.search

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import xyz.mooma0750.wave.R
import xyz.mooma0750.wave.core.music.AlbumRef
import xyz.mooma0750.wave.core.music.AlbumSummary
import xyz.mooma0750.wave.core.music.ArtistRef
import xyz.mooma0750.wave.core.music.ArtistSummary
import xyz.mooma0750.wave.core.music.PodcastEpisode
import xyz.mooma0750.wave.core.music.PlaylistSummary
import xyz.mooma0750.wave.core.music.PodcastSummary
import xyz.mooma0750.wave.core.music.SearchSuggestions
import xyz.mooma0750.wave.core.lyrics.LyricsHit
import xyz.mooma0750.wave.core.music.Song
import xyz.mooma0750.wave.core.session.FailureKind
import xyz.mooma0750.wave.navigation.SongActions
import xyz.mooma0750.wave.ui.BackButton
import xyz.mooma0750.wave.ui.Durations
import xyz.mooma0750.wave.ui.IconAction
import kasane.KasaneSpace
@Composable
fun SearchScreen(
    viewModel: SearchViewModel,
    onSongClick: (Song) -> Unit,
    actions: SongActions,
    onBack: () -> Unit,
    bottomBar: @Composable () -> Unit = {},
    /** 検索の履歴（語・アーティスト・アルバム・プレイリスト・ポッドキャスト・曲）。 */
    history: SearchHistoryStore,
    /** ポッドキャストの番組のページを開く。 */
    onOpenPodcast: (PodcastSummary) -> Unit = {},
    /** プレイリストのページを開く（履歴から）。 */
    onOpenPlaylist: (PlaylistSummary) -> Unit = {},
    /** 検索の欄を出す。デスクトップと同じ並びでは上の帯の欄（[DesktopSearchField]）で打つので出さない。 */
    showField: Boolean = true,
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val historyEntries by history.entries.collectAsStateWithLifecycle()
    val keyboard = LocalSoftwareKeyboardController.current
    // 開いたらすぐ打てるように（Spotify と同じ）。結果を見ている途中で戻ってきたときは開かない
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { if (showField && state.query.isBlank()) focus.requestFocus() }
    Scaffold(bottomBar = bottomBar) { padding ->
        Column(Modifier.fillMaxSize().padding(padding)) {
            if (showField) Row(Modifier.padding(start = KasaneSpace.s1, end = KasaneSpace.s4, top = KasaneSpace.s2, bottom = KasaneSpace.s2), verticalAlignment = Alignment.CenterVertically) {
                BackButton(onBack)
                TextField(
                    value = state.query,
                    onValueChange = viewModel::onQueryChange,
                    modifier = Modifier.weight(1f).focusRequester(focus),
                    singleLine = true,
                    placeholder = { Text(stringResource(R.string.search_hint)) },
                    trailingIcon = { if (state.query.isNotEmpty()) IconAction(R.drawable.ic_close, stringResource(R.string.search_clear), { viewModel.onQueryChange("") }) },
                    shape = MaterialTheme.shapes.small,
                    colors =
                        TextFieldDefaults.colors(
                            focusedIndicatorColor = Color.Transparent,
                            unfocusedIndicatorColor = Color.Transparent,
                        ),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions =
                        KeyboardActions(onSearch = {
                            keyboard?.hide()
                            viewModel.search()
                        }),
                )
            }
            // 検索から再生した曲・開いたアーティスト・アルバム・ポッドキャストは、画像と補足の行も付けて履歴に残す（Spotify と同じ）
            val playAndRemember = { song: Song ->
                history.add(SearchHistoryEntry.Song(song.videoId, song.title, song.artistsText.ifEmpty { null }, song.thumbnailUrl))
                onSongClick(song)
            }
            val opener =
                Opener(
                    artist = { artist ->
                        history.add(SearchHistoryEntry.Artist(artist.name, artist.browseId, artist.subtitle, artist.thumbnailUrl))
                        actions.openArtist(ArtistRef(artist.name, artist.browseId))
                    },
                    album = { album ->
                        history.add(SearchHistoryEntry.Album(album.title, album.browseId, album.subtitle, album.thumbnailUrl))
                        actions.openAlbum(AlbumRef(album.title, album.browseId))
                    },
                    podcast = { podcast ->
                        history.add(SearchHistoryEntry.Podcast(podcast.title, podcast.browseId, podcast.author, podcast.thumbnailUrl))
                        onOpenPodcast(podcast)
                    },
                )
            // 検索欄が空のときは、前の検索の結果ではなく、最近の検索を出す（Spotify と同じ）
            when {
                state.query.isBlank() -> HistoryList(historyEntries, history, onQuery = { keyboard?.hide(); viewModel.searchFor(it) }, onSongClick, actions, onOpenPlaylist, onOpenPodcast)
                state.typing -> SuggestionList(state.suggestions, onQuery = { keyboard?.hide(); viewModel.searchFor(it) }, playAndRemember, opener, actions)
                else -> Results(state, viewModel, playAndRemember, opener, actions)
            }
        }
    }
}

/**
 * デスクトップと同じ並びの上の帯の検索の欄（Mac・Windows と同じく窓の中央）。打ち始めるか押すと、中央に検索のページを開く
 * （[SearchScreen] と同じ ViewModel を使い、ページの側の欄は出さない）。
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun DesktopSearchField(
    viewModel: SearchViewModel,
    onOpen: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val focusManager = LocalFocusManager.current
    var focused by remember { mutableStateOf(false) }
    // 戻るの操作でキーボードだけ閉じたときも欄を離す（欄に残ると、押すたびにキーボードがまた出る）
    val imeVisible = WindowInsets.isImeVisible
    var imeWasVisible by remember { mutableStateOf(false) }
    LaunchedEffect(imeVisible) {
        if (imeWasVisible && !imeVisible && focused) focusManager.clearFocus()
        imeWasVisible = imeVisible
    }
    TextField(
        value = state.query,
        onValueChange = {
            viewModel.onQueryChange(it)
            onOpen()
        },
        modifier =
            modifier.onFocusChanged {
                focused = it.isFocused
                if (it.isFocused) onOpen()
            },
        singleLine = true,
        placeholder = { Text(stringResource(R.string.search_hint)) },
        leadingIcon = { xyz.mooma0750.wave.ui.MenuIcon(R.drawable.ic_search) },
        trailingIcon = { if (state.query.isNotEmpty()) IconAction(R.drawable.ic_close, stringResource(R.string.search_clear), { viewModel.onQueryChange("") }) },
        shape = MaterialTheme.shapes.extraLarge,
        colors =
            TextFieldDefaults.colors(
                focusedIndicatorColor = Color.Transparent,
                unfocusedIndicatorColor = Color.Transparent,
            ),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions =
            KeyboardActions(onSearch = {
                focusManager.clearFocus()
                viewModel.search()
            }),
    )
}

/** 検索の結果からアーティスト・アルバム・ポッドキャストを開く（履歴に残してから開く）。 */
private class Opener(
    val artist: (ArtistSummary) -> Unit,
    val album: (AlbumSummary) -> Unit,
    val podcast: (PodcastSummary) -> Unit,
)

@Composable
private fun HistoryList(
    entries: List<SearchHistoryEntry>,
    history: SearchHistoryStore,
    onQuery: (String) -> Unit,
    onSongClick: (Song) -> Unit,
    actions: SongActions,
    onOpenPlaylist: (PlaylistSummary) -> Unit,
    onOpenPodcast: (PodcastSummary) -> Unit,
) {
    val noticeList = androidx.compose.foundation.lazy.rememberLazyListState()
    LazyColumn(Modifier.fillMaxSize(), state = noticeList, contentPadding = androidx.compose.foundation.layout.PaddingValues(bottom = xyz.mooma0750.wave.ui.noticeBottomPadding(noticeList))) {
        if (entries.isEmpty()) return@LazyColumn
        item {
            Row(
                Modifier.fillMaxWidth().padding(start = KasaneSpace.s4, end = KasaneSpace.s1),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(stringResource(R.string.search_recent_searches), style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                TextButton(onClick = { history.clear() }) { Text(stringResource(R.string.search_clear_all)) }
            }
        }
        items(entries, key = { entry -> entryKey(entry) }) { entry ->
            HistoryRow(
                entry,
                onClick = {
                    when (entry) {
                        is SearchHistoryEntry.Query -> onQuery(entry.text)
                        is SearchHistoryEntry.Artist -> actions.openArtist(ArtistRef(entry.name, entry.browseId))
                        is SearchHistoryEntry.Album -> actions.openAlbum(AlbumRef(entry.title, entry.browseId))
                        // 押したものを履歴の先頭に上げてから開く（Windows と同じ）
                        is SearchHistoryEntry.Playlist -> {
                            history.add(entry)
                            onOpenPlaylist(PlaylistSummary(entry.playlistId, entry.title, entry.subtitle, entry.thumbnailUrl))
                        }
                        is SearchHistoryEntry.Podcast -> {
                            history.add(entry)
                            onOpenPodcast(PodcastSummary(entry.browseId, entry.title, entry.subtitle, entry.thumbnailUrl))
                        }
                        is SearchHistoryEntry.Song -> {
                            // 押した曲を履歴の先頭に上げてから再生する
                            history.add(entry)
                            onSongClick(Song(entry.videoId, entry.title, listOfNotNull(entry.subtitle?.let { ArtistRef(it, null) }), null, null, entry.thumbnailUrl))
                        }
                    }
                },
                onRemove = { history.remove(entry) },
            )
        }
    }
}

/** 打ち込み中の候補。語の候補を先に、そのまま開けるアーティスト・アルバム・曲を後に出す。 */
@Composable
private fun SuggestionList(
    suggestions: SearchSuggestions?,
    onQuery: (String) -> Unit,
    onSongClick: (Song) -> Unit,
    opener: Opener,
    actions: SongActions,
) {
    val noticeList = androidx.compose.foundation.lazy.rememberLazyListState()
    LazyColumn(Modifier.fillMaxSize(), state = noticeList, contentPadding = androidx.compose.foundation.layout.PaddingValues(bottom = xyz.mooma0750.wave.ui.noticeBottomPadding(noticeList))) {
        if (suggestions == null) return@LazyColumn
        items(suggestions.queries, key = { "q-$it" }) { query ->
            Row(
                Modifier.fillMaxWidth().clickable { onQuery(query) }.padding(horizontal = KasaneSpace.s4, vertical = KasaneSpace.s3),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(painterResource(R.drawable.ic_search), contentDescription = null)
                Spacer(Modifier.width(KasaneSpace.s4))
                Text(query, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        items(suggestions.artists, key = { "ar-${it.browseId}" }) { artist -> ArtistRow(artist) { opener.artist(artist) } }
        items(suggestions.albums, key = { "al-${it.browseId}" }) { album -> AlbumRow(album) { opener.album(album) } }
        items(suggestions.songs, key = { "s-${it.videoId}" }) { song ->
            SongRow(song, onClick = { onSongClick(song) }) { SongMenuButton(song, actions) }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Results(
    state: SearchUiState,
    viewModel: SearchViewModel,
    onSongClick: (Song) -> Unit,
    opener: Opener,
    actions: SongActions,
) {
    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = KasaneSpace.s4), horizontalArrangement = Arrangement.spacedBy(KasaneSpace.s2)) {
        SearchTab.entries.forEach { tab ->
            FilterChip(selected = state.tab == tab, onClick = { viewModel.selectTab(tab) }, label = { Text(tabLabel(tab)) })
        }
    }
    when {
        state.failure != null -> Text(failureMessage(state.failure), Modifier.padding(KasaneSpace.s4))
        state.empty && state.tab !in setOf(SearchTab.Live, SearchTab.Podcasts, SearchTab.Episodes, SearchTab.Lyrics) -> Text(stringResource(R.string.search_not_found), Modifier.padding(KasaneSpace.s4))
    }
    val openArtist = opener.artist
    val openAlbum = opener.album
    val songRow: @Composable (Song) -> Unit = { song -> SongRow(song, onClick = { onSongClick(song) }) { SongMenuButton(song, actions) } }
    val noticeList = androidx.compose.foundation.lazy.rememberLazyListState()
    LazyColumn(Modifier.fillMaxSize(), state = noticeList, contentPadding = androidx.compose.foundation.layout.PaddingValues(bottom = xyz.mooma0750.wave.ui.noticeBottomPadding(noticeList))) {
        when (state.tab) {
            SearchTab.All -> {
                // Spotify の「トップの検索結果」: 語がアーティスト名ならそのアーティスト、そうでなければ最初の曲
                val topArtist = state.artists.items.firstOrNull()?.takeIf { state.artistFirst }
                val topSong = state.songs.items.firstOrNull()
                if (topArtist != null || topSong != null) {
                    item(key = "top") {
                        SectionHeader(stringResource(R.string.search_top_result), more = false) {}
                        if (topArtist != null) {
                            TopResult(topArtist.thumbnailUrl, topArtist.name, stringResource(R.string.search_kind_artist), CircleShape) { openArtist(topArtist) }
                        } else if (topSong != null) {
                            TopResult(topSong.thumbnailUrl, topSong.title, listOf(stringResource(R.string.search_kind_song), topSong.artistsText).filter { it.isNotEmpty() }.joinToString(" • "), MaterialTheme.shapes.extraSmall) {
                                onSongClick(topSong)
                            }
                        }
                    }
                }
                // 種類ごとに少しずつ。続きは種類の絞り込みで見る
                val sections =
                    listOf(SearchTab.Songs, SearchTab.Albums, SearchTab.Artists)
                        .let { if (state.artistFirst) listOf(SearchTab.Artists) + it.minus(SearchTab.Artists) else it }
                sections.forEach { tab ->
                    val count =
                        when (tab) {
                            SearchTab.Songs -> state.songs.items.size
                            SearchTab.Albums -> state.albums.items.size
                            else -> state.artists.items.size
                        }
                    if (count == 0) return@forEach
                    item(key = "h-$tab") { SectionHeader(tabLabel(tab), more = count > PREVIEW_COUNT) { viewModel.selectTab(tab) } }
                    when (tab) {
                        SearchTab.Songs -> items(state.songs.items.take(PREVIEW_COUNT), key = { "s-${it.videoId}" }) { songRow(it) }
                        SearchTab.Albums -> items(state.albums.items.take(PREVIEW_COUNT), key = { "al-${it.browseId}" }) { AlbumRow(it) { openAlbum(it) } }
                        else -> items(state.artists.items.take(PREVIEW_COUNT), key = { "ar-${it.browseId}" }) { ArtistRow(it) { openArtist(it) } }
                    }
                }
            }
            SearchTab.Songs -> pagedItems(state.songs, { "s-$it-" }, { viewModel.loadMore(SearchTab.Songs) }) { songRow(it) }
            SearchTab.Albums -> pagedItems(state.albums, { "al-$it-" }, { viewModel.loadMore(SearchTab.Albums) }) { AlbumRow(it) { openAlbum(it) } }
            SearchTab.Artists -> pagedItems(state.artists, { "ar-$it-" }, { viewModel.loadMore(SearchTab.Artists) }) { ArtistRow(it) { openArtist(it) } }
            SearchTab.Podcasts -> {
                pagedItems(state.podcasts, { "pod-$it-" }, { viewModel.loadMore(SearchTab.Podcasts) }) { PodcastRow(it) { opener.podcast(it) } }
                notFound(state.podcasts)
            }
            SearchTab.Episodes -> {
                pagedItems(state.episodes, { "ep-$it-" }, { viewModel.loadMore(SearchTab.Episodes) }) { episode ->
                    // エピソードは曲と同じに流す（番組名がアーティストの位置に出る）。補足の行は「番組 • 日付」
                    EpisodeRow(episode, onClick = { onSongClick(episode.song) }) { SongMenuButton(episode.song, actions) }
                }
                notFound(state.episodes)
            }
            SearchTab.Live -> {
                pagedItems(state.lives, { "lv-$it-" }, { viewModel.loadMore(SearchTab.Live) }) { songRow(it) }
                if (state.lives.loaded && state.lives.items.isEmpty() && state.lives.failure == null) item { Text(stringResource(R.string.search_not_found), Modifier.padding(KasaneSpace.s4)) }
            }
            SearchTab.Lyrics -> {
                // 歌詞に語が見つかった曲を先に、見つかった行を添えて出す。見つからなかった曲は検索の順で後ろに
                pagedItems(state.lyrics, { "ly-$it-" }, {}) { hit -> LyricsHitRow(hit, onClick = { onSongClick(hit.song) }) { SongMenuButton(hit.song, actions) } }
                notFound(state.lyrics)
            }
        }
        if (state.loading) item { LoadingIndicator(Modifier.padding(KasaneSpace.s4)) }
    }
}

/** 種類で絞ったときの一覧。最後まで来たら続きを読む。 */
private fun <T> LazyListScope.pagedItems(
    list: ResultList<T>,
    keyPrefix: (Int) -> String,
    loadMore: () -> Unit,
    row: @Composable (T) -> Unit,
) {
    itemsIndexed(list.items, key = { index, _ -> keyPrefix(index) }) { index, item ->
        row(item)
        if (index == list.items.lastIndex && list.continuation != null) {
            LaunchedEffect(list.items.size) { loadMore() }
        }
    }
    if (list.loadingMore) item { LoadingIndicator(Modifier.padding(KasaneSpace.s4)) }
    if (list.failure != null && list.items.isEmpty()) item { Text(failureMessage(list.failure), Modifier.padding(KasaneSpace.s4)) }
}

/** 選んだときに読む種類（ポッドキャスト・エピソード）で、読み終えて0件だったとき。 */
private fun <T> LazyListScope.notFound(list: ResultList<T>) {
    if (list.requested && !list.loadingMore && list.failure == null && list.items.isEmpty()) {
        item { Text(stringResource(R.string.search_not_found), Modifier.padding(KasaneSpace.s4)) }
    }
}

/** ポッドキャストの番組の行（画像は角の丸い四角）。 */
@Composable
private fun PodcastRow(
    podcast: PodcastSummary,
    onClick: () -> Unit,
) {
    CardRow(podcast.thumbnailUrl, podcast.title, listOfNotNull(stringResource(R.string.search_kind_podcast), podcast.author).joinToString(" • "), MaterialTheme.shapes.small, onClick)
}

/** エピソードの行（検索の結果）。補足の行は「番組 • 日付」。 */
@Composable
private fun EpisodeRow(
    episode: PodcastEpisode,
    onClick: () -> Unit,
    trailing: @Composable () -> Unit,
) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = KasaneSpace.s4, vertical = KasaneSpace.s2), verticalAlignment = Alignment.CenterVertically) {
        coil3.compose.AsyncImage(
            model = episode.song.thumbnailUrl,
            contentDescription = null,
            modifier = Modifier.size(48.dp).clip(MaterialTheme.shapes.extraSmall),
            contentScale = ContentScale.Crop,
        )
        Spacer(Modifier.width(KasaneSpace.s3))
        Column(Modifier.weight(1f)) {
            Text(episode.song.title, maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge)
            Text(
                listOfNotNull(episode.song.artists.firstOrNull()?.name, episode.publishedText).joinToString(" • "),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        trailing()
    }
}

/** トップの検索結果の大きなカード。 */
@Composable
private fun TopResult(
    thumbnailUrl: String?,
    title: String,
    detail: String,
    shape: Shape,
    onClick: () -> Unit,
) {
    androidx.compose.material3.Card(
        onClick = onClick,
        modifier = Modifier.fillMaxWidth().padding(horizontal = KasaneSpace.s4, vertical = KasaneSpace.s1),
        colors = androidx.compose.material3.CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh),
    ) {
        Column(Modifier.padding(KasaneSpace.s4)) {
            coil3.compose.AsyncImage(model = thumbnailUrl, contentDescription = null, modifier = Modifier.size(96.dp).clip(shape), contentScale = ContentScale.Crop)
            Text(title, Modifier.padding(top = KasaneSpace.s3), style = MaterialTheme.typography.headlineSmallEmphasized, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Text(detail, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun SectionHeader(
    title: String,
    more: Boolean,
    onMore: () -> Unit,
) {
    Row(Modifier.fillMaxWidth().padding(start = KasaneSpace.s4, end = KasaneSpace.s1, top = KasaneSpace.s2), verticalAlignment = Alignment.CenterVertically) {
        Text(title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
        if (more) TextButton(onClick = onMore) { Text(stringResource(R.string.search_show_all)) }
    }
}

@Composable
private fun AlbumRow(
    album: AlbumSummary,
    onClick: () -> Unit,
) {
    CardRow(album.thumbnailUrl, album.title, album.subtitle, MaterialTheme.shapes.extraSmall, onClick)
}

@Composable
private fun ArtistRow(
    artist: ArtistSummary,
    onClick: () -> Unit,
) {
    CardRow(artist.thumbnailUrl, artist.name, artist.subtitle, CircleShape, onClick)
}

@Composable
private fun CardRow(
    thumbnailUrl: String?,
    title: String,
    subtitle: String?,
    shape: Shape,
    onClick: () -> Unit,
) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = KasaneSpace.s4, vertical = KasaneSpace.s2), verticalAlignment = Alignment.CenterVertically) {
        coil3.compose.AsyncImage(
            model = thumbnailUrl,
            contentDescription = null,
            modifier = Modifier.size(48.dp).clip(shape),
            contentScale = ContentScale.Crop,
        )
        Spacer(Modifier.width(KasaneSpace.s3))
        Column(Modifier.weight(1f)) {
            Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge)
            subtitle?.let { Text(it, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall) }
        }
    }
}

@Composable
private fun tabLabel(tab: SearchTab): String =
    when (tab) {
        SearchTab.All -> stringResource(R.string.search_tab_all)
        SearchTab.Songs -> stringResource(R.string.search_tab_songs)
        SearchTab.Albums -> stringResource(R.string.search_tab_albums)
        SearchTab.Artists -> stringResource(R.string.search_tab_artists)
        SearchTab.Podcasts -> stringResource(R.string.search_tab_podcasts)
        SearchTab.Episodes -> stringResource(R.string.search_tab_episodes)
        SearchTab.Live -> stringResource(R.string.search_tab_live)
        SearchTab.Lyrics -> stringResource(R.string.search_tab_lyrics)
    }

/** 歌詞から探した1曲。歌詞に語が見つかったら、その行を曲の下に引用する（大体合っているときは「≈」を付ける）。 */
@Composable
private fun LyricsHitRow(
    hit: LyricsHit,
    onClick: () -> Unit,
    trailing: @Composable () -> Unit,
) {
    Column(Modifier.fillMaxWidth().clickable(onClick = onClick)) {
        SongRow(hit.song, onClick = onClick, trailing = trailing)
        hit.match?.let { match ->
            Text(
                (if (match.exact) "" else "≈ ") + "“${match.line}”",
                Modifier.padding(start = 76.dp, end = KasaneSpace.s4, bottom = KasaneSpace.s2),
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.primary,
            )
        }
    }
}

private const val PREVIEW_COUNT = 4

@Composable
fun SongRow(
    song: Song,
    onClick: () -> Unit,
    /** アルバムの中では画像を出さない（Spotify と同じ）。 */
    showArtwork: Boolean = true,
    /** 左に出す番号（アーティストの人気の曲）。 */
    number: Int? = null,
    /**
     * 高く評価した曲の印（✓）を出すか。プレイリストの「おすすめの曲」の行では出さない
     * （右の「＋」（足す）と✓が並ぶと「もう入っている」に見える）。
     */
    showLiked: Boolean = true,
    /** 今鳴っている曲の行（題名を強調の色にする）。 */
    current: Boolean = false,
    /** 2行目の末尾に足す添え書き（統計の「3 回」「21:05」）。 */
    note: String? = null,
    trailing: @Composable () -> Unit = {},
) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = KasaneSpace.s4, vertical = KasaneSpace.s2), verticalAlignment = Alignment.CenterVertically) {
        number?.let { Text("$it", Modifier.width(28.dp), color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyLarge) }
        if (showArtwork) {
            coil3.compose.AsyncImage(
                model = song.thumbnailUrl,
                contentDescription = null,
                modifier = Modifier.size(48.dp).clip(MaterialTheme.shapes.extraSmall),
                contentScale = ContentScale.Crop,
            )
            Spacer(Modifier.width(KasaneSpace.s3))
        }
        Column(Modifier.weight(1f)) {
            Text(
                song.title,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                style = if (current) MaterialTheme.typography.bodyLargeEmphasized else MaterialTheme.typography.bodyLarge,
                color = if (current) MaterialTheme.colorScheme.primary else Color.Unspecified,
            )
            Row(verticalAlignment = Alignment.CenterVertically) {
            // ライブ配信は長さの代わりに印を出す
            if (song.isLive) {
                xyz.mooma0750.wave.nowplaying.LiveBadge(Modifier.padding(end = 6.dp))
            }
            Text(
                // アルバムの中では、アルバム名と長さは出さずアーティストだけ（Spotify と同じ）
                if (showArtwork) {
                    listOfNotNull(song.subtitle.takeIf { it.isNotEmpty() }, song.durationSeconds?.let { Durations.ofSeconds(it.toLong()) }, note).joinToString(" • ")
                } else {
                    song.artistsText
                },
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            }
        }
        // 高く評価した曲には印を付ける（Spotify と同じ）
        if (showLiked) xyz.mooma0750.wave.ui.LikedBadge(song.videoId)
        // 取り終えた曲にも印を付ける（ADR-0016 の 16）
        xyz.mooma0750.wave.ui.DownloadedBadge(song.videoId)
        trailing()
    }
}

private fun entryKey(entry: SearchHistoryEntry): String =
    when (entry) {
        is SearchHistoryEntry.Query -> "q-${entry.text}"
        is SearchHistoryEntry.Artist -> "ar-${entry.browseId}"
        is SearchHistoryEntry.Album -> "al-${entry.browseId}"
        is SearchHistoryEntry.Playlist -> "pl-${entry.playlistId}"
        is SearchHistoryEntry.Podcast -> "pod-${entry.browseId}"
        is SearchHistoryEntry.Song -> "s-${entry.videoId}"
    }

/** 履歴の1行。画像（アーティストは丸、語は検索のアイコン）と、種類の分かる補足の行を出す。 */
@Composable
private fun HistoryRow(
    entry: SearchHistoryEntry,
    onClick: () -> Unit,
    onRemove: () -> Unit,
) {
    val (label, detail) =
        when (entry) {
            is SearchHistoryEntry.Query -> entry.text to null
            is SearchHistoryEntry.Artist -> entry.name to stringResource(R.string.search_kind_artist)
            is SearchHistoryEntry.Album -> entry.title to listOfNotNull(stringResource(R.string.search_kind_album), entry.subtitle).joinToString(" • ")
            is SearchHistoryEntry.Playlist -> entry.title to listOfNotNull(stringResource(R.string.library_kind_playlist), entry.subtitle).joinToString(" • ")
            is SearchHistoryEntry.Podcast -> entry.title to listOfNotNull(stringResource(R.string.search_kind_podcast), entry.subtitle).joinToString(" • ")
            is SearchHistoryEntry.Song -> entry.title to listOfNotNull(stringResource(R.string.search_kind_song), entry.subtitle).joinToString(" • ")
        }
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(start = KasaneSpace.s4, top = KasaneSpace.s2, bottom = KasaneSpace.s2, end = KasaneSpace.s1),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val shape = if (entry is SearchHistoryEntry.Artist) CircleShape else MaterialTheme.shapes.extraSmall
        Box(Modifier.size(56.dp).clip(shape).background(MaterialTheme.colorScheme.surfaceVariant), contentAlignment = Alignment.Center) {
            if (entry.thumbnailUrl != null) {
                coil3.compose.AsyncImage(model = entry.thumbnailUrl, contentDescription = null, modifier = Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
            } else {
                val icon =
                    when (entry) {
                        is SearchHistoryEntry.Query -> R.drawable.ic_search
                        is SearchHistoryEntry.Artist -> R.drawable.ic_person
                        is SearchHistoryEntry.Album -> R.drawable.ic_album
                        is SearchHistoryEntry.Playlist -> R.drawable.ic_queue_music
                        is SearchHistoryEntry.Podcast -> R.drawable.ic_headphones
                        is SearchHistoryEntry.Song -> R.drawable.ic_music_note
                    }
                Icon(painterResource(icon), contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        Spacer(Modifier.width(KasaneSpace.s3))
        Column(Modifier.weight(1f)) {
            Text(label, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge)
            detail?.let { Text(it, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
        IconAction(R.drawable.ic_close, stringResource(R.string.search_remove_history), onRemove)
    }
}
