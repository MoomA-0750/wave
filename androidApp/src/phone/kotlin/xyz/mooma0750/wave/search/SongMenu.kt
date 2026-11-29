package xyz.mooma0750.wave.search

import xyz.mooma0750.wave.core.music.Feed
import androidx.annotation.DrawableRes
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import xyz.mooma0750.wave.R
import xyz.mooma0750.wave.core.music.Song
import xyz.mooma0750.wave.navigation.SongActions
import xyz.mooma0750.wave.ui.IconAction
import xyz.mooma0750.wave.ui.MenuIcon
import kasane.KasaneSpace
/**
 * 曲のメニュー（Spotify の「⋯」と同じく、下からのシートに曲の画像と名前、その下に操作）。
 * キューへの追加・プレイリストへの追加・曲のラジオ・アーティストとアルバムのページへの移動。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SongMenuButton(
    song: Song,
    actions: SongActions,
    /** 画面ごとの追加の項目（プレイリストから外す など）。 */
    extraItems: List<Pair<String, () -> Unit>> = emptyList(),
    /** 通常の項目の末尾に足す項目（アイコン・文言・操作）。統計の「対応づける」など。 */
    endItems: List<MenuEndItem> = emptyList(),
) {
    var open by remember { mutableStateOf(false) }
    IconAction(R.drawable.ic_more_vert, stringResource(R.string.search_menu), { open = true })
    if (open) SongMenuSheet(song, actions, onDismiss = { open = false }, extraItems = extraItems, endItems = endItems)
}

