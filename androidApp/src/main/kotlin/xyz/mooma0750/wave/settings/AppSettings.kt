package xyz.mooma0750.wave.settings

import xyz.mooma0750.wave.library.PlaylistOrderStore
import xyz.mooma0750.wave.core.music.PlaylistOrder
import androidx.datastore.preferences.core.stringPreferencesKey
import android.content.Context
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.preferencesDataStore
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.catch
import java.io.IOException
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map

private val Context.settingsDataStore: DataStore<Preferences> by preferencesDataStore(name = "settings")

/** Claude の中継の接続先（QR の waveai://pair?u=&t=&n= から読む）。 */
data class AiBridgeConfig(
    val url: String,
    val token: String,
    /** 中継の動いている機械の名前（表示用）。 */
    val name: String? = null,
) {
    companion object {
        /** QR の中身を読む。形が違えば null。接続先は https か、この端末の中（127.0.0.1）だけ受ける。 */
        fun parse(text: String): AiBridgeConfig? {
            val uri = runCatching { android.net.Uri.parse(text.trim()) }.getOrNull() ?: return null
            if (uri.scheme != "waveai" || uri.host != "pair") return null
            val url = uri.getQueryParameter("u")?.trimEnd('/') ?: return null
            val token = uri.getQueryParameter("t")?.takeIf { it.isNotBlank() } ?: return null
            return AiBridgeConfig(url, token, uri.getQueryParameter("n")).takeIf { it.urlAllowed() }
        }
    }

    fun urlAllowed(): Boolean = url.startsWith("https://") || url.startsWith("http://127.0.0.1:") || url.startsWith("http://localhost:")
}

