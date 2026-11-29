import Foundation
import WaveCore

/// アプリ全体で1つずつ持つもの（Windows の AppServices と同じ）。
@MainActor
enum AppServices {
    private(set) static var settings: Settings!
    /// YouTube への通信（cookie を自動で持たない）。
    private(set) static var client: InnerTubeClient!
    /// 音声・映像のバイトの取得（認証のヘッダを付けない）。
    nonisolated(unsafe) private(set) static var mediaSession: URLSession!
    private(set) static var music: MusicRepository!
    /// ライブ配信の検索と HLS の解決（www.youtube.com。ログインの情報を付けない、別の cookie なしの通信）。
    private(set) static var live: LiveClient!
    private(set) static var resolver: StreamResolver!
    /// 曲の音を端末に残す（曲送り・戻しですぐ鳴らす）。
    nonisolated(unsafe) private(set) static var audioCache: AudioCache!
    private(set) static var stats: PlaybackStats!
    /// この端末の聴取ログ（統計。ADR-0018）と、統計の行のアートワーク・再生できる曲の記憶。
    private(set) static var listens: ListenLog!
    private(set) static var listenArt: ListenArtworkCache!
    private(set) static var lyrics: LyricsService!
    /// 歌詞の一節から曲を探す（検索の「歌詞」）。歌詞は再生画面と同じところから取り、同じキャッシュを使う。
    private(set) static var lyricsSearch: LyricsSearch!
    private(set) static var credentials: CredentialStore!
    private(set) static var player: PlayerService!
    private(set) static var library: LibraryState!
    /// RSS のポッドキャスト（この端末の登録と聴いたところ、目録の検索とフィードの取得。ADR-0012）。
    private(set) static var feeds: FeedStore!
    private(set) static var account: AccountState!
    /// ダウンロードとスマートダウンロード（ADR-0016）。
    private(set) static var downloads: Downloads!
    /// 登録したアーティストの新作。
    private(set) static var releases: Releases!
    /// Claude との会話（アプリが動いている間だけ持つ）。
    private(set) static var ai: AiChat!
    /// 端末の連携（中継の場所が設定に無ければ使えない）。
    private(set) static var connect: ConnectService!
    #if os(macOS)
        /// Discord に再生中の曲を出す（設定でオンにしたときだけ）。
        private(set) static var discord: DiscordStatus!
    #endif
    /// 画面の移り変わり。
    private(set) static var nav: Nav!
    /// 画面の下の知らせ。
    private(set) static var toast: ToastCenter!

    nonisolated private static let clockStart = Date()
    nonisolated static func clockMs() -> Int64 { Int64(Date().timeIntervalSince(clockStart) * 1000) }

    static func initialize() {
        settings = Settings.load()
        L.initialize(settings.language)
        RangeStream.diagnostics = { AppPaths.log($0) }
        PodcastFeedClient.diagnostics = { AppPaths.log($0) }
        let session = InnerTubeClient.createSession()
        mediaSession = InnerTubeClient.createSession()
        let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        audioCache = AudioCache(directory: caches.appendingPathComponent("wave-audio"), nowMs: { Int64(Date().timeIntervalSince1970 * 1000) })
        // YouTube から届く文字（棚の見出しなど）を画面と同じ言語にする
        client = InnerTubeClient(session: session, hl: L.hl)
        // 曲名を元の表記で出すか（設定を切り替えると、次の読み取りから効く）
        client.originalTitles = settings.originalTitles
        // ログインの状態（切れた・疑い）を設定の画面へ映す。知らせの順に頼らず、届いたときの今の値を読む
        client.sessionStateChanged = { _ in
            Task { @MainActor in AppServices.account?.session = AppServices.client.sessionState }
        }
        live = LiveClient(session: InnerTubeClient.createSession(), hl: L.hl, gl: client.gl, nowMs: { AppServices.clockMs() })
        music = MusicRepository(client: client, live: live)
        resolver = StreamResolver(client: client, cipher: PlayerCipherProvider(session: session, nowMs: { AppServices.clockMs() }), nowMs: { AppServices.clockMs() })
        stats = PlaybackStats(client: client)
        listens = ListenLog(directory: AppPaths.data)
        listenArt = ListenArtworkCache(fileURL: AppPaths.file("listen-art.json"))
        // 歌詞の YouTube Music の時刻付き（歌詞のタブの ID だけを送る）と LRCLIB（曲名・アーティスト名・アルバム名・長さだけを送る）へは、
        // 認証情報を持たない別の通信で送る（ADR-0003）
        let version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.1.0"
        lyrics = LyricsService(
            music: music,
            lrclib: LrclibClient(session: InnerTubeClient.createSession(), userAgent: "wave-mac/\(version)"),
            timed: YouTubeTimedLyricsClient(session: InnerTubeClient.createSession(), hl: L.hl, gl: client.gl))
        lyricsSearch = LyricsSearch(music: music, lyrics: lyrics)
        credentials = CredentialStore()
        toast = ToastCenter()
        nav = Nav()
        account = AccountState()
        feeds = FeedStore()
        library = LibraryState()
        downloads = Downloads()
        player = PlayerService()
        ai = AiChat()
        account.restore()
        // 前回のキューを、再生を始めずに戻す（同じログインのときだけ）
        player.restoreSavedQueue()
        // 中継の宛先は設定にあればそれ、無ければ組んだときに書き込んだもの（Android の local.properties の wave.relayV2Url と同じ）
        let built = { (key: String) in (Bundle.main.object(forInfoDictionaryKey: key) as? String).flatMap { $0.isEmpty ? nil : $0 } }
        connect = ConnectService(player: player, relayUrl: settings.relayV2Url ?? built("WaveRelayV2Url"),
                                 relayHost: settings.relayV2Host ?? built("WaveRelayV2Host"))
        // RSS の登録と聴いたところを、グループの端末の間で合わせる（ADR-0013）
        feeds.startSync()
        releases = Releases()
        releases.start()
        downloads.start()
        ListenHistorySync.loop()
        #if os(macOS)
            discord = DiscordStatus()
        #endif
        account.changed.append { library.refresh() }
        library.refresh()
        #if WAVE_DEBUG && os(macOS)
            DebugCommands.start()
        #endif
    }

    /// プレイリストの一覧が届いた（起動直後は、これを待ってから今の曲を先読みする）。
    static func onLibraryLoaded() {
        prefetchMembership()
    }

    private static var membershipTask: Task<Void, Never>?

    /// 再生が始まった曲がどのプレイリストに入っているかを先に調べておく（追加の画面をすぐ出し、評価のボタンに✓を付ける。Android と同じ）。
    static func prefetchMembership() {
        membershipTask?.cancel()
        let membership = library.membership
        player.inPlaylist = membership.isSavedNowPlaying(player.current?.videoId)
        // RSS のエピソードは YouTube のプレイリストに入らない（ADR-0012）
        guard let song = player.current, client.isLoggedIn, !Feed.isExternal(song.videoId) else { return }
        let ids = library.editable.map(\.playlistId)
        membershipTask = Task { await membership.prefetch(ids, song.videoId) }
    }
}
