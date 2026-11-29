using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Animation;
using Wave.App.Services;
using Wave.Core.Music;

namespace Wave.App;

/// <summary>プレイリスト・アルバムのページを開くときの値。</summary>
public sealed record CollectionRequest(bool IsAlbum, string Id, string? Title = null, string? ThumbnailUrl = null, string? Subtitle = null, ArtistFilter? Artist = null);

/// <summary>一覧をそのアーティストの曲だけに絞る（高く評価した曲をアーティストのページから開くとき）。</summary>
public sealed record ArtistFilter(string? BrowseId, string Name);

/// <summary>画面の移り変わり（中央の枠）。戻る・進むは枠の履歴を使う。</summary>
public static class Nav
{
    public static Frame Frame { get; set; } = null!;

    private static void Go(Type page, object? parameter = null) =>
        Frame.Navigate(page, parameter, new SlideNavigationTransitionInfo { Effect = SlideNavigationTransitionEffect.FromRight });

    public static void Home() => Go(typeof(Views.HomePage));

    public static void Search(string? query = null) => Go(typeof(Views.SearchPage), query);

    public static void Playlist(PlaylistSummary playlist) =>
        Go(typeof(Views.CollectionPage), new CollectionRequest(false, playlist.PlaylistId, playlist.Title, playlist.ThumbnailUrl, playlist.Subtitle));

    public static void LikedSongs() =>
        Go(typeof(Views.CollectionPage), new CollectionRequest(false, MusicRepository.LikedSongs, L.T("高く評価した曲", "Liked music"), AppServices.Library.LikedThumbnail));

    /// <summary>高く評価した曲のうち、そのアーティストのもの。</summary>
    public static void LikedSongsBy(string? browseId, string name) =>
        Go(typeof(Views.CollectionPage), new CollectionRequest(false, MusicRepository.LikedSongs, L.T("高く評価した曲", "Liked music"), AppServices.Library.LikedThumbnail, name, new ArtistFilter(browseId, name)));

    public static void Album(string browseId, AlbumSummary? summary = null) =>
        Go(typeof(Views.CollectionPage), new CollectionRequest(true, browseId, summary?.Title, summary?.ThumbnailUrl, summary?.Subtitle));

    public static void Artist(string browseId) => Go(typeof(Views.ArtistPage), browseId);

    /// <summary>ポッドキャストの番組のページ（MPSP…）。</summary>
    public static void Podcast(PodcastSummary podcast) => Go(typeof(Views.PodcastPage), podcast);

    /// <summary>曲の画面。</summary>
    public static void Song(Song song) => Go(typeof(Views.SongPage), song);

    /// <summary>
    /// 棚のカードを押したとき。曲も、アルバム・プレイリストと同じく先にページを開く（Android と同じ。押してすぐ再生しない。再生はカードの再生ボタン）。
    /// </summary>
    public static void OpenCard(HomeItem item)
    {
        // ライブ配信は曲の画面（アルバム・歌詞・クレジット）が無いので、押したら流す
        if (item is HomeItem.SongItem { Song.IsLive: true } live) AppServices.Player.PlaySong(live.Song);
        else if (item is HomeItem.SongItem s) Song(s.Song);
        else Open(item);
    }

    public static void Mood(MoodCategory mood) => Go(typeof(Views.MoodPage), mood);

    /// <summary>再生履歴は統計の画面に統合した（下の「再生履歴」）。</summary>
    public static void History() => Stats();

    /// <summary>ダウンロード（マイライブラリの「ダウンロード」。ADR-0016 の 14）。</summary>
    public static void Stats() => Go(typeof(Views.StatsPage));

    public static void Downloads() => Go(typeof(Views.DownloadsPage));

    public static void Settings() => Go(typeof(Views.SettingsPage));

    /// <summary>Spotify から移す（設定から開く）。</summary>
    public static void Transfer() => Go(typeof(Views.TransferPage));

    public static void Devices() => Go(typeof(Views.DevicesPage));

    public static void Lyrics() => Go(typeof(Views.LyricsPage));