/** 認証情報とは別の、アプリの設定。 */
class AppSettings(
    context: Context,
) {
    private val store = context.applicationContext.settingsDataStore

    /** 再生履歴を YouTube Music に送るか（ADR-0006 の 7、既定は送る）。 */
    val historyEnabled: Flow<Boolean> =
        store.data
            .map { it[HISTORY_ENABLED] ?: true }
            // 読めなければ送らない側に倒す（再生サービス・画面を落とさない）
            .catch { if (it is IOException) emit(false) else throw it }

    suspend fun isHistoryEnabled(): Boolean = historyEnabled.first()

    suspend fun setHistoryEnabled(enabled: Boolean) {
        store.edit { it[HISTORY_ENABLED] = enabled }
    }

    /** 統計のために、この端末で聴いた記録を残すか（ADR-0018。既定は残す）。 */
    val recordListens: Flow<Boolean> =
        store.data
            .map { it[RECORD_LISTENS] ?: true }
            .catch { if (it is IOException) emit(false) else throw it }

    suspend fun isRecordListensEnabled(): Boolean = recordListens.first()

    suspend fun setRecordListens(enabled: Boolean) {
        store.edit { it[RECORD_LISTENS] = enabled }
    }

    /** 聴取ログをグループのほかの端末と同期するか（ADR-0018。既定は同期する）。切れば中継へ送らず、受け取りも頼まない。 */
    val syncListens: Flow<Boolean> =
        store.data
            .map { it[SYNC_LISTENS] ?: true }
            .catch { if (it is IOException) emit(true) else throw it }

    suspend fun setSyncListens(enabled: Boolean) {
        store.edit { it[SYNC_LISTENS] = enabled }
    }

    /** 登録したアーティストの新作を通知で知らせるか（既定は知らせる）。 */
    val releaseNotices: Flow<Boolean> =
        store.data
            .map { it[RELEASE_NOTICES] ?: true }
            .catch { if (it is IOException) emit(false) else throw it }

    suspend fun setReleaseNotices(enabled: Boolean) {
        store.edit { it[RELEASE_NOTICES] = enabled }
    }

    /**
     * 曲名・アーティスト名を、YouTube が画面の言語に合わせて書き換える前の表記で出すか（洋楽をカタカナに、邦楽をローマ字にしない）。
     * 既定は出さない（YouTube への読み取りが倍になる）。
     */
    val originalTitles: Flow<Boolean> =
        store.data
            .map { it[ORIGINAL_TITLES] ?: false }
            .catch { if (it is IOException) emit(false) else throw it }

    suspend fun setOriginalTitles(enabled: Boolean) {
        store.edit { it[ORIGINAL_TITLES] = enabled }
    }

    /** 再生中に、通知センターにキュー（次に流れる曲）を出すか。既定は出さない。 */
    val queueNotice: Flow<Boolean> =
        store.data
            .map { it[QUEUE_NOTICE] ?: false }
            .catch { if (it is IOException) emit(false) else throw it }

    suspend fun setQueueNotice(enabled: Boolean) {
        store.edit { it[QUEUE_NOTICE] = enabled }
    }

    /** wave が裏にいる間、ほかのアプリの上に再生の丸（引き出すとミニプレーヤー）を重ねて出すか。既定は出さない。 */
    val playerOverlay: Flow<Boolean> =
        store.data
            .map { it[PLAYER_OVERLAY] ?: false }
            .catch { if (it is IOException) emit(false) else throw it }

    suspend fun setPlayerOverlay(enabled: Boolean) {
        store.edit { it[PLAYER_OVERLAY] = enabled }
    }

    /** 時計: スマホで再生が始まったら、時計に再生画面を出すか（既定は出す）。 */
    val openOnPhonePlayback: Flow<Boolean> =
        store.data
            .map { it[OPEN_ON_PHONE_PLAYBACK] ?: true }
            .catch { if (it is IOException) emit(false) else throw it }

    suspend fun setOpenOnPhonePlayback(enabled: Boolean) {
        store.edit { it[OPEN_ON_PHONE_PLAYBACK] = enabled }
    }

    /** Claude の中継（ai-bridge）の接続先とトークン。設定していなければ null。 */
    val aiBridge: Flow<AiBridgeConfig?> =
        store.data
            .map { prefs -> prefs[AI_URL]?.let { url -> prefs[AI_TOKEN]?.let { AiBridgeConfig(url, it, prefs[AI_NAME]) } } }
            .catch { if (it is IOException) emit(null) else throw it }

    suspend fun setAiBridge(config: AiBridgeConfig?) {
        store.edit {
            if (config == null) {
                it.remove(AI_URL)
                it.remove(AI_TOKEN)
                it.remove(AI_NAME)
            } else {
                it[AI_URL] = config.url
                it[AI_TOKEN] = config.token
                config.name?.let { name -> it[AI_NAME] = name } ?: it.remove(AI_NAME)
            }
        }
    }

    /** マイライブラリの並べ方（Windows・Mac・iPhone と同じく覚えておく）。選んでいなければ「最近」。 */
    val librarySort: Flow<xyz.mooma0750.wave.library.LibrarySort> =
        store.data
            .map { prefs -> prefs[LIBRARY_SORT]?.let { name -> xyz.mooma0750.wave.library.LibrarySort.entries.firstOrNull { it.name == name } } ?: xyz.mooma0750.wave.library.LibrarySort.Recents }
            .catch { if (it is IOException) emit(xyz.mooma0750.wave.library.LibrarySort.Recents) else throw it }

    suspend fun setLibrarySort(sort: xyz.mooma0750.wave.library.LibrarySort) {
        store.edit { it[LIBRARY_SORT] = sort.name }
    }

    /** マイライブラリのソース（YouTube Music / RSS。Windows の LibrarySource と同じ）。選んでいなければ YouTube Music。 */
    val librarySource: Flow<xyz.mooma0750.wave.library.LibrarySource> =
        store.data
            .map { prefs -> prefs[LIBRARY_SOURCE]?.let { name -> xyz.mooma0750.wave.library.LibrarySource.entries.firstOrNull { it.name == name } } ?: xyz.mooma0750.wave.library.LibrarySource.YouTubeMusic }
            .catch { if (it is IOException) emit(xyz.mooma0750.wave.library.LibrarySource.YouTubeMusic) else throw it }

    suspend fun setLibrarySource(source: xyz.mooma0750.wave.library.LibrarySource) {
        store.edit { it[LIBRARY_SOURCE] = source.name }
    }

    /** マイライブラリをグリッドで出すか（既定は一覧）。 */
    val libraryGrid: Flow<Boolean> =
        store.data
            .map { it[LIBRARY_GRID] ?: false }
            .catch { if (it is IOException) emit(false) else throw it }

    suspend fun setLibraryGrid(grid: Boolean) {
        store.edit { it[LIBRARY_GRID] = grid }
    }

    /** ダウンロードに「どの通信でも」使うか（既定は Wi-Fi など従量制でない通信だけ、ADR-0016 の 8）。 */
    val downloadOnAnyNetwork: Flow<Boolean> =
        store.data
            .map { it[DOWNLOAD_ANY_NETWORK] ?: false }
            .catch { if (it is IOException) emit(false) else throw it }

    suspend fun setDownloadOnAnyNetwork(any: Boolean) {
        store.edit { it[DOWNLOAD_ANY_NETWORK] = any }
    }

    /** スマートダウンロード（既定は切、ADR-0016 の 10）。 */
    val smartDownloads: Flow<Boolean> =
        store.data
            .map { it[SMART_DOWNLOADS] ?: false }
            .catch { if (it is IOException) emit(false) else throw it }

    suspend fun setSmartDownloads(enabled: Boolean) {
        store.edit { it[SMART_DOWNLOADS] = enabled }
    }

    /** スマートダウンロードの曲数（25・50・100・200。既定は 50）。 */
    val smartDownloadCount: Flow<Int> =
        store.data
            .map { prefs -> prefs[SMART_DOWNLOAD_COUNT]?.takeIf { it in xyz.mooma0750.wave.core.download.SmartDownloads.COUNTS } ?: xyz.mooma0750.wave.core.download.SmartDownloads.DEFAULT_COUNT }
            .catch { if (it is IOException) emit(xyz.mooma0750.wave.core.download.SmartDownloads.DEFAULT_COUNT) else throw it }

    suspend fun setSmartDownloadCount(count: Int) {
        store.edit { it[SMART_DOWNLOAD_COUNT] = count }
    }

    /** スマートダウンロードの容量の上限（GB。0 は無制限。既定は 5。手で取った分は数えない）。 */
    val smartDownloadLimitGb: Flow<Int> =
        store.data
            .map { prefs -> prefs[SMART_DOWNLOAD_LIMIT_GB]?.takeIf { it in xyz.mooma0750.wave.core.download.SmartDownloads.LIMITS_GB } ?: xyz.mooma0750.wave.core.download.SmartDownloads.DEFAULT_LIMIT_GB }
            .catch { if (it is IOException) emit(xyz.mooma0750.wave.core.download.SmartDownloads.DEFAULT_LIMIT_GB) else throw it }

    suspend fun setSmartDownloadLimitGb(gb: Int) {
        store.edit { it[SMART_DOWNLOAD_LIMIT_GB] = gb }
    }

    /** プレイリストごとに選んだ並べ方。選んでいなければカスタム。 */
    val playlistOrders: PlaylistOrderStore =
        object : PlaylistOrderStore {
            override suspend fun get(playlistId: String): PlaylistOrder =
                try {
                    store.data.first()[playlistOrderKey(playlistId)]?.let(PlaylistOrder::decode)
                } catch (_: IOException) {
                    null
                } ?: PlaylistOrder()

            override suspend fun set(
                playlistId: String,
                order: PlaylistOrder,
            ) {
                store.edit { if (order == PlaylistOrder()) it.remove(playlistOrderKey(playlistId)) else it[playlistOrderKey(playlistId)] = order.encode() }
            }
        }

    /** ログアウトで、前のアカウントのプレイリストの並べ方を消す。 */
    suspend fun clearPlaylistOrders() {
        store.edit { prefs -> prefs.asMap().keys.filter { it.name.startsWith(PLAYLIST_ORDER_PREFIX) }.forEach { prefs.remove(it) } }
    }

    private companion object {
        val HISTORY_ENABLED = booleanPreferencesKey("history_enabled")
        val RECORD_LISTENS = booleanPreferencesKey("record_listens")
        val SYNC_LISTENS = booleanPreferencesKey("sync_listens")
        val RELEASE_NOTICES = booleanPreferencesKey("release_notices")
        val ORIGINAL_TITLES = booleanPreferencesKey("original_titles")
        val QUEUE_NOTICE = booleanPreferencesKey("queue_notice")
        val PLAYER_OVERLAY = booleanPreferencesKey("player_overlay")
        val OPEN_ON_PHONE_PLAYBACK = booleanPreferencesKey("open_on_phone_playback")
        val AI_URL = stringPreferencesKey("ai_url")
        val AI_TOKEN = stringPreferencesKey("ai_token")
        val AI_NAME = stringPreferencesKey("ai_name")
        val LIBRARY_SORT = stringPreferencesKey("library_sort")
        val LIBRARY_SOURCE = stringPreferencesKey("library_source")
        val LIBRARY_GRID = booleanPreferencesKey("library_grid")
        val DOWNLOAD_ANY_NETWORK = booleanPreferencesKey("download_any_network")
        val SMART_DOWNLOADS = booleanPreferencesKey("smart_downloads")
        val SMART_DOWNLOAD_COUNT = androidx.datastore.preferences.core.intPreferencesKey("smart_download_count")
        val SMART_DOWNLOAD_LIMIT_GB = androidx.datastore.preferences.core.intPreferencesKey("smart_download_limit_gb")
        const val PLAYLIST_ORDER_PREFIX = "playlist_order_"

        fun playlistOrderKey(playlistId: String) = stringPreferencesKey(PLAYLIST_ORDER_PREFIX + playlistId)
    }
}
