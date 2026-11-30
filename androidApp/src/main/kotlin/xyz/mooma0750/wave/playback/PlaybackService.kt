package xyz.mooma0750.wave.playback

import xyz.mooma0750.wave.core.music.Feed
import android.content.Intent
import android.os.Bundle
import android.os.Process
import android.util.Log
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.exoplayer.upstream.DefaultLoadErrorHandlingPolicy
import androidx.media3.exoplayer.upstream.LoadErrorHandlingPolicy
import androidx.media3.session.CommandButton
import androidx.media3.session.MediaSession
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaLibraryService.MediaLibrarySession
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionError
import androidx.media3.session.SessionResult
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import java.util.UUID
import kotlin.random.asKotlinRandom
import kotlinx.coroutines.Job
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.guava.future
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.launch
import kotlinx.coroutines.plus
import xyz.mooma0750.wave.AppContainer
import xyz.mooma0750.wave.MainActivity
import xyz.mooma0750.wave.R
import xyz.mooma0750.wave.WaveApplication
import xyz.mooma0750.wave.core.auth.AuthState
import xyz.mooma0750.wave.core.music.LikeStatus
import xyz.mooma0750.wave.core.music.MusicRepository
import xyz.mooma0750.wave.core.music.SongPage
import xyz.mooma0750.wave.core.music.UpNextPage
import xyz.mooma0750.wave.core.queue.QueueContentSource
import xyz.mooma0750.wave.core.queue.QueueSession
import xyz.mooma0750.wave.core.session.CallResult
import xyz.mooma0750.wave.core.stream.StreamFailure
import xyz.mooma0750.wave.handoff.HandoffRepeat
import xyz.mooma0750.wave.handoff.HandoffSnapshot

/** 再生の本体。画面が無くても動き、キューの続き（サジェスト）もここで取る。 */
@OptIn(UnstableApi::class)
class PlaybackService : MediaLibraryService() {
    // 保存などの例外でサービスごと落とさない（種類だけを記録する）
    private val scope =
        MainScope() +
            kotlinx.coroutines.CoroutineExceptionHandler { _, error ->
                Log.e(WaveApplication.LOG_TAG, "uncaught in PlaybackService type=${error::class.qualifiedName}")
            }

    /** 直前のエラーが、この曲だけの失敗だったか（次が無くて飛ばせず止まった場合に、続きが来たら再開してよい）。 */
    private var lastErrorWasThisSong = false
    private var session: MediaLibrarySession? = null

    /** Android Auto に出す一覧（ADR-0014）。 */
    private val carBrowser by lazy { CarBrowser(container.music, getString(R.string.library_filter_playlists), getString(R.string.home_recently_played)) }

    /** 手元の再生器（セッションの再生器は、ほかの端末を映している間だけ remotePlayer に替わる）。 */
    private var localPlayer: ExoPlayer? = null

    /** ほかの端末の再生を通知・ロック画面・Bluetooth に映す再生器（音は出さない）。 */
    private var remotePlayer: RemoteSessionPlayer? = null
    private var queue: QueueSession? = null

    /** 通知センターのキュー（設定で入れたときだけ）。 */
    private val queueNotice by lazy { QueueNotice(this) }

    @Volatile
    private var queueNoticeEnabled = false

    /** キューの通知を今の状態に合わせる（ほかの端末を映している間は、その端末のキュー）。Main で呼ぶ。 */
    private fun refreshQueueNotice() {
        val local = localPlayer
        val remote = container.connectV2?.remotePlayback?.value
        val mirroring = session?.player === remotePlayer && remote != null
        when {
            !queueNoticeEnabled -> queueNotice.update(null, false)
            mirroring && remote != null ->
                queueNotice.update(
                    QueueNotice.Upcoming(remote.itemIds.getOrNull(remote.currentIndex), remote.items.drop(remote.currentIndex + 1).take(8), remote.items.size - remote.currentIndex - 1),
                    remote.playing,
                )
            local != null && local.mediaItemCount > 0 -> queueNotice.update(QueueNotice.upcomingOf(local), local.playWhenReady)
            else -> queueNotice.update(null, false)
        }
    }
    private val skipGuard = SkipGuard(MAX_CONSECUTIVE_SKIPS)

    /** 今のログインの取得時刻。ログインしていなければ null。キューの保存に使う。 */
    private var loggedInAt: Long? = null

    /** 保存したキューを戻す判断が済んだか。済むまでは保存しない（戻す前の空のキューで上書きしない）。 */
    private var restoreSettled = false

    /** 自アプリの UI がつながったか。保存したキューはこのときだけ戻す（他アプリの bind・Intent での起動では戻さない、F1 outer gate 指摘1）。 */
    private var ownUiConnected = false
    private var restoreStarted = false
    private var saveJob: Job? = null
    private var periodicSaveJob: Job? = null
    private var likes: LikeController? = null

    /** 今の曲の画像を、URL ではなく画像そのものとして入れる（時計に出すため）。 */
    private var artwork: ArtworkEmbedder? = null

    /** 画像を取るもの（手元の再生器用と、ほかの端末を映す再生器用。取りかけを互いに捨てないよう別々）。 */
    private val artworkLoaders = mutableListOf<ArtworkLoader>()

    /** 中継に接続しているか（引き取られるのを待ち受ける）。再生中と、一時停止から前面のタイムアウトの少し前までだけ（P6-S の計測で届くことを確認）。 */
    private var relayHeld = false

    /**
     * ほかの端末の再生を映している間、中継 v2 につないでおくか（画面を閉じても通知・ロック画面の表示と操作を続ける）。
     * 画面の参照（前面の間だけ）とは別に数える。相手が鳴っている間と、止まってから少しの間だけ（電池のため）。
     */
    private var remoteRelayHeld = false
    private var remoteRelayReleaseJob: Job? = null

    /** Connect v2 の入口（Phase 6b）。 */
    private var connectV2Endpoint: ConnectV2Host.Endpoint? = null

    /** 取り込み・曲の選択・再開の処理の中（サービスの中の play() を、本人の再生ボタンとして知らせない）。 */
    private var connectV2Suppressed = false

    /** 渡す再生の操作（シャッフルのモードは除く）。 */
    private val playerCommands by lazy { withoutShuffleMode(MediaSession.ConnectionResult.DEFAULT_PLAYER_COMMANDS) }

    /**
     * block の中で同期に来る Player の callback を、本人の操作（再生ボタン・一時停止）として Connect v2 に知らせない。
     * 効くのは Main で同期に呼ばれる間だけ（suspend や post を挟まないこと）。
     */
    private inline fun <T> suppressingV2(block: () -> T): T {
        connectV2Suppressed = true
        try {
            return block()
        } finally {
            connectV2Suppressed = false
        }
    }

    private var relayReleaseJob: Job? = null
    private var handoffEndpoint: HandoffHost.Endpoint? = null

    private lateinit var container: AppContainer

    /** ホーム画面のウィジェットへ、セッションの再生器（手元か、映しているほかの端末）の今の曲を配る。 */
    private val widgetListener =
        object : Player.Listener {
            override fun onEvents(
                player: Player,
                events: Player.Events,
            ) {
                if (player === session?.player) publishNowPlaying()
            }
        }

    private fun publishNowPlaying() {
        val player = session?.player
        // 出どころはこの端末のキューのものだけ（ほかの端末を映している間は分からない）
        val mirroring = player != null && player === remotePlayer
        val sourceId = if (player != null && !mirroring) queue?.sourcePlaylistId else null
        val device = if (mirroring) container.connectV2?.remotePlayback?.value?.deviceLabel else null
        // 評価のボタンは、今の曲の評価を読めているときだけ（再生画面と同じく、プレイリストに入っていても✓）
        val videoId = player?.currentMediaItem?.let(Media3QueuePlayer::songOf)?.videoId
        val saved = likes?.state?.takeIf { it.videoId != null && it.videoId == videoId && it.status != null }?.savedWith(container.playlistMembership.nowPlaying.value)
        xyz.mooma0750.wave.widget.WidgetHooks.onNowPlayingChanged(this, player?.let { NowPlayingSnapshot.of(it, sourceId, device, saved) })
    }

    // Android 12 以前は、設定で固定した画面の言語をここで当てる（13 以降は OS が当てる）
    override fun attachBaseContext(newBase: android.content.Context) = super.attachBaseContext(xyz.mooma0750.wave.settings.AppLanguage.wrap(newBase))

