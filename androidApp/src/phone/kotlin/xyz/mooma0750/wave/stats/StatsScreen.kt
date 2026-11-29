package xyz.mooma0750.wave.stats

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DatePicker
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.rememberDatePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kasane.KasaneSpace
import kotlinx.coroutines.launch
import xyz.mooma0750.wave.R
import xyz.mooma0750.wave.core.music.Song
import xyz.mooma0750.wave.core.stats.Day
import xyz.mooma0750.wave.core.stats.HistoryImport
import xyz.mooma0750.wave.core.stats.ListenEntry
import xyz.mooma0750.wave.core.stats.ListenStats
import xyz.mooma0750.wave.core.stats.SpotifyHistoryImport
import xyz.mooma0750.wave.core.stats.TakeoutImport
import xyz.mooma0750.wave.core.stats.Zone
import xyz.mooma0750.wave.navigation.SongActions
import xyz.mooma0750.wave.search.MenuEndItem
import xyz.mooma0750.wave.search.MenuRow
import xyz.mooma0750.wave.search.SongMenuButton
import xyz.mooma0750.wave.search.SongRow
import xyz.mooma0750.wave.ui.BackButton
import xyz.mooma0750.wave.ui.ChoiceButtonGroup
import xyz.mooma0750.wave.ui.IconAction

private fun unmatched(song: Song) = song.videoId.startsWith("spotify:")