    /// <summary>検索の候補・履歴などを選んだとき。曲は再生（Android の検索と同じ）、ほかはそのページへ。</summary>
    public static void Open(HomeItem item)
    {
        switch (item)
        {
            case HomeItem.SongItem s:
                AppServices.Player.PlaySong(s.Song);
                break;
            case HomeItem.AlbumItem a:
                Album(a.Album.BrowseId, a.Album);
                break;
            case HomeItem.PlaylistItem p:
                Playlist(p.Playlist);
                break;
            case HomeItem.ArtistItem a:
                Artist(a.Artist.BrowseId);
                break;
            case HomeItem.PodcastItem c:
                Podcast(c.Podcast);
                break;
        }
    }

    /// <summary>カードの再生ボタン。ページを開かずに再生する。</summary>
    public static async void Play(HomeItem item)
    {
        var player = AppServices.Player;
        switch (item)
        {
            case HomeItem.SongItem s:
                player.PlaySong(s.Song);
                break;
            case HomeItem.AlbumItem a:
                var album = await AppServices.Music.AlbumAsync(a.Album.BrowseId);
                if (album.IsOk) player.PlayList(album.Value!.Songs, 0, a.Album.BrowseId);
                else player.Message = L.T("アルバムを読み込めませんでした", "Couldn't load the album");
                break;
            case HomeItem.PlaylistItem p:
                // 最初のページが届いたら鳴らし始め、残りはあとから足す（読み終えるまでラジオへ切り替えない）
                var started = false;
                var full = await AppServices.Music.FullPlaylistAsync(p.Playlist.PlaylistId, page =>
                {
                    if (started || page.Songs.Count == 0) return;
                    started = true;
                    player.PlayList(page.Songs, 0, p.Playlist.PlaylistId, player.Shuffle ? true : null, moreComing: true);
                });
                if (!full.IsOk && !started) player.Message = L.T("プレイリストを読み込めませんでした", "Couldn't load the playlist");
                // 読めなかったときも、読み終えた印として空で渡す（そこからラジオへつなげる）
                else if (started && player.SourceId == p.Playlist.PlaylistId) player.AppendFrom(full.IsOk ? full.Value!.Songs : []);
                break;
            case HomeItem.ArtistItem r:
                var artist = await AppServices.Music.ArtistAsync(r.Artist.BrowseId);
                if (artist.IsOk && artist.Value!.TopSongs.Count > 0)
                {
                    var all = artist.Value.AllSongsPlaylistId is { } allId ? AppServices.Music.FullPlaylistAsync(allId) : null;
                    await Views.ArtistPage.PlayArtistAsync(player, r.Artist.BrowseId, artist.Value.TopSongs, 0, null, all);
                }
                else player.Message = L.T("アーティストの曲を読み込めませんでした", "Couldn't load the artist's songs");
                break;
            case HomeItem.PodcastItem c when Feed.FeedUrlOf(c.Podcast.BrowseId) is { } feedUrl:
                // RSS の番組（ADR-0012）: フィードの新しいエピソードから順に（プレイリストを出どころにしない）
                if (await AppServices.Feeds.ShowAsync(feedUrl) is FeedResult.Ok feed && feed.Show.ToPage(null, positions: AppServices.FeedLibrary.State.Positions.GetValueOrDefault) is { Episodes.Count: > 0 } feedPage)
                    player.PlayList(feedPage.Episodes.Select(x => x.Song).ToList(), 0, null);
                else player.Message = L.T("エピソードを読み込めませんでした", "Couldn't load the episodes");
                break;
            case HomeItem.PodcastItem c:
                // 番組の新しいエピソードから順に（番組のプレイリストを出どころにする。Android と同じ）
                var podcast = await AppServices.Music.PodcastAsync(c.Podcast.BrowseId);
                if (podcast.IsOk && podcast.Value!.Episodes.Count > 0) player.PlayList(podcast.Value.Episodes.Select(x => x.Song).ToList(), 0, podcast.Value.PlaylistId);
                else player.Message = L.T("エピソードを読み込めませんでした", "Couldn't load the episodes");
                break;
        }
    }
}