    override fun onCreate() {
        super.onCreate()
        container = (application as WaveApplication).container
        val streamFactory =
            WaveStreamDataSource
                .Factory(container.stream.resolver, container.streamCache, container.mediaHttpClient)
                .withLive(container.live, container.liveCache)
                .withEpisodes(container.feedHttpClient)
        upstreamFactory = streamFactory
        // 取り終えた曲（ダウンロード）はファイルから鳴らす。ほかは端末に残した音から読み、足りない分だけ取る（取った分は残す）
        val dataSourceFactory = DownloadedFirstDataSource.Factory({ videoId -> container.downloads?.store?.audioFile(videoId) }, container.audioCache.factory(streamFactory))
        val player =
            ExoPlayer
                .Builder(this)
                .setMediaSourceFactory(
                    DefaultMediaSourceFactory(dataSourceFactory).setLoadErrorHandlingPolicy(WaveLoadErrorHandlingPolicy()),
                ).setAudioAttributes(
                    AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MUSIC).build(),
                    true,
                ).setHandleAudioBecomingNoisy(true)
                .setWakeMode(C.WAKE_MODE_NETWORK)
                // 時計でも本体のスピーカーで鳴らす（本人の希望。Galaxy Watch 7 はスピーカーを持つ）。イヤホンがつながっていればイヤホンへ流れる。
                // Wear OS の既定（スピーカーでは鳴らさない）に戻すなら true にする
                .setSuppressPlaybackOnUnsuitableOutput(false)
                .build()
        val queuePlayer = Media3QueuePlayer(player, stoppedOnSkippableError = { lastErrorWasThisSong })
        val queueSession =
            QueueSession(
                queuePlayer,
                RepositoryContentSource(container.music),
                scope,
                newItemId = { UUID.randomUUID().toString() },
                loginGeneration = { container.music.currentLoginGeneration() },
            )
        queue = queueSession
        // シャッフルの入り切りを画面へ配り、保存する（並びが変わらない入り切りもあるので、並びの変化とは別に保存する）
        scope.launch {
            queueSession.shuffled.drop(1).collect {
                session?.let { publishOwnUiExtras(it) }
                scheduleSave()
                // ほかの端末にシャッフルの印を知らせる（カーソルに載る）
                container.connectV2Host.listener?.onCursorChanged(true)
            }
        }
        artwork = ArtworkEmbedder(player, ArtworkLoader(container.mediaHttpClient, scope).also { artworkLoaders += it })
        val likeController =
            LikeController(
                container.music,
                scope,
                onChanged = { state -> publishLikeState(state) },
                onLikedSongsChanged = { videoId, liked -> container.onLikedSongsChanged(videoId, liked) },
                resources = resources,
            )
        likes = likeController
        // どのプレイリストに入っているかが分かったら、ウィジェットの評価のボタンを描き直す
        scope.launch { container.playlistMembership.nowPlaying.collect { publishNowPlaying() } }
        val historyTracker =
            PlaybackHistoryTracker(
                player,
                container.streamCache,
                container.playbackHistory,
                enabled = { container.settings.isHistoryEnabled() },
                scope = scope,
                elapsedMs = android.os.SystemClock::elapsedRealtime,
                random = java.security.SecureRandom().asKotlinRandom(),
            )
        val episodePositions = EpisodePositions(player, container.feedLibrary, scope)
        // この端末で聴いた回数（スマートダウンロードの「いつも聴いている」）
        val playCounter =
            container.downloads?.let { downloads ->
                LocalPlayCounter(player, scope, android.os.SystemClock::elapsedRealtime) { song, _ -> downloads.playCounts.record(song, System.currentTimeMillis()) }
            }
        // 統計の聴取ログ（ADR-0018。設定の「聴いた記録を残す」が入のときだけ）
        val listenCounter =
            LocalPlayCounter(player, scope, android.os.SystemClock::elapsedRealtime, includeExternal = true) { song, listenedMs ->
                if (container.settings.isRecordListensEnabled()) container.listens.record(song, (listenedMs / 1000).toInt(), System.currentTimeMillis())
            }
        player.addListener(
            object : Player.Listener {
                override fun onPlayerError(error: PlaybackException) {
                    // 例外文や原因には URL が入りうるので、コードと型名だけを記録する
                    val cause = error.cause
                    Log.w(WaveApplication.LOG_TAG, "playback error code=${error.errorCodeName} cause=${cause?.javaClass?.simpleName} reason=${(cause as? StreamResolveException)?.reason}")
                    // ライブの印の無いまま入ったライブ配信は、HLS で流し直す（端末から受け取ったキューなど）
                    if ((cause as? StreamResolveException)?.reason == StreamFailure.LiveStream && queuePlayer.replayCurrentAsLive()) return
                    // 通信できないときは、取っていない曲を飛ばして取った曲へ進む（ADR-0016 の 18）
                    if (skipToDownloadedIfOffline(player, failedByNetwork = PlaybackDecisions.failureOf(cause, error.errorCode) == PlaybackFailure.Transient)) {
                        player.prepare()
                        player.play()
                        return
                    }
                    val failure = failureOf(error)
                    lastErrorWasThisSong = failure == PlaybackFailure.ThisSong
                    if (skipGuard.onError(failure, player.hasNextMediaItem(), android.os.SystemClock.elapsedRealtime())) {
                        // この曲だけの失敗は飛ばして続ける。一時的な失敗・どの曲でも起きる失敗では止める
                        player.seekToNextMediaItem()
                        player.prepare()
                        player.play()
                    }
                }

                override fun onEvents(
                    player: Player,
                    events: Player.Events,
                ) {
                    if (events.containsAny(*SAVE_EVENTS)) scheduleSave()
                    if (events.containsAny(Player.EVENT_MEDIA_ITEM_TRANSITION, Player.EVENT_TIMELINE_CHANGED, Player.EVENT_PLAY_WHEN_READY_CHANGED, Player.EVENT_SHUFFLE_MODE_ENABLED_CHANGED)) refreshQueueNotice()
                    // 今の曲が変わった・キューが置き換わった: 画像を入れる（入れ終わった曲では何もしない）
                    if (events.containsAny(Player.EVENT_MEDIA_ITEM_TRANSITION, Player.EVENT_TIMELINE_CHANGED)) artwork?.onCurrentItemChanged()
                    // ほかの端末を映している間は、映している曲の評価のまま（mirrorRemote が切り替える）
                    if (events.containsAny(Player.EVENT_MEDIA_ITEM_TRANSITION, Player.EVENT_TIMELINE_CHANGED) && session?.player !== remotePlayer) {
                        likeController.onCurrentSong(Media3QueuePlayer.songOf(player.currentMediaItem)?.videoId?.takeUnless(Feed::isExternal), TrackUri.epochOf(player.currentMediaItem?.localConfiguration?.uri))
                    }
                    // Connect v2（Phase 6b）: 位置の変化を知らせる。キューの変化は onTimelineChanged（並びが変わったときだけ）
                    container.connectV2Host.listener?.let { v2 ->
                        val significant = events.containsAny(Player.EVENT_PLAY_WHEN_READY_CHANGED, Player.EVENT_MEDIA_ITEM_TRANSITION, Player.EVENT_PLAYBACK_STATE_CHANGED)
                        if (significant || events.containsAny(Player.EVENT_POSITION_DISCONTINUITY, Player.EVENT_REPEAT_MODE_CHANGED)) v2.onCursorChanged(significant)
                    }
                }

                override fun onPlayWhenReadyChanged(
                    playWhenReady: Boolean,
                    reason: Int,
                ) {
                    // 本人（画面・通知・Bluetooth）が再生を始めた。引き取りの取り込みは除く
                    if (reason == Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST && !connectV2Suppressed) {
                        val listener = container.connectV2Host.listener
                        if (playWhenReady) listener?.onUserStartedPlayback(newSelection = false) else listener?.onUserPaused()
                    }
                }

                override fun onIsPlayingChanged(isPlaying: Boolean) {
                    historyTracker.onIsPlayingChanged(isPlaying)
                    playCounter?.onIsPlayingChanged(isPlaying)
                    listenCounter.onIsPlayingChanged(isPlaying)
                    episodePositions.onIsPlayingChanged(isPlaying)
                    updateRelayHold(isPlaying)
                    val now = android.os.SystemClock.elapsedRealtime()
                    if (isPlaying) {
                        // 時計に知らせ、時計の再生画面を出す（スマホだけ。ほかの端末を映している間は鳴っていないので来ない）
                        container.watchRemote.onLocalPlaybackStarted()
                        skipGuard.onPlaying(now)
                        lastErrorWasThisSong = false
                        // 復元したキューを再生し始めたときなど、曲の遷移を待たずに続きの取得を判断する
                        queueSession.onPlaybackProgressed()
                    } else {
                        skipGuard.onNotPlaying(now)
                    }
                    periodicSaveJob?.cancel()
                    if (isPlaying) {
                        periodicSaveJob =
                            scope.launch {
                                while (true) {
                                    delay(PERIODIC_SAVE_MS)
                                    saveNow()
                                }
                            }
                    }
                }

                override fun onRepeatModeChanged(repeatMode: Int) {
                    queueSession.onRepeatModeChanged()
                }

                override fun onPlaybackStateChanged(playbackState: Int) {
                    if (playbackState == Player.STATE_ENDED) queueSession.onPlaybackProgressed()
                }

                override fun onTimelineChanged(
                    timeline: androidx.media3.common.Timeline,
                    reason: Int,
                ) {
                    // 件数と位置だけ（曲名などは出さない）
                    if (reason == Player.TIMELINE_CHANGE_REASON_PLAYLIST_CHANGED) {
                        Log.i(WaveApplication.LOG_TAG, "queue size=${player.mediaItemCount} index=${player.currentMediaItemIndex}")
                        // 曲のソースの準備（SOURCE_UPDATE）では知らせない（レビュー p6b34 中-1）
                        container.connectV2Host.listener?.onQueueChanged()
                        // 次に再生・並べ替え・ラジオの継ぎ足しなどで次の曲が替わったら、その曲を先に取る
                        warmNext(player)
                    }
                }

                override fun onShuffleModeEnabledChanged(shuffleModeEnabled: Boolean) = warmNext(player)

                override fun onMediaItemTransition(
                    mediaItem: MediaItem?,
                    reason: Int,
                ) {
                    Log.i(WaveApplication.LOG_TAG, "transition index=${player.currentMediaItemIndex} reason=$reason")
                    // 通信できないときは、取っていない曲を飛ばして取った曲へ進む（ADR-0016 の 18。進んだ先の遷移でまた来る）
                    if (skipToDownloadedIfOffline(player)) return
                    playCounter?.onMediaItemTransition()
                    listenCounter.onMediaItemTransition()
                    historyTracker.onMediaItemTransition()
                    episodePositions.onMediaItemTransition(reason)
                    // 残した音から鳴らし始めた曲は URL を調べていないので、再生履歴のために調べる
                    resolveCurrentForHistory(player, historyTracker)
                    warmNext(player)
                    queueSession.onPlaybackProgressed()
                }
            },
        )
        localPlayer = player
        player.addListener(widgetListener)
        // キューの通知の設定（切り替えたらすぐ出す・消す）
        scope.launch {
            container.settings.queueNotice.collect {
                queueNoticeEnabled = it
                refreshQueueNotice()
            }
        }
        session =
            MediaLibrarySession
                .Builder(this, player, Callback(queueSession))
                // 通知・ロック画面・時計から、アプリに戻れるようにする
                .setSessionActivity(
                    android.app.PendingIntent.getActivity(
                        this,
                        0,
                        android.content.Intent(this, MainActivity::class.java)
                            .setAction(android.content.Intent.ACTION_MAIN)
                            .addCategory(android.content.Intent.CATEGORY_LAUNCHER)
                            // 時計では再生画面を開く（スマホは開いていた画面に戻る）
                            .putExtra(OPEN_NOW_PLAYING, true),
                        android.app.PendingIntent.FLAG_IMMUTABLE,
                    ),
                )
                // 通知・ロック画面のアートワークも、認証情報を持たない音声用のクライアントで取る
                // 取った画像は持っておく（毎回取り直すと、セッションの画像が入ったり抜けたりして、時計・車載に出ない）
                .setBitmapLoader(
                    androidx.media3.session.CacheBitmapLoader(
                        androidx.media3.datasource.DataSourceBitmapLoader
                            .Builder(this)
                            .setDataSourceFactory(androidx.media3.datasource.okhttp.OkHttpDataSource.Factory(container.mediaHttpClient))
                            // 既定では画面の大きさに合わせて縮む（時計・車載に渡す絵が小さくなる）
                            .setMaximumOutputDimension(ARTWORK_MAX_PIXELS)
                            .build(),
                    ),
                )
                .build()
        publishNowPlaying()