/** 統計と再生履歴の画面（ADR-0018。Windows の StatsPage と同じ並び）。 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun StatsScreen(
    viewModel: StatsViewModel,
    reader: HistoryFileReader,
    recording: Boolean,
    playingId: String?,
    actions: SongActions,
    /** 画面に出ている順の曲と、押した位置から再生する。 */
    onPlay: (songs: List<Song>, index: Int) -> Unit,
    onPlayArtist: (songs: List<Song>, playlistId: String?, continuation: String?, shuffle: Boolean) -> Unit,
    onOpenArtist: (browseId: String, name: String) -> Unit,
    onBack: () -> Unit,
    bottomBar: @Composable () -> Unit = {},
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var importOpen by remember { mutableStateOf(false) }
    var matching by remember { mutableStateOf<ListenEntry?>(null) }
    var pickingFrom by remember { mutableStateOf(false) }
    var pickingTo by remember { mutableStateOf(false) }
    val today = remember { xyz.mooma0750.wave.stats.localZone().dayOf(System.currentTimeMillis()) }
    val zone = remember { xyz.mooma0750.wave.stats.localZone() }
    val todayText = stringResource(R.string.stats_today)
    val yesterdayText = stringResource(R.string.stats_yesterday)

    fun playFrom(
        rows: List<StatsSongRow>,
        clicked: StatsSongRow,
    ) {
        // Spotify の取り込みで YouTube Music に見つからなかった曲は再生できないので、キューに入れない
        if (unmatched(clicked.song)) {
            Toast.makeText(context, R.string.stats_unmatched_cannot_play, Toast.LENGTH_SHORT).show()
            return
        }
        val playable = rows.filter { !unmatched(it.song) }
        val index = playable.indexOfFirst { it === clicked }
        if (index >= 0) onPlay(playable.map { it.song }, index)
    }

    Scaffold(
        topBar = { TopAppBar(title = { Text(stringResource(R.string.library_history_title)) }, navigationIcon = { BackButton(onBack) }) },
        bottomBar = bottomBar,
    ) { padding ->
        val listState = rememberLazyListState()
        LazyColumn(Modifier.fillMaxSize().padding(padding), state = listState, contentPadding = androidx.compose.foundation.layout.PaddingValues(bottom = xyz.mooma0750.wave.ui.noticeBottomPadding(listState))) {
            item("period") {
                ChoiceButtonGroup(
                    labels =
                        listOf(
                            stringResource(R.string.stats_period_week),
                            stringResource(R.string.stats_period_month),
                            stringResource(R.string.stats_period_year),
                            stringResource(R.string.stats_period_all),
                            stringResource(R.string.stats_period_custom),
                        ),
                    selected = state.mode.ordinal,
                    onSelect = { viewModel.select(StatsMode.entries[it]) },
                    modifier = Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = KasaneSpace.s4, vertical = KasaneSpace.s2),
                )
            }
            if (state.mode == StatsMode.Custom) {
                item("range") {
                    Row(Modifier.padding(horizontal = KasaneSpace.s4), horizontalArrangement = Arrangement.spacedBy(KasaneSpace.s2), verticalAlignment = Alignment.CenterVertically) {
                        OutlinedButton(onClick = { pickingFrom = true }) { Text(stringResource(R.string.stats_range_from) + "  " + state.from) }
                        OutlinedButton(onClick = { pickingTo = true }) { Text(stringResource(R.string.stats_range_to) + "  " + state.to) }
                    }
                }
            }
            item("import") {
                OutlinedButton(onClick = { importOpen = true }, Modifier.padding(horizontal = KasaneSpace.s4, vertical = KasaneSpace.s2)) { Text(stringResource(R.string.stats_import_button)) }
            }
            if (!state.loaded) item("loading") { LoadingIndicator(Modifier.padding(KasaneSpace.s4)) }
            if (state.loaded && state.empty) {
                item("empty") { Text(stringResource(if (recording) R.string.stats_empty else R.string.stats_empty_off), Modifier.padding(KasaneSpace.s4), color = MaterialTheme.colorScheme.onSurfaceVariant) }
            }
            val summary = state.summary
            if (state.loaded && !state.empty && summary != null) {
                item("tiles") {
                    Column(Modifier.padding(horizontal = KasaneSpace.s4, vertical = KasaneSpace.s2), verticalArrangement = Arrangement.spacedBy(KasaneSpace.s3)) {
                        Row(Modifier.fillMaxWidth()) {
                            StatsTile(summary.plays.toString(), stringResource(R.string.stats_tile_plays), Modifier.weight(1f))
                            StatsTile(durationText(summary.seconds), stringResource(R.string.stats_tile_time), Modifier.weight(1f))
                        }
                        Row(Modifier.fillMaxWidth()) {
                            StatsTile(summary.distinctSongs.toString(), stringResource(R.string.stats_tile_songs), Modifier.weight(1f))
                            StatsTile("${summary.currentStreak} / ${summary.longestStreak}", stringResource(R.string.stats_tile_streak), Modifier.weight(1f))
                        }
                        val a = summary.longestStart
                        val b = summary.longestEnd
                        if (a != null && b != null) {
                            Text(stringResource(R.string.stats_longest_streak, a.toString(), b.toString()), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
                if (state.topSongs.isNotEmpty()) {
                    item("top-songs-h") { SectionTitle(stringResource(R.string.stats_top_songs)) }
                    itemsIndexed(state.topSongs, key = { _, r -> "top-${r.entry.videoId}" }) { _, row ->
                        StatsSongListRow(row, playingId, actions, onClick = { playFrom(state.topSongs, row) }, onMatch = { matching = it }, note = stringResource(R.string.stats_plays_count, row.noteCount ?: 0), showNumber = true)
                    }
                }
                if (state.topArtists.isNotEmpty()) {
                    item("top-artists-h") { SectionTitle(stringResource(R.string.stats_top_artists)) }
                    itemsIndexed(state.topArtists, key = { _, r -> "artist-${r.name}" }) { index, row ->
                        ArtistRow(
                            index + 1,
                            row,
                            onPlay = { shuffle ->
                                scope.launch { viewModel.artistPlay(row.name)?.let { onPlayArtist(it.songs, it.playlistId, it.continuation, shuffle) } }
                            },
                            onOpen = { scope.launch { viewModel.artistId(row.name)?.let { onOpenArtist(it, row.name) } } },
                        )
                    }
                }
                if (summary.byDevice.isNotEmpty()) {
                    item("devices-h") { SectionTitle(stringResource(R.string.stats_by_device)) }
                    itemsIndexed(summary.byDevice, key = { _, r -> "device-${r.key}" }) { index, r ->
                        RankRow(index + 1, null, round = false, name = deviceName(r.name, state.deviceId), detail = stringResource(R.string.stats_plays_and_time, r.plays, durationText(r.seconds)), onClick = null, menu = {})
                    }
                }
                if (state.history.isNotEmpty()) {
                    item("history-h") { SectionTitle(stringResource(R.string.stats_history)) }
                    val rows = state.history
                    itemsIndexed(rows, key = { _, r -> "h-${r.entry.id}" }) { index, row ->
                        val day = zone.dayOf(row.entry.playedAtMs)
                        val previous = rows.getOrNull(index - 1)?.let { zone.dayOf(it.entry.playedAtMs) }
                        if (day != previous) {
                            val title =
                                when (day) {
                                    today -> todayText
                                    today.plusDays(-1) -> yesterdayText
                                    else -> stringResource(R.string.stats_date, day.year, day.month, day.dayOfMonth)
                                }
                            Text(title, Modifier.padding(start = KasaneSpace.s4, top = KasaneSpace.s4, bottom = KasaneSpace.s1), style = MaterialTheme.typography.titleSmall)
                        }
                        StatsSongListRow(row, playingId, actions, onClick = { playFrom(rows, row) }, onMatch = { matching = it }, note = timeText(row.entry.playedAtMs, zone), showNumber = false)
                        // 一番下まで来たら、続きを自動で足す
                        if (index == rows.lastIndex && rows.size < state.historyTotal) LaunchedEffect(rows.size) { viewModel.loadMore() }
                    }
                    if (state.history.size < state.historyTotal) {
                        item("more") { TextButton(onClick = viewModel::loadMore, Modifier.padding(horizontal = KasaneSpace.s2)) { Text(stringResource(R.string.stats_more)) } }
                    }
                }
                if (state.resolving) item("resolving") { LoadingIndicator(Modifier.padding(KasaneSpace.s4).size(32.dp)) }
            }
        }
    }

    if (pickingFrom) DayPickerDialog(state.from, onPick = { viewModel.setFrom(it); pickingFrom = false }, onDismiss = { pickingFrom = false })
    if (pickingTo) DayPickerDialog(state.to, onPick = { viewModel.setTo(it); pickingTo = false }, onDismiss = { pickingTo = false })
    if (importOpen) ImportDialog(reader, onDismiss = { importOpen = false })
    matching?.let { entry ->
        MatchDialog(
            entry,
            search = viewModel::searchSongs,
            onPick = {
                viewModel.setMatch(entry, it)
                matching = null
            },
            onDismiss = { matching = null },
        )
    }
}

@Composable
private fun SectionTitle(text: String) {
    Text(text, Modifier.padding(start = KasaneSpace.s4, top = KasaneSpace.s5, end = KasaneSpace.s4, bottom = KasaneSpace.s1), style = MaterialTheme.typography.titleMediumEmphasized)
}

@Composable
private fun StatsTile(
    value: String,
    label: String,
    modifier: Modifier = Modifier,
) {
    Column(modifier) {
        Text(value, style = MaterialTheme.typography.headlineMediumEmphasized, maxLines = 1)
        Text(label, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun durationText(seconds: Long): String =
    if (seconds >= 3600) stringResource(R.string.stats_duration_hm, seconds / 3600, seconds % 3600 / 60) else stringResource(R.string.stats_duration_m, seconds / 60)

private fun timeText(
    ms: Long,
    zone: Zone,
): String {
    val local = ms + zone.offsetMs(ms)
    val minutes = local.mod(Zone.DAY_MS) / 60_000
    return "%02d:%02d".format(minutes / 60, minutes % 60)
}

@Composable
private fun deviceName(
    id: String,
    thisDevice: String,
): String =
    when {
        id.startsWith(SpotifyHistoryImport.DEVICE_PREFIX) -> stringResource(R.string.stats_device_spotify, id.removePrefix(SpotifyHistoryImport.DEVICE_PREFIX))
        id == TakeoutImport.DEVICE_ID -> stringResource(R.string.stats_device_takeout)
        id == HistoryImport.DEVICE_ID -> stringResource(R.string.stats_device_youtube)
        id == thisDevice -> stringResource(R.string.stats_device_this)
        else -> stringResource(R.string.stats_device_other, id.take(6))
    }

/** 曲の行（アルバム等の曲一覧と同じ SongRow）。3 点のメニューの末尾に、対応づけ（と Spotify のリンクのコピー）を足す。 */
@Composable
private fun StatsSongListRow(
    row: StatsSongRow,
    playingId: String?,
    actions: SongActions,
    onClick: () -> Unit,
    onMatch: (ListenEntry) -> Unit,
    note: String,
    showNumber: Boolean,
) {
    val context = LocalContext.current
    val song = row.song
    val entry = row.entry
    val matchLabel = stringResource(if (unmatched(song)) R.string.stats_match else R.string.stats_match_other)
    val copy =
        if (entry.source == ListenStats.SOURCE_SPOTIFY_IMPORT) {
            MenuEndItem(R.drawable.ic_share, stringResource(R.string.stats_copy_spotify)) { copyText(context, SpotifyHistoryImport.linkOf(entry.videoId, entry.title, entry.artist)) }
        } else {
            null
        }
    val end = listOfNotNull(MenuEndItem(R.drawable.ic_search, matchLabel) { onMatch(entry) }, copy)
    SongRow(song, onClick = onClick, number = if (showNumber) row.number else null, current = playingId != null && song.videoId == playingId, note = note) {
        if (unmatched(song)) UnmatchedMenuButton(end) else SongMenuButton(song, actions, endItems = end)
    }
}

/** 見つからなかった曲（Spotify の取り込みで対応が無いもの）のメニュー。対応づけとリンクのコピーだけ。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun UnmatchedMenuButton(items: List<MenuEndItem>) {
    var open by remember { mutableStateOf(false) }
    IconAction(R.drawable.ic_more_vert, stringResource(R.string.stats_menu), { open = true })
    if (open) {
        ModalBottomSheet(onDismissRequest = { open = false }) {
            Column(Modifier.navigationBarsPadding()) {
                items.forEach { item ->
                    MenuRow(item.icon, item.label) {
                        open = false
                        item.onClick()
                    }
                }
                Spacer(Modifier.height(KasaneSpace.s2))
            }
        }
    }
}

private fun copyText(
    context: Context,
    text: String,
) {
    context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText("spotify", text))
}

/** 曲の行と同じ寸法（画像 48・番号 28）の行。画像が無いものはアイコン。 */
@Composable
private fun RankRow(
    number: Int,
    imageUrl: String?,
    round: Boolean,
    name: String,
    detail: String,
    onClick: (() -> Unit)?,
    menu: @Composable () -> Unit,
    icon: Int? = null,
) {
    Row(
        Modifier.fillMaxWidth().then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier).padding(horizontal = KasaneSpace.s4, vertical = KasaneSpace.s2),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("$number", Modifier.width(28.dp), color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyLarge)
        val shape = if (round) CircleShape else MaterialTheme.shapes.extraSmall
        Box(Modifier.size(48.dp).clip(shape), contentAlignment = Alignment.Center) {
            if (imageUrl != null) {
                coil3.compose.AsyncImage(model = imageUrl, contentDescription = null, modifier = Modifier.size(48.dp), contentScale = ContentScale.Crop)
            } else if (icon != null) {
                androidx.compose.material3.Icon(painterResource(icon), contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        Spacer(Modifier.width(KasaneSpace.s3))
        Column(Modifier.weight(1f)) {
            Text(name, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge)
            Text(detail, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        menu()
    }
}

/** アーティストの行。押すとそのアーティストの曲を流し、3 点のメニューに「再生」「シャッフル再生」「アーティストのページを開く」。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ArtistRow(
    number: Int,
    row: StatsArtistRow,
    onPlay: (shuffle: Boolean) -> Unit,
    onOpen: () -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    RankRow(
        number,
        row.thumbnailUrl,
        round = true,
        name = row.name,
        detail = stringResource(R.string.stats_plays_and_time, row.plays, durationText(row.seconds)),
        onClick = { onPlay(false) },
        menu = { IconAction(R.drawable.ic_more_vert, stringResource(R.string.stats_menu), { open = true }) },
        icon = R.drawable.ic_person,
    )
    if (open) {
        ModalBottomSheet(onDismissRequest = { open = false }) {
            Column(Modifier.navigationBarsPadding()) {
                Text(row.name, Modifier.padding(horizontal = KasaneSpace.s4, vertical = KasaneSpace.s2), style = MaterialTheme.typography.titleMediumEmphasized, maxLines = 1, overflow = TextOverflow.Ellipsis)
                HorizontalDivider(Modifier.padding(vertical = KasaneSpace.s1))
                MenuRow(R.drawable.ic_play_arrow, stringResource(R.string.stats_artist_play)) { open = false; onPlay(false) }
                MenuRow(R.drawable.ic_shuffle, stringResource(R.string.stats_artist_shuffle)) { open = false; onPlay(true) }
                MenuRow(R.drawable.ic_person, stringResource(R.string.stats_artist_open)) { open = false; onOpen() }
                Spacer(Modifier.height(KasaneSpace.s2))
            }
        }
    }
}

/** どの日も選べる日付選び。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DayPickerDialog(
    initial: Day,
    onPick: (Day) -> Unit,
    onDismiss: () -> Unit,
) {
    val picker = rememberDatePickerState(initialSelectedDateMillis = initial.epochDay * Zone.DAY_MS)
    DatePickerDialog(
        onDismissRequest = onDismiss,
        confirmButton = { TextButton(onClick = { picker.selectedDateMillis?.let { onPick(Day(it.floorDiv(Zone.DAY_MS))) } ?: onDismiss() }) { Text(stringResource(R.string.stats_date_ok)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.stats_date_cancel)) } },
    ) { DatePicker(picker) }
}

/** 履歴の取り込みの案内（Google Takeout の手順とリンク・ファイルかフォルダを選ぶ）。Spotify の案内は出さない。 */
@Composable
private fun ImportDialog(
    reader: HistoryFileReader,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val uriHandler = LocalUriHandler.current
    var message by remember { mutableStateOf<Int?>(null) }
    var result by remember { mutableStateOf<HistoryFileReader.Result?>(null) }
    var working by remember { mutableStateOf(false) }

    fun run(
        files: List<Uri>,
        trees: List<Uri>,
    ) {
        working = true
        scope.launch {
            result = reader.import(files, trees)
            working = false
        }
    }
    val pickFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { if (it.isNotEmpty()) run(it, emptyList()) }
    val pickTree = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { if (it != null) run(emptyList(), listOf(it)) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.stats_import_title)) },
        text = {
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(KasaneSpace.s2)) {
                Text(stringResource(R.string.stats_import_google_title), style = MaterialTheme.typography.titleSmallEmphasized)
                Text(stringResource(R.string.stats_import_google_body), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                TextButton(onClick = { uriHandler.openUri("https://takeout.google.com/") }) { Text(stringResource(R.string.stats_import_takeout_link)) }
                Button(onClick = { pickFiles.launch(arrayOf("*/*")) }, enabled = !working) { Text(stringResource(R.string.stats_import_pick_files)) }
                OutlinedButton(onClick = { pickTree.launch(null) }, enabled = !working) { Text(stringResource(R.string.stats_import_pick_folder)) }
                if (working) Text(stringResource(R.string.stats_import_working))
                result?.let { r ->
                    Text(
                        when {
                            r.failed -> stringResource(R.string.stats_import_failed)
                            r.files == 0 -> stringResource(R.string.stats_import_none)
                            else -> stringResource(R.string.stats_import_done, r.google, r.spotify)
                        },
                        style = MaterialTheme.typography.bodyMedium,
                    )
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.stats_import_close)) } },
    )
}

/** YouTube Music で曲を探して選び、この曲名・アーティストの対応として覚える。 */
@Composable
private fun MatchDialog(
    entry: ListenEntry,
    search: suspend (String) -> List<Song>?,
    onPick: (Song) -> Unit,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var query by remember { mutableStateOf("${entry.title} ${entry.artist}") }
    var found by remember { mutableStateOf<List<Song>>(emptyList()) }
    var selected by remember { mutableStateOf<Song?>(null) }
    var status by remember { mutableStateOf<Int?>(R.string.stats_match_searching) }

    fun doSearch() {
        status = R.string.stats_match_searching
        scope.launch {
            val songs = search(query.trim())
            found = songs.orEmpty()
            selected = null
            status = if (songs == null) R.string.stats_match_failed else if (songs.isEmpty()) R.string.stats_match_none else null
        }
    }
    LaunchedEffect(Unit) { doSearch() }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.stats_match_title)) },
        text = {
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(KasaneSpace.s2)) {
                Text("${entry.title} • ${entry.artist}", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(KasaneSpace.s2)) {
                    // 日本語入力の変換を確定する Enter では探さない（キーボードの検索キーだけで探す）
                    OutlinedTextField(
                        query,
                        { query = it },
                        Modifier.weight(1f),
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                        keyboardActions = KeyboardActions(onSearch = { doSearch() }),
                    )
                    TextButton(onClick = { doSearch() }) { Text(stringResource(R.string.stats_match_search)) }
                }
                status?.let { Text(stringResource(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                LazyColumn(Modifier.height(320.dp)) {
                    itemsIndexed(found, key = { i, s -> "$i-${s.videoId}" }) { _, song -> SongRow(song, onClick = { selected = song }, showLiked = false, current = selected === song) }
                }
            }
        },
        confirmButton = { TextButton(onClick = { selected?.let(onPick) }, enabled = selected != null) { Text(stringResource(R.string.stats_match_confirm)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.stats_import_close)) } },
    )
}