/** 曲のメニューのシート。「⋯」のボタンのほか、カードの長押しからも開く（Spotify と同じ）。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SongMenuSheet(
    song: Song,
    actions: SongActions,
    onDismiss: () -> Unit,
    extraItems: List<Pair<String, () -> Unit>> = emptyList(),
    endItems: List<MenuEndItem> = emptyList(),
) {
    val close = onDismiss
    ModalBottomSheet(onDismissRequest = close) {
        Column(Modifier.navigationBarsPadding()) {
            Row(Modifier.padding(horizontal = KasaneSpace.s4, vertical = KasaneSpace.s2), verticalAlignment = Alignment.CenterVertically) {
                coil3.compose.AsyncImage(
                    model = song.thumbnailUrl,
                    contentDescription = null,
                    modifier = Modifier.size(56.dp).clip(MaterialTheme.shapes.extraSmall),
                    contentScale = ContentScale.Crop,
                )
                Column(Modifier.padding(start = KasaneSpace.s3)) {
                    Text(song.title, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMediumEmphasized)
                    Text(song.subtitle, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            HorizontalDivider(Modifier.padding(vertical = KasaneSpace.s1))
            SongMenuItems(song, actions, close, extraItems, endItems = endItems)
            Spacer(Modifier.height(KasaneSpace.s2))
        }
    }
}

/** 曲の操作の並び（曲のメニューのシートと、曲の画面で共通）。 */
@Composable
fun SongMenuItems(
    song: Song,
    actions: SongActions,
    close: () -> Unit = {},
    extraItems: List<Pair<String, () -> Unit>> = emptyList(),
    /** 曲の画面では再生ボタンが曲のラジオを始めるので出さない。 */
    showRadio: Boolean = true,
    /** 曲の画面の中では、その画面を開き直す項目を出さない。 */
    showOpenSong: Boolean = true,
    endItems: List<MenuEndItem> = emptyList(),
) {
    // RSS のエピソードは YouTube の曲ではない（プレイリスト・ラジオ・共有のリンクが無い。ADR-0012）
    val external = Feed.isExternal(song.videoId)
    if (!external) {
        MenuRow(R.drawable.ic_add_circle, stringResource(R.string.search_add_to_playlist)) {
            close()
            actions.addToPlaylist(song)
        }
    }
    // 高く評価した曲に足す・外す（Spotify の「お気に入りに追加」。Mac・Windows・iPhone と同じ）
    if (!external) {
        actions.setLiked?.let { setLiked ->
            val liked = song.videoId in xyz.mooma0750.wave.ui.LocalLikedIds.current
            MenuRow(
                if (liked) R.drawable.ic_check_circle else R.drawable.ic_add_circle,
                stringResource(if (liked) R.string.search_remove_from_liked else R.string.search_add_to_liked),
                tint = if (liked) MaterialTheme.colorScheme.primary else null,
            ) {
                close()
                setLiked(song, !liked)
            }
        }
    }
    // ダウンロード・ダウンロードを削除（ADR-0016 の 16）。ライブ配信は取らない。
    // 丸ごと取ったものの中の曲は、その丸ごとのものを消すまで残るので、ここでは消す項目を出さない
    if (!song.isLive && song.videoId !in xyz.mooma0750.wave.ui.LocalCollectionOnlyDownloads.current) {
        actions.setDownloaded?.let { setDownloaded ->
            val downloaded = song.videoId in xyz.mooma0750.wave.ui.LocalDownloadedIds.current
            MenuRow(
                if (downloaded) R.drawable.ic_delete else R.drawable.ic_download,
                stringResource(if (downloaded) R.string.downloads_remove else R.string.downloads_download),
            ) {
                close()
                setDownloaded(song, !downloaded)
            }
        }
    }
    // キューの中の曲（再生中の曲も）も、もう一度「次に再生」「キューに追加」できる（Mac・Windows・iPhone と同じ）
    MenuRow(R.drawable.ic_playlist_play, stringResource(R.string.search_play_next)) {
        close()
        actions.playNext(song)
    }
    MenuRow(R.drawable.ic_queue_music, stringResource(R.string.search_add_to_queue)) {
        close()
        actions.addToQueue(song)
    }
    if (showRadio && !external) {
        MenuRow(R.drawable.ic_graphic_eq, stringResource(R.string.search_start_radio)) {
            close()
            actions.startRadio(song)
        }
    }
    extraItems.forEach { (label, action) ->
        MenuRow(R.drawable.ic_delete, label) {
            close()
            action()
        }
    }
    song.album?.takeIf { it.browseId != null }?.let { album ->
        MenuRow(R.drawable.ic_album, stringResource(R.string.search_go_to_album)) {
            close()
            actions.openAlbum(album)
        }
    }
    // チャンネル（browseId が無いもの）は開けない
    song.artists.filter { it.browseId != null }.forEach { artist ->
        MenuRow(R.drawable.ic_person, if (song.artists.size > 1) stringResource(R.string.search_go_to_artist_named, artist.name) else stringResource(R.string.search_go_to_artist)) {
            close()
            actions.openArtist(artist)
        }
    }
    val context = androidx.compose.ui.platform.LocalContext.current
    // RSS のエピソードには曲の画面が無い（iPhone と同じ）
    if (showOpenSong && !external) {
        MenuRow(R.drawable.ic_music_note, stringResource(R.string.search_open_song)) {
            close()
            actions.openSong(song)
        }
    }
    // 押すと画面を出さずにこの曲を鳴らすショートカットをホーム画面に置く（ランチャーが受け付けるときだけ）
    if (!external && xyz.mooma0750.wave.widget.PlayShortcuts.canPin(context)) {
        MenuRow(R.drawable.ic_home_outline, stringResource(R.string.shortcut_add_to_home)) {
            close()
            xyz.mooma0750.wave.widget.PlayShortcuts.pin(context, xyz.mooma0750.wave.widget.WidgetItem.of(song))
        }
    }
    if (!external) {
        MenuRow(R.drawable.ic_share, stringResource(R.string.search_share)) {
            close()
            shareSong(context, song)
        }
    }
    endItems.forEach { item ->
        MenuRow(item.icon, item.label) {
            close()
            item.onClick()
        }
    }
}

/** 曲のメニューの末尾に足す項目。 */
data class MenuEndItem(
    @DrawableRes val icon: Int,
    val label: String,
    val onClick: () -> Unit,
)

@Composable
internal fun MenuRow(
    @DrawableRes icon: Int,
    label: String,
    tint: Color? = null,
    onClick: () -> Unit,
) {
    ListItem(
        headlineContent = { Text(label) },
        leadingContent = { if (tint != null) androidx.compose.material3.Icon(androidx.compose.ui.res.painterResource(icon), contentDescription = null, tint = tint) else MenuIcon(icon) },
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        modifier = Modifier.clickable(onClick = onClick),
    )
}