        // ログアウトしたら再生を止めてキューと解決済みの URL を消す（決定 E5）。
        // ログインし直した（別のログインに変わった）ときも、アカウントの切り替えとして同じく消す（2026-09-17 本人の決定）
        val endpoint =
            object : HandoffHost.Endpoint {
                private var resumeAfterCancel = false

                override fun markHandedOff() {
                    resumeAfterCancel = false
                    historyTracker.markHandedOff()
                    // 渡すものが無くなったので、一時停止後の待ち受けを続けない（少し待ってから離す）
                    if (!player.isPlaying && relayHeld) {
                        relayReleaseJob?.cancel()
                        relayReleaseJob =
                            scope.launch {
                                delay(HANDED_OFF_RELEASE_DELAY_MS)
                                relayHeld = false
                                relayReleaseJob = null
                                container.connectV2?.relay?.release()
                            }
                    }
                }

                override fun resumeAfterCancel() {
                    if (resumeAfterCancel) player.play()
                    resumeAfterCancel = false
                }

                override fun capture(
                    handoffId: String,
                    expectedLoginGeneration: Long,
                ): HandoffSnapshot? {
                    // 確かめたアカウントのキューでなければ渡さない（確かめた後にアカウントが切り替わった）
                    if (queueSession.accountEpoch != expectedLoginGeneration || container.session.loginGenerationId() != expectedLoginGeneration) return null
                    val wasPlaying = player.isPlaying || player.playWhenReady
                    // 同じ相手の押し直しで2回目の capture が来ても、最初の「再生していた」を消さない
                    resumeAfterCancel = resumeAfterCancel || wasPlaying
                    player.pause()
                    val (listenedMs, historySent) = historyTracker.handoffState()
                    return queueSession.handoffSnapshot(
                        handoffId = handoffId,
                        positionMs = player.currentPosition,
                        playing = wasPlaying,
                        repeatMode = player.repeatMode,
                        listenedMs = listenedMs,
                        historySent = historySent,
                        nowEpochMs = System.currentTimeMillis(),
                    )
                }

                override fun adopt(
                    snapshot: HandoffSnapshot,
                    expectedLoginGeneration: Long,
                ): Boolean {
                    if (loggedInAt == null || container.session.loginGenerationId() != expectedLoginGeneration) return false
                    // 途中の復元を無効にし、受け取ったキューを保存で上書きしてよい状態にする
                    restoreStarted = true
                    restoreSettled = true
                    skipGuard.onUserSelection()
                    lastErrorWasThisSong = false
                    historyTracker.seedHandoff(snapshot.currentItemId, snapshot.listenedMs, snapshot.historySent)
                    player.repeatMode = PlaybackDecisions.repeatModeOf(snapshot.repeat)
                    // 確かめた世代に結び付ける（この後に切り替わっても、続きの取得・曲の解決は照合で止まる）
                    queueSession.adopt(snapshot, expectedLoginGeneration)
                    return true
                }
            }
        handoffEndpoint = endpoint
        container.handoffHost.register(endpoint)

        val v2Endpoint =
            object : ConnectV2Host.Endpoint {
                override fun snapshot(): HandoffSnapshot? {
                    if (loggedInAt == null) return null
                    // 中身（並び・出どころ・続き）が同じなら同じ文字列になるよう、位置・履歴・時刻は入れない（カーソルが持つ。キューを置き直さない判断に使う）
                    return queueSession.handoffSnapshot(
                        handoffId = V2_SNAPSHOT_ID,
                        positionMs = 0,
                        playing = false,
                        repeatMode = Player.REPEAT_MODE_OFF,
                        listenedMs = 0,
                        historySent = false,
                        nowEpochMs = 0,
                    )
                }

                override fun cursor(): ConnectV2Host.Cursor? {
                    val itemId = queueSession.currentItemId() ?: return null
                    val (listenedMs, historySent) = historyTracker.handoffState()
                    val repeat = PlaybackDecisions.repeatOf(player.repeatMode)
                    // 最後まで行った・エラーで止まった端末を「再生中」と書かない（レビュー p6b34 中-2）
                    val playing = PlaybackDecisions.isActivelyPlaying(player.playWhenReady, player.playbackState)
                    return ConnectV2Host.Cursor(itemId, player.currentPosition.coerceAtLeast(0), playing, repeat, listenedMs, historySent, shuffle = queueSession.shuffled.value)
                }

                // Connect v2 が止める・戻すのは、本人の一時停止・再生ボタンとして知らせない
                override fun pause() = suppressingV2 { player.pause() }

                override fun resume() = suppressingV2 { player.play() }

                override fun adopt(
                    snapshot: HandoffSnapshot,
                    positionMs: Long,
                    expectedLoginGeneration: Long,
                ): Boolean = suppressingV2 { endpoint.adopt(snapshot.copy(positionMs = positionMs.coerceAtLeast(0), playing = true), expectedLoginGeneration) }

                override fun stage(
                    snapshot: HandoffSnapshot,
                    expectedLoginGeneration: Long,
                ): Boolean =
                    suppressingV2 {
                        if (loggedInAt == null || container.session.loginGenerationId() != expectedLoginGeneration || player.playWhenReady) return@suppressingV2 false
                        // 途中の復元を無効にし、合わせたキューを保存で上書きしてよい状態にする
                        restoreStarted = true
                        restoreSettled = true
                        lastErrorWasThisSong = false
                        historyTracker.seedHandoff(snapshot.currentItemId, snapshot.listenedMs, snapshot.historySent)
                        player.repeatMode = PlaybackDecisions.repeatModeOf(snapshot.repeat)
                        queueSession.adopt(snapshot, expectedLoginGeneration, play = false)
                        // 再生ボタンを押したらすぐ鳴るよう、今の曲の URL を先に調べておく
                        snapshot.items.firstOrNull { it.itemId == snapshot.currentItemId }?.let { prewarmCurrent(it.videoId, queueSession.accountEpoch) }
                        true
                    }

                override fun control(
                    action: xyz.mooma0750.wave.handoff.v2.ControlAction,
                    positionMs: Long?,
                ): Boolean =
                    suppressingV2 {
                        if (player.mediaItemCount == 0) return@suppressingV2 false
                        when (action) {
                            xyz.mooma0750.wave.handoff.v2.ControlAction.Play -> player.play()
                            xyz.mooma0750.wave.handoff.v2.ControlAction.Pause -> player.pause()
                            xyz.mooma0750.wave.handoff.v2.ControlAction.Next -> player.seekToNextMediaItem()
                            xyz.mooma0750.wave.handoff.v2.ControlAction.Previous -> player.seekToPrevious()
                            xyz.mooma0750.wave.handoff.v2.ControlAction.Seek -> player.seekTo((positionMs ?: 0).coerceAtLeast(0))
                            xyz.mooma0750.wave.handoff.v2.ControlAction.Transfer -> return@suppressingV2 false
                            // 音量・シャッフル・繰り返しは volume・shuffle・repeat で受ける
                            xyz.mooma0750.wave.handoff.v2.ControlAction.Volume,
                            xyz.mooma0750.wave.handoff.v2.ControlAction.Shuffle,
                            xyz.mooma0750.wave.handoff.v2.ControlAction.Repeat,
                            -> return@suppressingV2 false
                        }
                        true
                    }

                // スマホ・時計の音量は、その端末でだけ変える（遠隔で本体の音量を上げると、あとで別のアプリが大きな音で鳴る。Spotify と同じ）。
                // カーソルにも音量を載せないので、ほかの端末のつまみは灰色になる
                override fun volume(volumePercent: Int): Boolean = false

                override fun shuffle(on: Boolean): Boolean =
                    suppressingV2 {
                        if (player.mediaItemCount == 0) return@suppressingV2 false
                        if (queueSession.shuffled.value != on) queueSession.toggleShuffle()
                        true
                    }

                override fun repeat(mode: HandoffRepeat): Boolean =
                    suppressingV2 {
                        if (player.mediaItemCount == 0) return@suppressingV2 false
                        player.repeatMode = PlaybackDecisions.repeatModeOf(mode)
                        true
                    }

                override fun queueAdd(
                    items: List<xyz.mooma0750.wave.handoff.HandoffItem>,
                    next: Boolean,
                    afterItemId: String?,
                ): Boolean = suppressingV2 { queueSession.addFromRemote(items, next, afterItemId) }

