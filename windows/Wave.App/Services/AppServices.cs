using System.Diagnostics;
using Microsoft.UI.Dispatching;
using Wave.Core.Lyrics;
using Wave.Core.Music;
using Wave.Core.Net;
using Wave.Core.Stream;

namespace Wave.App.Services;

/// <summary>アプリ全体で1つずつ持つもの。</summary>
public static class AppServices
{
    private static readonly Stopwatch Clock = Stopwatch.StartNew();

    public static Settings Settings { get; private set; } = null!;
    /// <summary>YouTube への通信（cookie を自動で持たない）。</summary>
    public static HttpClient Http { get; private set; } = null!;
    /// <summary>曲の音を端末に残す（曲送り・戻しですぐ鳴らす）。</summary>
    public static AudioCache AudioCache { get; private set; } = null!;
    public static InnerTubeClient Client { get; private set; } = null!;
    public static MusicRepository Music { get; private set; } = null!;
    /// <summary>ライブ配信の検索と HLS の解決（www.youtube.com。YouTube Music の認証情報を持たない別の HttpClient で送る）。</summary>
    public static LiveClient Live { get; private set; } = null!;
    public static StreamResolver Resolver { get; private set; } = null!;
    /// <summary>RSS のポッドキャストのフィードと音声の取得用（ADR-0012）。cookie を持たず、https の間だけリダイレクトを追う。</summary>
    public static HttpClient FeedHttp { get; private set; } = null!;
    /// <summary>RSS のポッドキャストの検索（Apple の目録）とフィードの読み取り。</summary>
    public static PodcastFeedClient Feeds { get; private set; } = null!;
    /// <summary>RSS で登録した番組と聴いたところ（この端末だけ。ログアウトでも消さない）。</summary>
    public static FeedLibrary FeedLibrary { get; private set; } = null!;
    public static PlaybackStats Stats { get; private set; } = null!;
    public static LyricsService Lyrics { get; private set; } = null!;
    /// <summary>歌詞の一節から曲を探す（検索の「歌詞」の絞り込み）。</summary>
    public static LyricsSearch LyricsSearch { get; private set; } = null!;
    public static CredentialStore Credentials { get; private set; } = null!;
    public static PlayerService Player { get; private set; } = null!;
    public static LibraryState Library { get; private set; } = null!;
    public static AccountState Account { get; private set; } = null!;
    /// <summary>ダウンロードとスマートダウンロード（ADR-0016）。</summary>
    public static Downloads Downloads { get; private set; } = null!;
    public static ListenStore Listens { get; private set; } = null!;
    /// <summary>登録したアーティストの新作。</summary>
    public static Releases Releases { get; private set; } = null!;
    /// <summary>Claude との会話（アプリが動いている間だけ持つ）。</summary>
    public static AiChat Ai { get; } = new();
    /// <summary>端末の連携（中継の場所が設定に無ければ使えない）。</summary>
    public static global::Wave.App.Services.Connect.ConnectService Connect { get; private set; } = null!;
    /// <summary>Discord に再生中の曲を出す（設定でオンにしたときだけ）。</summary>
    public static DiscordStatus Discord { get; private set; } = null!;
    /// <summary>同じ PC のほかのアプリ向けの口（docs/local-api.md）。待ち受けられなければ null。</summary>
    public static Wave.Core.LocalApi.LocalApiServer? LocalApi { get; private set; }
    /// <summary>Spotify から移す作業（設定から開く）。</summary>
    public static SpotifyTransfer Transfer { get; private set; } = null!;

    public static void Initialize(DispatcherQueue ui)
    {
        Settings = Settings.Load();
        L.Initialize(Settings.Language);
        RangeStream.Diagnostics = AppPaths.Log;
        Http = InnerTubeClient.CreateHttpClient();
        AudioCache = new AudioCache(Path.Combine(AppPaths.Data, "audio-cache"), () => DateTimeOffset.UtcNow.ToUnixTimeMilliseconds());
        // YouTube から届く文字（棚の見出しなど）を画面と同じ言語にする
        Client = new InnerTubeClient(Http, L.Hl) { OriginalTitles = Settings.OriginalTitles };
        Live = new LiveClient(InnerTubeClient.CreateHttpClient(), Client.Hl, Client.Gl, () => Clock.ElapsedMilliseconds);
        Music = new MusicRepository(Client, Live);
        Resolver = new StreamResolver(Client, new PlayerCipherProvider(Http, () => Clock.ElapsedMilliseconds), () => Clock.ElapsedMilliseconds);
        Stats = new PlaybackStats(Client);
        // 歌詞の YouTube Music の時刻付き（歌詞のタブの ID だけを送る）と LRCLIB（曲名・アーティスト名・アルバム名・長さだけを送る）へは、
        // 認証情報を持たない別の HttpClient で送る（ADR-0003）
        var version = typeof(AppServices).Assembly.GetName().Version?.ToString(3) ?? "0.1.0";
        Lyrics = new LyricsService(
            Music,
            new LrclibClient(InnerTubeClient.CreateHttpClient(), $"wave-windows/{version}"),
            new YouTubeTimedLyricsClient(InnerTubeClient.CreateHttpClient(), Client.Hl, Client.Gl));
        LyricsSearch = new LyricsSearch(Music, Lyrics);
        FeedHttp = PodcastFeedClient.CreateHttpClient();
        var region = System.Globalization.RegionInfo.CurrentRegion.TwoLetterISORegionName;
        Feeds = new PodcastFeedClient(FeedHttp, region.Length == 2 && region != "IV" ? region : "JP", $"wave/{version}");
        FeedLibrary = FeedStore.Create();
        Credentials = new CredentialStore();
        Account = new AccountState(ui);
        Library = new LibraryState();
        Player = new PlayerService(ui);
        Downloads = new Downloads(ui);
        Listens = new ListenStore();
        _ = ListenHistorySync.LoopAsync();
        Account.Restore();
        // 前回のキューを、再生を始めずに戻す（同じログインのときだけ）
        Player.RestoreSavedQueue();
        Connect = new global::Wave.App.Services.Connect.ConnectService(ui, Player, Settings.RelayV2Url, Settings.RelayV2Host);
        Releases = new Releases(ui);
        Releases.Start();
        Downloads.Start();
        Discord = new DiscordStatus(ui);
        Transfer = new SpotifyTransfer(ui);
        Transfer.Restore();
        StartLocalApi(ui);
    }

    private static void StartLocalApi(DispatcherQueue ui)
    {
        LocalApi = Wave.Core.LocalApi.LocalApiServer.Start(new LocalApiBackend(ui), log: AppPaths.Log);
        if (LocalApi is null) return;
        try
        {
            Wave.Core.LocalApi.LocalApiFile.Write(AppPaths.Data, new(LocalApi.Url, LocalApi.Token, Environment.ProcessId, Environment.ProcessPath));
            AppPaths.Log("local-api started");
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            AppPaths.Log($"local-api file failed type={e.GetType().Name}");
        }
    }

    /// <summary>窓を閉じるとき: 口を止め、置き場のファイルから場所とトークンを消す（wave の場所は残す）。</summary>
    public static void StopLocalApi()
    {
        if (LocalApi is null) return;
        LocalApi.Dispose();
        LocalApi = null;
        Wave.Core.LocalApi.LocalApiFile.Clear(AppPaths.Data, Environment.ProcessPath);
    }
}