                override fun queueMove(
                    itemId: String,
                    afterItemId: String?,
                ): Boolean = suppressingV2 { queueSession.moveFromRemote(itemId, afterItemId) }

                override fun queueRemove(itemIds: List<String>): Boolean = suppressingV2 { queueSession.removeFromRemote(itemIds) > 0 }

                override fun queueClearFlow(currentItemId: String): Boolean = suppressingV2 { queueSession.clearFlowFromRemote(currentItemId) }
            }
        connectV2Endpoint = v2Endpoint
        container.connectV2Host.register(v2Endpoint)

        // ほかの端末を映している間は、通知・ロック画面・Bluetooth の再生器をその端末を映すものに替える（ボタンは遠隔操作になる）
        container.connectV2?.let { manager ->
            scope.launch(kotlinx.coroutines.Dispatchers.Main) {
                manager.remotePlayback.collect { remote -> mirrorRemote(remote, manager) }
            }
        }

        // 前のアカウントの評価・履歴の送信の状態・キュー・解決済みの URL・保存を捨てる（ログアウト・アカウントの切り替え）
        suspend fun clearAccountState() {
            loggedInAt = null
            likeController.reset()
            historyTracker.reset()
            playCounter?.reset()
            listenCounter.reset()
            queueSession.reset()
            container.streamCache.clear()
            // 聴いた曲の音も残さない
            container.audioCache.clear()
            container.videoStreamCache.clear()
            container.liveCache.clear()
            container.queueStore.delete()
        }

        // 保存したキューを戻すのも、この購読の中で行う（ログアウト・切り替えの処理と順序を決めるため）
        scope.launch {
            container.authManager.state.collect { state ->
                when (state) {
                    AuthState.LoggedOut, AuthState.LoggingOut, is AuthState.Unreadable -> {
                        clearAccountState()
                        restoreSettled = true
                    }
                    is AuthState.LoggedIn -> {
                        val previous = loggedInAt
                        if (previous != null && previous != state.obtainedAtEpochMs) clearAccountState()
                        loggedInAt = state.obtainedAtEpochMs
                        // ログアウトの後のログインでは reset が走らないので、空のキューを今のログインの世代に結び付け直す
                        queueSession.rebindIfEmpty()
                        maybeRestore()
                    }
                    AuthState.Restoring -> Unit
                }
            }
        }
    }

    private fun updateRelayHold(isPlaying: Boolean) {
        val relay = container.connectV2?.relay ?: return
        if (isPlaying) {
            relayReleaseJob?.cancel()
            relayReleaseJob = null
            if (!relayHeld) {
                relayHeld = true
                relay.acquire()
            }
        } else if (relayHeld && relayReleaseJob == null) {
            relayReleaseJob =
                scope.launch {
                    // 一時停止から、前面のタイムアウト（10分）の少し前まで待ち受ける
                    delay(RELAY_HOLD_AFTER_PAUSE_MS)
                    relayHeld = false
                    relayReleaseJob = null
                    relay.release()
                }
        }
    }

    /** 評価を自アプリの画面（コントローラーごとの extras）と通知のボタンへ配る。 */
    /** 通知から高く評価して、書き終わるのを待っている曲。 */
    private var likeNoticeFor: String? = null

    private fun publishLikeState(state: LikeState) {
        likeNoticeFor?.let { target ->
            if (state.videoId != target) {
                likeNoticeFor = null
            } else if (!state.pending) {
                likeNoticeFor = null
                // ほかの端末を映している間は、映している曲
                val song =
                    localPlayer?.currentMediaItem?.let(Media3QueuePlayer::songOf)?.takeIf { it.videoId == target }
                        ?: container.connectV2?.remotePlayback?.value?.current?.takeIf { it.videoId == target }
                if (state.status == LikeStatus.Like && song != null) xyz.mooma0750.wave.library.LikedNotice.notifyLiked(this, song)
            }
        }
        publishNowPlaying()
        val current = session ?: return
        publishOwnUiExtras(current, state)
        current.setMediaButtonPreferences(likeButtons(state))
    }

    /** 自アプリの画面に配る extras（評価と、シャッフルが入っているか。ほかの端末を映している間はその端末のシャッフル）。 */
    private fun ownUiExtras(state: LikeState = likes?.state ?: LikeState()): Bundle {
        val mirrored = container.connectV2?.remotePlayback?.value?.takeIf { session?.player === remotePlayer }
        val shuffled = if (mirrored != null) mirrored.shuffle == true else queue?.shuffled?.value == true
        return state.toBundle().apply { putBoolean(QueueCommands.KEY_SHUFFLED, shuffled) }
    }

    private fun publishOwnUiExtras(
        current: MediaSession,
        state: LikeState = likes?.state ?: LikeState(),
    ) {
        val bundle = ownUiExtras(state)
        current.connectedControllers.filter { isOwnUiController(current, it) }.forEach { current.setSessionExtras(it, bundle) }
    }

    /** Media3 がプロセス内に作る通知用コントローラーか。パッケージ名と接続ヒントだけで判定されるので uid も見る。 */
    private fun isOwnNotificationController(
        session: MediaSession,
        controller: MediaSession.ControllerInfo,
    ): Boolean = controller.uid == Process.myUid() && session.isMediaNotificationController(controller)

    private fun likeButtons(state: LikeState): List<CommandButton> {
        val videoId = state.videoId ?: return emptyList()
        val liked = state.status == LikeStatus.Like
        val extras =
            Bundle().apply {
                putString(QueueCommands.KEY_NOTIFICATION_TOKEN, container.notificationCommandToken)
                putString(QueueCommands.KEY_VIDEO_ID, videoId)
                // 押した時点で見えていた表示の「逆」を目標にする（表示が古いまま押しても、逆向きに書き込まない）
                putBoolean(QueueCommands.KEY_TARGET_LIKED, !liked)
            }
        return listOf(
            CommandButton
                .Builder(if (liked) CommandButton.ICON_HEART_FILLED else CommandButton.ICON_HEART_UNFILLED)
                .setDisplayName(getString(if (liked) R.string.playback_like_remove else R.string.playback_like))
                .setSessionCommand(SessionCommand(QueueCommands.TOGGLE_LIKE, extras))
                // 書き込み中も評価を読めていない間も、ボタンは残す。
                // 無効なボタンはプラットフォームのセッション（通知センター・時計・車載）の一覧から落ちるので、押すたびにハートが消えて見える
                .setEnabled(true)
                .setSlots(CommandButton.SLOT_BACK_SECONDARY, CommandButton.SLOT_OVERFLOW)
                .build(),
        )
    }

    /** 通知のボタンから来た値か。定数時間で比べる。Bundle が壊れていても落ちない。 */
    private fun hasNotificationToken(extras: Bundle?): Boolean =
        try {
            val token = extras?.getString(QueueCommands.KEY_NOTIFICATION_TOKEN) ?: return false
            java.security.MessageDigest.isEqual(token.encodeToByteArray(), container.notificationCommandToken.encodeToByteArray())
        } catch (_: RuntimeException) {
            false
        }

    /** 手元で鳴っていなければ、セッションの再生器をほかの端末を映すものにする。映すものが無ければ手元の再生器に戻す。 */
    private fun mirrorRemote(
        remote: xyz.mooma0750.wave.connect2.ConnectV2Manager.RemotePlayback?,
        manager: xyz.mooma0750.wave.connect2.ConnectV2Manager,
    ) {
        val current = session ?: return
        val local = localPlayer ?: return
        if (remote != null && !local.playWhenReady) {
            val mirror = remotePlayer ?: RemoteSessionPlayer({ action, position -> manager.control(action, position) }, { artist, device -> getString(xyz.mooma0750.wave.R.string.nowplaying_artist_on_device, artist, device) }, { percent -> manager.volume(percent) }, { mode -> manager.repeat(mode) }, ArtworkLoader(container.mediaHttpClient, scope).also { artworkLoaders += it }).also {
                remotePlayer = it
                it.addListener(widgetListener)
            }
            mirror.update(remote)
            if (current.player !== mirror) current.player = mirror
            // シャッフルの印は映している端末のもの
            publishOwnUiExtras(current)
            // 映している曲の評価を読み書きする（評価はアカウントに付くので、どの端末で鳴っていても同じ）
            likes?.onCurrentSong(remote.current.videoId.takeUnless(Feed::isExternal), container.music.currentLoginGeneration())
        } else if (current.player !== local) {
            current.player = local
            publishOwnUiExtras(current)
            likes?.onCurrentSong(Media3QueuePlayer.songOf(local.currentMediaItem)?.videoId?.takeUnless(Feed::isExternal), TrackUri.epochOf(local.currentMediaItem?.localConfiguration?.uri))
        }
        val following = current.player === remotePlayer && remote != null
        updateRemoteRelayHold(following, following && remote?.playing == true)
        refreshQueueNotice()
        publishNowPlaying()
    }

    /**
     * ほかの端末を映している間は、画面を閉じても中継 v2 につないでおく。
     * 画面の参照は前面の間だけなので、これが無いとホーム画面へ戻った途端に切れ、映す再生が消えて通知も消えていた。
     * 相手が鳴っている間はつなぎ続け、止まってから（前面のタイムアウトの少し前まで）・映すものが無くなってから（少しの間）は離す。
     */
    private fun updateRemoteRelayHold(
        following: Boolean,
        remotePlaying: Boolean,
    ) {
        val manager = container.connectV2 ?: return
        if (remotePlaying) {
            remoteRelayReleaseJob?.cancel()
            remoteRelayReleaseJob = null
            if (!remoteRelayHeld) {
                remoteRelayHeld = true
                manager.relay.acquire()
                Log.i(WaveApplication.LOG_TAG, "connect-v2 relay held for remote playback")
            }
        } else if (remoteRelayHeld && remoteRelayReleaseJob == null) {
            remoteRelayReleaseJob =
                scope.launch {
                    // 止まっている間も映しているなら、また鳴り出すのを待つ。映すものが無くなった（切れた・相手が去った）なら、つなぎ直しを少し待つ
                    delay(if (following) RELAY_HOLD_AFTER_PAUSE_MS else REMOTE_LOST_RELEASE_DELAY_MS)
                    remoteRelayHeld = false
                    remoteRelayReleaseJob = null
                    manager.relay.release()
                    Log.i(WaveApplication.LOG_TAG, "connect-v2 relay released after remote playback")
                }
        }
    }

    /** ログインが分かっていて、自アプリの UI がつながっていれば、1回だけ保存したキューを戻す。 */
    private fun maybeRestore() {
        val obtainedAt = loggedInAt ?: return
        if (restoreStarted || restoreSettled || !ownUiConnected) return
        val queueSession = queue ?: return
        val player = localPlayer ?: return
        restoreStarted = true
        scope.launch {
            restoreSavedQueue(queueSession, player, obtainedAt)
            restoreSettled = true
        }
    }

    /**
     * 保存したキューを、再生を始めずに戻す。保存時と今のログインが違えばファイルを消す。
     * 読み込みの間に UI から曲が選ばれた・ログインが変わったなら戻さない。
     */
    private suspend fun restoreSavedQueue(
        queueSession: QueueSession,
        player: Player,
        obtainedAt: Long,
    ) {
        val saved = container.queueStore.load() ?: return
        if (saved.obtainedAtEpochMs != obtainedAt) {
            container.queueStore.delete()
            return
        }
        val now = container.authManager.state.value
        if (now !is AuthState.LoggedIn || now.obtainedAtEpochMs != obtainedAt || player.mediaItemCount > 0) return
        queueSession.restore(saved)
        player.repeatMode = saved.repeatMode
        Log.i(WaveApplication.LOG_TAG, "queue restored size=${saved.items.size} index=${saved.currentIndex}")
        // 戻す前に再生が押されていた（Bluetooth のボタンで起動したなど）: そのときはキューが空で判断できなかったので、戻したキューで判断し直す
        // （しないと、ほかの端末が鳴っているのに、この端末でも黙って鳴り出す）
        if (player.playWhenReady) container.connectV2Host.listener?.onUserStartedPlayback(newSelection = false)
        // 再生ボタンを押してから曲の URL を調べると待たされるので、戻した今の曲だけは先に調べておく（再生は始めない）
        prewarmCurrent(saved.items[saved.currentIndex].song.videoId, queueSession.accountEpoch)
    }

    /** 曲の URL を調べるための元（キャッシュを通さない）。 */
    private var upstreamFactory: androidx.media3.datasource.DataSource.Factory? = null
    private var warming: Pair<Job, AudioCache.Warm>? = null

    /** 曲（wave://track・wave://episode）を取り終えているか。 */
    private fun isDownloaded(item: MediaItem?): Boolean {
        val uri = item?.localConfiguration?.uri ?: return false
        val videoId = TrackUri.videoIdOf(uri) ?: TrackUri.episodeUrlOf(uri)?.let(Feed::audioVideoId) ?: return false
        return container.downloads?.store?.isComplete(videoId) == true
    }

    /**
     * 通信できないとき、今の曲を取っていなければ、キューの先の取った曲へ進む（ADR-0016 の 18）。進んだら true。
     * 取った曲が先に無ければ何もしない（通信の失敗と同じく止まる）。
     */
    private fun skipToDownloadedIfOffline(
        player: Player,
        failedByNetwork: Boolean = false,
    ): Boolean {
        // つながって見えても外へ出られない（弱い電波など）ときは、通信の失敗が出た時点でオフラインとして扱う
        if ((container.network.online && !failedByNetwork) || container.downloads == null) return false
        val current = player.currentMediaItem ?: return false
        if (isDownloaded(current)) return false
        val timeline = player.currentTimeline
        val repeat = if (player.repeatMode == Player.REPEAT_MODE_ALL) Player.REPEAT_MODE_ALL else Player.REPEAT_MODE_OFF
        var index = player.currentMediaItemIndex
        repeat(timeline.windowCount) {
            index = timeline.getNextWindowIndex(index, repeat, player.shuffleModeEnabled)
            if (index == C.INDEX_UNSET || index == player.currentMediaItemIndex) return false
            if (isDownloaded(player.getMediaItemAt(index))) {
                Log.i(WaveApplication.LOG_TAG, "offline skip to downloaded index=$index")
                player.seekTo(index, 0)
                return true
            }
        }
        return false
    }

    private var videoPrefetchFor: String? = null

    /** 次の曲の MV の有無と（動画を維持しているなら）映像の URL を先に引く。同じ曲は 1 回だけ。 */
    private fun prefetchVideo(item: MediaItem) {
        val song = Media3QueuePlayer.songOf(item) ?: return
        if (song.isLive || xyz.mooma0750.wave.core.music.Feed.isExternal(song.videoId)) return
        val videoId = song.videoId
        if (videoPrefetchFor == videoId && !container.musicVideos.keepVideo) return
        videoPrefetchFor = videoId
        scope.launch(kotlinx.coroutines.Dispatchers.IO) {
            try {
                container.musicVideos.prefetch(videoId)
            } catch (e: java.io.IOException) {
                Log.i(WaveApplication.LOG_TAG, "video prefetch failed type=${e.javaClass.simpleName}")
            }
        }
    }

    /**
     * 次の曲の頭の 1MB（256kbps で 30 秒ほど）を取って残す（曲送りで、すぐ鳴らせる）。曲が替わったときと、キュー・シャッフルが変わったときに呼ぶ
     * （次の曲が替わっていなければ、取っている途中のものはそのまま）。失敗したら少し置いて、3回まで試す。
     */
    @androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
    private fun warmNext(
        player: Player,
        attempt: Int = 1,
    ) {
        val next = player.nextMediaItemIndex.takeIf { it != C.INDEX_UNSET } ?: return
        prefetchVideo(player.getMediaItemAt(next))
        val uri = player.getMediaItemAt(next).localConfiguration?.uri ?: return
        val upstream = upstreamFactory ?: return
        // 取り終えた曲・通信できないときは先に取らない
        if (!container.network.online || isDownloaded(player.getMediaItemAt(next))) return
        if (container.audioCache.cachedBytes(uri) >= WARM_BYTES) return
        // 同じ曲を取っている途中なら、そのまま
        if (warmingUri == uri && warming?.first?.isActive == true) return
        warming?.let { (job, warm) ->
            warm.cancel()
            job.cancel()
        }
        val warm = container.audioCache.warm(upstream, uri, WARM_BYTES) ?: return
        warmingUri = uri
        val job =
            scope.launch(kotlinx.coroutines.Dispatchers.IO) {
                try {
                    warm.run()
                    Log.i(WaveApplication.LOG_TAG, "prefetch warmed=${container.audioCache.cachedBytes(uri)}")
                } catch (e: java.io.IOException) {
                    Log.i(WaveApplication.LOG_TAG, "prefetch warm failed type=${e.javaClass.simpleName} attempt=$attempt")
                    if (attempt < WARM_MAX_ATTEMPTS) {
                        kotlinx.coroutines.delay(WARM_RETRY_MS)
                        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Main) {
                            // 次の曲が替わっていれば、替わった先で取り直している
                            if (warmingUri == uri) {
                                warmingUri = null
                                warmNext(player, attempt + 1)
                            }
                        }
                    }
                }
            }
        warming = job to warm
    }

    private var warmingUri: android.net.Uri? = null

    /** 今の曲の URL が調べてなければ調べ、再生履歴の見張りに知らせる。 */
    private fun resolveCurrentForHistory(
        player: Player,
        tracker: PlaybackHistoryTracker,
    ) {
        val uri = player.currentMediaItem?.localConfiguration?.uri ?: return
        val videoId = TrackUri.videoIdOf(uri) ?: return
        val epoch = TrackUri.epochOf(uri)
        if (container.streamCache.peek(videoId, epoch) != null) return
        // 取った曲を通信なしで鳴らしているときは調べない（通信できるときだけ裏で調べる、ADR-0016 の 6）
        if (!container.network.online) return
        val cache = container.streamCache
        scope.launch(kotlinx.coroutines.Dispatchers.IO) {
            val startedInEpoch = cache.epoch
            val result = container.stream.resolver.resolve(videoId, expectedGeneration = epoch)
            if (result is xyz.mooma0750.wave.core.stream.ResolveResult.Ok) cache.put(result.stream, startedInEpoch)
            kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Main) { tracker.onStreamResolved(videoId) }
        }
    }

    private fun prewarmCurrent(
        videoId: String,
        epoch: Long?,
    ) {
        val cache = container.streamCache
        // RSS のエピソードは YouTube で解決しない（ADR-0012）
        if (Feed.isExternal(videoId) || cache.get(videoId, epoch) != null) return
        scope.launch(kotlinx.coroutines.Dispatchers.IO) {
            val startedInEpoch = cache.epoch
            val result = container.stream.resolver.resolve(videoId, expectedGeneration = epoch)
            if (result is xyz.mooma0750.wave.core.stream.ResolveResult.Ok) cache.put(result.stream, startedInEpoch)
            Log.i(WaveApplication.LOG_TAG, "queue restore prewarm ok=${result is xyz.mooma0750.wave.core.stream.ResolveResult.Ok}")
        }
    }

    /** 連続した変更は1回にまとめて保存する。 */
    private fun scheduleSave() {
        if (!restoreSettled) return
        saveJob?.cancel()
        saveJob =
            scope.launch {
                delay(SAVE_DEBOUNCE_MS)
                saveNow()
            }
    }

    private suspend fun saveNow() {
        if (!restoreSettled) return
        val obtainedAt = loggedInAt ?: return
        val queueSession = queue ?: return
        val player = localPlayer ?: return
        // 保存内容を作る前に世代を読む（この後にログアウトの削除が走ったら書かない）
        val epoch = container.queueStore.currentEpoch()
        val saved = queueSession.saved(obtainedAt, player.currentPosition, player.repeatMode)
        if (saved == null) container.queueStore.delete() else container.queueStore.save(saved, epoch)
    }

    private fun failureOf(error: PlaybackException): PlaybackFailure = PlaybackDecisions.failureOf(error.cause, error.errorCode)

    /**
     * このアプリの UI のコントローラーか。パッケージ名は名乗れるので uid で判定し、さらに接続ヒントの値で、
     * Media3 が同じ uid で作る通知用コントローラー（他アプリの Intent を転送しうる）と区別する。
     */
    private fun isOwnUiController(
        session: MediaSession,
        controller: MediaSession.ControllerInfo,
    ): Boolean =
        controller.uid == Process.myUid() &&
            !session.isMediaNotificationController(controller) &&
            controller.connectionHints.getString(PlayerConnection.CONNECTION_TOKEN_KEY) == container.controllerToken

    /** 本人が通知の読み取りを許可したアプリ（時計・車載のコンパニオンなど）。 */
    private fun notificationListenerPackages(): Set<String> =
        runCatching { androidx.core.app.NotificationManagerCompat.getEnabledListenerPackages(this) }.getOrDefault(emptySet())

    private inner class Callback(
        private val queue: QueueSession,
    ) : MediaLibrarySession.Callback {
        override fun onConnect(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
        ): MediaSession.ConnectionResult {
            if (container.isDebuggable) {
                Log.i(WaveApplication.LOG_TAG, "connect package=${controller.packageName} uid=${controller.uid} trusted=${controller.isTrusted} notification=${session.isMediaNotificationController(controller)} version=${controller.controllerVersion}")
            }
            val access =
                ControllerGate.classify(
                    isOwnNotificationController = isOwnNotificationController(session, controller),
                    isOwnUiController = isOwnUiController(session, controller),
                    isTrusted = controller.isTrusted,
                    // 通知を読める（本人が許可した）アプリは、通知のボタンを押せる立場なので、つないでも新しくできることは増えない。
                    // 時計・車載のコンパニオンはここに当たる（Media3 の isTrusted はこれを拾わないことがある）
                    readsOurNotification = { controller.packageName in notificationListenerPackages() },
                )
            return when (access) {
                // 通知用コントローラーには、評価のボタンのコマンドだけを足す（受けるときにトークンを確かめる）
                ControllerGate.Access.OwnNotification ->
                    MediaSession.ConnectionResult
                        .AcceptedResultBuilder(session, controller)
                        .setAvailableSessionCommands(
                            MediaSession.ConnectionResult.DEFAULT_SESSION_COMMANDS
                                .buildUpon()
                                .add(SessionCommand(QueueCommands.TOGGLE_LIKE, Bundle.EMPTY))
                                .build(),
                        ).setAvailablePlayerCommands(playerCommands)
                        .setMediaButtonPreferences(likeButtons(likes?.state ?: LikeState()))
                        .build()
                // システム（ロック画面・Bluetooth はプラットフォームのセッション経由）・信頼された外部・通知を読めるアプリは、再生の操作だけ
                // （このアプリのキューの操作・評価のコマンドは渡さない）
                ControllerGate.Access.PlaybackOnly -> {
                    if (!controller.isTrusted) Log.i(WaveApplication.LOG_TAG, "controller accepted via notification access package=${controller.packageName}")
                    MediaSession.ConnectionResult
                        .AcceptedResultBuilder(session, controller)
                        .setAvailableSessionCommands(MediaSession.ConnectionResult.DEFAULT_SESSION_COMMANDS)
                        .setAvailablePlayerCommands(playerCommands)
                        .build()
                }
                // 信頼されていない他アプリは、Media3 のコントローラーでもレガシー（MediaBrowser で公開 Service につなぐ）でも拒否する。
                // レガシーで受け入れると、プラットフォームのセッションのトークンを渡すことになり、PlaybackState の custom action の
                // extras（通知の評価ボタンのトークン）とキューを読ませてしまう（F1d inner gate 指摘1）
                ControllerGate.Access.Reject -> {
                    Log.w(WaveApplication.LOG_TAG, "controller rejected package=${controller.packageName} uid=${controller.uid} version=${controller.controllerVersion}")
                    MediaSession.ConnectionResult.reject()
                }
                ControllerGate.Access.OwnUi -> {
                    val commands =
                        MediaSession.ConnectionResult.DEFAULT_SESSION_COMMANDS
                            .buildUpon()
                            .apply { QueueCommands.all.forEach(::add) }
                            .build()
                    MediaSession.ConnectionResult.accept(commands, playerCommands)
                }
            }
        }

        override fun onCustomCommand(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
            customCommand: SessionCommand,
            args: Bundle,
        ): ListenableFuture<SessionResult> {
            if (customCommand.customAction == QueueCommands.TOGGLE_LIKE) {
                // Android 13 以降のシステムのメディア操作は、Media3 が通知用コントローラーに差し替えて届ける。extras を返すかは SystemUI 次第（未確認）
                val allowed = isOwnUiController(session, controller) || (isOwnNotificationController(session, controller) && hasNotificationToken(args))
                if (!allowed) return Futures.immediateFuture(SessionResult(SessionError.ERROR_PERMISSION_DENIED))
                val target = if (args.containsKey(QueueCommands.KEY_TARGET_LIKED)) args.getBoolean(QueueCommands.KEY_TARGET_LIKED) else null
                val accepted = likes?.setLiked(args.getString(QueueCommands.KEY_VIDEO_ID), target) == true
                // 通知（アプリの外）から高く評価したら、書けたときに「プレイリストに追加」のボタン付きで知らせる
                if (accepted && target == true && !isOwnUiController(session, controller) && likes?.state?.pending == true) likeNoticeFor = likes?.state?.videoId
                return Futures.immediateFuture(SessionResult(if (accepted) SessionResult.RESULT_SUCCESS else SessionError.ERROR_INVALID_STATE))
            }
            if (!isOwnUiController(session, controller)) return Futures.immediateFuture(SessionResult(SessionError.ERROR_PERMISSION_DENIED))
            if (customCommand.customAction == QueueCommands.SET_LIVE_VIDEO) {
                // 今のライブの曲を、映像を見るための画質（または音のための画質）の URI に差し替えて読み直す（ライブは今の時点から流れる）
                val local = localPlayer ?: return Futures.immediateFuture(SessionResult(SessionError.ERROR_INVALID_STATE))
                val item = local.currentMediaItem
                val uri = item?.localConfiguration?.uri
                if (item == null || uri == null || TrackUri.liveVideoIdOf(uri) == null) return Futures.immediateFuture(SessionResult(SessionError.ERROR_INVALID_STATE))
                val on = args.getBoolean(QueueCommands.KEY_ON)
                if (TrackUri.isLiveVideo(uri) != on) {
                    suppressingV2 { local.replaceMediaItem(local.currentMediaItemIndex, item.buildUpon().setUri(TrackUri.withLiveVideo(uri, on)).build()) }
                    Log.i(WaveApplication.LOG_TAG, "live video=$on")
                }
                return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
            }
            if (customCommand.customAction in USER_SELECTIONS) skipGuard.onUserSelection()
            val local = localPlayer ?: return Futures.immediateFuture(SessionResult(SessionError.ERROR_INVALID_STATE))
            // ほかの端末を映している間の「次に再生」「キューに追加」は、鳴らしている端末のキューへ送る（手元のキューに入れても使われない）
            val manager = container.connectV2
            // ほかの端末を映している間のシャッフルは、鳴らしている端末のシャッフルを入れ切りする
            if (manager != null && session.player === remotePlayer && customCommand.customAction == QueueCommands.TOGGLE_SHUFFLE) {
                val mirrored = manager.remotePlayback.value
                if (mirrored?.modesControllable != true) return Futures.immediateFuture(SessionResult(SessionError.ERROR_NOT_SUPPORTED))
                manager.shuffle(mirrored.shuffle != true)
                return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
            }
            if (manager != null && session.player === remotePlayer && manager.remotePlayback.value != null &&
                (customCommand.customAction == QueueCommands.ADD_NEXT || customCommand.customAction == QueueCommands.ADD_TO_END)
            ) {
                val songs = QueueCommands.songsOf(args) ?: QueueCommands.songOf(args)?.let(::listOf)
                if (songs.isNullOrEmpty()) return Futures.immediateFuture(SessionResult(SessionError.ERROR_BAD_VALUE))
                manager.queueAdd(queue.remoteItemsOf(songs), next = customCommand.customAction == QueueCommands.ADD_NEXT)
                return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
            }
            // ほかの端末を映している間のキューの並べ替え・外す・消去は、鳴らしている端末のキューへ送る。手元のキューはグループの最新の再生に
            // 合わせてある（stageLatest）ので項目の ID は同じ。見た目がすぐ変わるよう手元でも動かす（その端末から届くキューで上書きされる）
            if (manager != null && session.player === remotePlayer && manager.remotePlayback.value != null &&
                customCommand.customAction in setOf(QueueCommands.MOVE, QueueCommands.REMOVE, QueueCommands.CLEAR_USER_QUEUE, QueueCommands.CLEAR_FLOW)
            ) {
                when (customCommand.customAction) {
                    QueueCommands.MOVE -> {
                        val id = QueueCommands.itemIdOf(args)
                        val to = QueueCommands.toIndexOf(args)
                        // 画面の並びは、その端末から届いたキュー（remotePlayback の項目の ID）
                        val ids = manager.remotePlayback.value?.itemIds.orEmpty()
                        if (id == null || to == null || id !in ids) return Futures.immediateFuture(SessionResult(SessionError.ERROR_BAD_VALUE))
                        // 動かした後の並びで、すぐ上の曲の後ろへ（すぐ上が今の曲なら今の曲の直後）
                        val after = (ids - id).getOrNull(to - 1) ?: return Futures.immediateFuture(SessionResult(SessionError.ERROR_BAD_VALUE))
                        manager.queueMove(id, after)
                        suppressingV2 { queue.move(id, to) }
                    }
                    QueueCommands.REMOVE -> {
                        val id = QueueCommands.itemIdOf(args) ?: return Futures.immediateFuture(SessionResult(SessionError.ERROR_BAD_VALUE))
                        manager.queueRemove(listOf(id))
                        suppressingV2 { queue.remove(id) }
                    }
                    QueueCommands.CLEAR_FLOW -> {
                        val currentId = local.currentMediaItem?.mediaId ?: return Futures.immediateFuture(SessionResult(SessionError.ERROR_BAD_VALUE))
                        manager.queueClearFlow(currentId)
                        suppressingV2 { queue.clearFlow() }
                    }
                    else -> {
                        val ids = queue.upcomingUserItemIds()
                        if (ids.isNotEmpty()) manager.queueRemove(ids)
                        suppressingV2 { queue.clearUserQueue() }
                    }
                }
                return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
            }
            // ほかの端末を映している間にキューの曲を選んだ: 手元のキューはグループの最新の再生に合わせてある（stageLatest）ので、同じ項目へ飛んでその端末で鳴らしてもらう。
            // 合わせる前で手元に無い曲なら、違う曲を鳴らしてもらわないよう何もしない
            if (manager != null && session.player === remotePlayer && manager.remotePlayback.value != null && customCommand.customAction == QueueCommands.JUMP) {
                val itemId = QueueCommands.itemIdOf(args)
                if (itemId == null || (0 until local.mediaItemCount).none { local.getMediaItemAt(it).mediaId == itemId }) {
                    Log.i(WaveApplication.LOG_TAG, "connect-v2 jump on remote skipped (not staged)")
                    return Futures.immediateFuture(SessionResult(SessionError.ERROR_BAD_VALUE))
                }
            }
            val wasEmpty = local.mediaItemCount == 0
            val wasPlaying = local.playWhenReady
            // 曲を選ぶ処理の中の play() は、再生ボタン（D-9）として知らせない。後で「曲を選んだ」を1回だけ知らせる（レビュー p6b34 高-1）
            val handled =
                suppressingV2 {
                    when (customCommand.customAction) {
                        QueueCommands.PLAY_SONG -> QueueCommands.songOf(args)?.let { queue.playSong(it) }
                        QueueCommands.PLAY_FROM ->
                            QueueCommands.playFromOf(args)?.let { queue.playFrom(it.songs, it.startIndex, it.playlistId, it.continuation, it.shuffle) }
                        QueueCommands.ADD_NEXT -> QueueCommands.songsOf(args)?.let { queue.addNext(it) } ?: QueueCommands.songOf(args)?.let { queue.addNext(it) }
                        QueueCommands.ADD_TO_END -> QueueCommands.songsOf(args)?.let { queue.addToEnd(it) } ?: QueueCommands.songOf(args)?.let { queue.addToEnd(it) }
                        QueueCommands.REMOVE -> QueueCommands.itemIdOf(args)?.let { queue.remove(it) }
                        QueueCommands.JUMP -> QueueCommands.itemIdOf(args)?.let { queue.jumpTo(it) }
                        QueueCommands.MOVE -> QueueCommands.itemIdOf(args)?.let { id -> QueueCommands.toIndexOf(args)?.let { queue.move(id, it) } }
                        QueueCommands.TOGGLE_SHUFFLE -> queue.toggleShuffle()
                        QueueCommands.CLEAR_USER_QUEUE -> queue.clearUserQueue()
                        QueueCommands.CLEAR_FLOW -> queue.clearFlow()
                        else -> null
                    }
                }
            // ほかの端末を映している間に曲を選んだ: 手元では鳴らさず（用意だけ）、その端末で鳴らしてもらう（Spotify と同じ）
            val remoteTarget = container.connectV2?.remotePlayback?.value?.deviceId
            if (handled != null && remoteTarget != null && customCommand.customAction in USER_SELECTIONS && session.player === remotePlayer) {
                suppressingV2 { local.pause() }
                container.connectV2?.playOnRemote(remoteTarget)
                return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
            }
            // 曲を選んだ（キューを置き換えた・飛んだ）のは、本人が新しく再生を始めたこと（L-3）
            // 空のキュー・最後まで行ったキューに「次に再生」「最後に追加」で足して再生が始まった場合も、新しい再生（再レビュー 低-O）
            val newSelection =
                PlaybackDecisions.startedNewSelection(
                    handled = handled != null,
                    userSelection = customCommand.customAction in USER_SELECTIONS,
                    wasEmpty = wasEmpty,
                    wasPlaying = wasPlaying,
                    itemCountAfter = local.mediaItemCount,
                    playWhenReadyAfter = local.playWhenReady,
                )
            if (newSelection) container.connectV2Host.listener?.onUserStartedPlayback(newSelection = true)
            return Futures.immediateFuture(SessionResult(if (handled != null) SessionResult.RESULT_SUCCESS else SessionError.ERROR_BAD_VALUE))
        }

        override fun onMediaButtonEvent(
            session: MediaSession,
            controllerInfo: MediaSession.ControllerInfo,
            intent: Intent,
        ): Boolean {
            if (container.isDebuggable) {
                Log.i(WaveApplication.LOG_TAG, "media button package=${controllerInfo.packageName} uid=${controllerInfo.uid} trusted=${controllerInfo.isTrusted} notification=${session.isMediaNotificationController(controllerInfo)} version=${controllerInfo.controllerVersion}")
            }
            return super.onMediaButtonEvent(session, controllerInfo, intent)
        }

        override fun onPostConnect(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
        ) {
            if (isOwnUiController(session, controller)) {
                session.setSessionExtras(controller, ownUiExtras())
                ownUiConnected = true
                maybeRestore()
            }
        }

        /** MediaItem の直接の追加は受け付けない。キューの操作はカスタムコマンドだけ（任意の videoId を解決させない）。 */
        override fun onAddMediaItems(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            mediaItems: MutableList<MediaItem>,
        ): ListenableFuture<MutableList<MediaItem>> = Futures.immediateFailedFuture(UnsupportedOperationException("use queue commands"))

        /** ルートはどの相手にも返す（子は車にだけ見せる）。ルートが無いと、時計などの古い作りのアプリがつなげない。 */
        override fun onGetLibraryRoot(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            params: MediaLibraryService.LibraryParams?,
        ): ListenableFuture<LibraryResult<MediaItem>> = Futures.immediateFuture(LibraryResult.ofItem(carBrowser.root(), params))

        override fun onGetChildren(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            parentId: String,
            page: Int,
            pageSize: Int,
            params: MediaLibraryService.LibraryParams?,
        ): ListenableFuture<LibraryResult<com.google.common.collect.ImmutableList<MediaItem>>> {
            if (!isCarController(session, browser)) return Futures.immediateFuture(LibraryResult.ofItemList(com.google.common.collect.ImmutableList.of(), params))
            return scope.future {
                val children = carBrowser.children(parentId) ?: return@future LibraryResult.ofError(SessionError.ERROR_IO)
                val from = (page.coerceAtLeast(0).toLong() * pageSize.coerceAtLeast(1)).coerceAtMost(children.size.toLong()).toInt()
                val to = (from + pageSize.coerceAtLeast(1)).coerceAtMost(children.size)
                LibraryResult.ofItemList(com.google.common.collect.ImmutableList.copyOf(children.subList(from, to)), params)
            }
        }

        /** 車で一覧の曲を選んだ: 画面で選んだときと同じキューの操作で流し、できたキューを返す（Media3 がそれを再生器に置き直す）。 */
        override fun onSetMediaItems(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            mediaItems: MutableList<MediaItem>,
            startIndex: Int,
            startPositionMs: Long,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
            val selection = mediaItems.singleOrNull()?.mediaId?.takeIf { isCarController(mediaSession, controller) }?.let(carBrowser::selection)
            val local = localPlayer
            if (selection == null || local == null) return super.onSetMediaItems(mediaSession, controller, mediaItems, startIndex, startPositionMs)
            skipGuard.onUserSelection()
            // ほかの端末を映していたら、手元の再生器に戻してから流す（車では手元で鳴らす）
            if (mediaSession.player !== local) mediaSession.player = local
            suppressingV2 { queue.playFrom(selection.songs, selection.index, selection.playlistId, selection.continuation) }
            container.connectV2Host.listener?.onUserStartedPlayback(newSelection = true)
            return Futures.immediateFuture(currentItems(local))
        }

        /**
         * 再生の再開: キューが空のときに「再生」が来た。車（Android Auto）・システムのメディアの操作からなら、保存したキューを戻して返す。
         * 明示的な Intent（メディアボタン）からは戻さない（MediaButtonReceiver は置かない、ADR-0006 の 8・ADR-0014）。
         */
        override fun onPlaybackResumption(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            isForPlayback: Boolean,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
            val local = localPlayer
            if (local == null || !mayResume(mediaSession, controller)) return Futures.immediateFailedFuture(UnsupportedOperationException("resumption not allowed"))
            Log.i(WaveApplication.LOG_TAG, "resumption package=${controller.packageName} playback=$isForPlayback")
            return scope.future {
                // 起動した直後は、保存したログインの復元が終わっていない
                withTimeoutOrNull(RESUME_WAIT_MS) { container.authManager.state.first { it !is AuthState.Restoring } }
                withTimeoutOrNull(RESUME_WAIT_MS) { while (loggedInAt == null) delay(RESUME_POLL_MS) }
                val obtainedAt = loggedInAt
                if (local.mediaItemCount == 0 && obtainedAt != null && !restoreStarted) {
                    restoreStarted = true
                    restoreSavedQueue(queue, local, obtainedAt)
                    restoreSettled = true
                } else {
                    // 画面からの戻しが進んでいる最中なら、終わるのを待つ
                    withTimeoutOrNull(RESUME_WAIT_MS) { while (restoreStarted && !restoreSettled) delay(RESUME_POLL_MS) }
                }
                if (local.mediaItemCount == 0) throw IllegalStateException("nothing to resume")
                Log.i(WaveApplication.LOG_TAG, "resumption restored size=${local.mediaItemCount}")
                currentItems(local)
            }
        }
    }

    /** 今の再生器のキュー（Media3 に返すと、同じ並びが置き直される）。 */
    private fun currentItems(player: Player): MediaSession.MediaItemsWithStartPosition =
        MediaSession.MediaItemsWithStartPosition(
            (0 until player.mediaItemCount).map(player::getMediaItemAt),
            player.currentMediaItemIndex,
            player.currentPosition,
        )

    /** onConnect で再生の操作を許した外部の相手か（信頼された・通知を読める）。 */
    private fun playsOnly(
        session: MediaSession,
        controller: MediaSession.ControllerInfo,
    ): Boolean =
        ControllerGate.classify(
            isOwnNotificationController = isOwnNotificationController(session, controller),
            isOwnUiController = isOwnUiController(session, controller),
            isTrusted = controller.isTrusted,
            readsOurNotification = { controller.packageName in notificationListenerPackages() },
        ) == ControllerGate.Access.PlaybackOnly

    /** Android Auto か。名乗ったパッケージを、つないできた uid が本当に持っているかも確かめる（ADR-0014）。 */
    private fun isCarController(
        session: MediaSession,
        controller: MediaSession.ControllerInfo,
    ): Boolean =
        controller.packageName == CarBrowser.CAR_PACKAGE &&
            runCatching { packageManager.getPackagesForUid(controller.uid)?.contains(CarBrowser.CAR_PACKAGE) == true }.getOrDefault(false) &&
            playsOnly(session, controller)

    /** 再生の再開で保存したキューを戻してよい相手か（車・システムのメディアの操作。自アプリの画面は画面の側で戻す）。 */
    private fun mayResume(
        session: MediaSession,
        controller: MediaSession.ControllerInfo,
    ): Boolean = isOwnUiController(session, controller) || (controller.isTrusted && playsOnly(session, controller)) || isCarController(session, controller)

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession? = session

    override fun onStartCommand(
        intent: Intent?,
        flags: Int,
        startId: Int,
    ): Int {
        // 通知のカスタムボタンは評価だけ。トークンの無い Intent（他アプリからの明示的 Intent）は、通知用コントローラーへ転送させない
        if (intent?.action == CUSTOM_NOTIFICATION_ACTION && !isOwnNotificationIntent(intent)) {
            Log.w(WaveApplication.LOG_TAG, "notification intent dropped")
            return START_NOT_STICKY
        }
        return super.onStartCommand(intent, flags, startId)
    }

    private fun isOwnNotificationIntent(intent: Intent): Boolean =
        try {
            intent.getStringExtra(EXTRAS_KEY_CUSTOM_NOTIFICATION_ACTION) == QueueCommands.TOGGLE_LIKE &&
                hasNotificationToken(intent.getBundleExtra(EXTRAS_KEY_CUSTOM_NOTIFICATION_ACTION_EXTRAS))
        } catch (_: RuntimeException) {
            false
        }

    override fun onTaskRemoved(rootIntent: Intent?) {
        val player = localPlayer
        val playing = player != null && PlaybackDecisions.isActivelyPlaying(player.playWhenReady, player.playbackState)
        // ほかの端末が鳴っていて、それを映しているなら、通知・ロック画面からの操作を続けられるよう残す
        val mirror = remotePlayer
        val current = session
        if (current != null && mirror != null && current.player === mirror) {
            if (mirror.isPlaying) return
            // 映しているだけなら、閉じるときの一時停止を相手へ送らない（手元の再生器に戻してから止める）
            player?.let { current.player = it }
        }
        if (!playing) pauseAllPlayersAndStopSelf()
    }

    override fun onDestroy() {
        queueNotice.cancel()
        // 再生が終わった: ウィジェットは「再生していない」に戻す
        xyz.mooma0750.wave.widget.WidgetHooks.onNowPlayingChanged(this, null)
        artworkLoaders.forEach(ArtworkLoader::release)
        artworkLoaders.clear()
        artwork = null
        relayReleaseJob?.cancel()
        if (relayHeld) container.connectV2?.relay?.release()
        relayHeld = false
        remoteRelayReleaseJob?.cancel()
        if (remoteRelayHeld) container.connectV2?.relay?.release()
        remoteRelayHeld = false
        handoffEndpoint?.let { container.handoffHost.unregister(it) }
        connectV2Endpoint?.let { container.connectV2Host.unregister(it) }
        handoffEndpoint = null
        // scope を止めると待っている保存が捨てられるので、その前に最後の状態を書く
        val obtainedAt = loggedInAt
        val queueSession = queue
        val lastPlayer = localPlayer
        if (restoreSettled && obtainedAt != null && queueSession != null && lastPlayer != null) {
            val epoch = container.queueStore.currentEpoch()
            queueSession.saved(obtainedAt, lastPlayer.currentPosition, lastPlayer.repeatMode)?.let { container.queueStore.saveBlocking(it, epoch) }
        }
        scope.cancel()
        session?.release()
        localPlayer?.release()
        remotePlayer?.release()
        session = null
        localPlayer = null
        remotePlayer = null
        queue = null
        likes = null
        super.onDestroy()
    }

    private companion object {
        /** 次の曲の頭を取るのに失敗したとき、もう一度試すまでの間と回数。 */
        const val WARM_MAX_ATTEMPTS = 3
        const val WARM_RETRY_MS = 15_000L
        /** 次の曲を先に取っておくバイト数。 */
        private const val WARM_BYTES = 1024L * 1024

        /** 時計の MainActivity が再生画面を開く印（wear の MainActivity.EXTRA_OPEN_NOW_PLAYING と同じ値）。 */
        const val OPEN_NOW_PLAYING = "open_now_playing"

        const val MAX_CONSECUTIVE_SKIPS = 3
        const val SAVE_DEBOUNCE_MS = 1_000L
        const val RELAY_HOLD_AFTER_PAUSE_MS = 9 * 60 * 1000L
        private const val HANDED_OFF_RELEASE_DELAY_MS = 5_000L

        /** ほかの端末を映すものが無くなってから、中継を離すまで（つなぎ直しの間に消えたのなら、戻るのを待つ）。 */
        const val REMOTE_LOST_RELEASE_DELAY_MS = 60_000L
        const val PERIODIC_SAVE_MS = 60_000L
        val SAVE_EVENTS =
            intArrayOf(
                Player.EVENT_TIMELINE_CHANGED,
                Player.EVENT_MEDIA_ITEM_TRANSITION,
                Player.EVENT_IS_PLAYING_CHANGED,
                Player.EVENT_REPEAT_MODE_CHANGED,
                Player.EVENT_POSITION_DISCONTINUITY,
            )
        val USER_SELECTIONS = setOf(QueueCommands.PLAY_SONG, QueueCommands.PLAY_FROM, QueueCommands.JUMP)
        const val V2_SNAPSHOT_ID = "00000000-0000-4000-8000-000000000000"

        /** 通知・ロック画面・時計に渡す画像の、長辺の上限。 */
        const val ARTWORK_MAX_PIXELS = 1024

        /** 再生の再開で、ログインの復元・画面からの戻しを待つ長さ。 */
        const val RESUME_WAIT_MS = 10_000L
        const val RESUME_POLL_MS = 100L
        const val CUSTOM_NOTIFICATION_ACTION = "androidx.media3.session.CUSTOM_NOTIFICATION_ACTION"
        const val EXTRAS_KEY_CUSTOM_NOTIFICATION_ACTION = "androidx.media3.session.EXTRAS_KEY_CUSTOM_NOTIFICATION_ACTION"
        const val EXTRAS_KEY_CUSTOM_NOTIFICATION_ACTION_EXTRAS = "androidx.media3.session.EXTRAS_KEY_CUSTOM_NOTIFICATION_ACTION_EXTRAS"

        /**
         * すべてのコントローラーから、シャッフルモードの切り替えを外す（決定 G-5）。
         * Media3 のシャッフル順は並びと別に持つので、Bluetooth などから有効にされるとキューの表示と続きの取得が食い違う
         */
        fun withoutShuffleMode(commands: Player.Commands): Player.Commands = commands.buildUpon().remove(Player.COMMAND_SET_SHUFFLE_MODE).build()
    }
}

/** QueueSession の続きの取得元を MusicRepository で実装する。 */
private class RepositoryContentSource(
    private val music: MusicRepository,
) : QueueContentSource {
    override suspend fun upNext(
        videoId: String?,
        playlistId: String?,
        continuation: String?,
        expectedGeneration: Long?,
    ): CallResult<UpNextPage> = music.upNext(videoId, playlistId, continuation, expectedGeneration)

    override suspend fun playlistPage(
        playlistId: String,
        continuation: String,
        expectedGeneration: Long?,
    ): CallResult<SongPage> =
        when (val result = music.playlist(playlistId, continuation, expectedGeneration)) {
            is CallResult.Ok -> CallResult.Ok(SongPage(result.value.songs, result.value.continuation))
            is CallResult.Failed -> result
        }
}

/** 再試行しない失敗と、時間をおく失敗を分ける。 */
@OptIn(UnstableApi::class)
class WaveLoadErrorHandlingPolicy : DefaultLoadErrorHandlingPolicy() {
    override fun getRetryDelayMsFor(loadErrorInfo: LoadErrorHandlingPolicy.LoadErrorInfo): Long =
        PlaybackDecisions.retryDelayFor(loadErrorInfo.exception, loadErrorInfo.errorCount) ?: super.getRetryDelayMsFor(loadErrorInfo)
}
