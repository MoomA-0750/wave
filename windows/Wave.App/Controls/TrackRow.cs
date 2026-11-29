using CommunityToolkit.Mvvm.ComponentModel;
using Microsoft.UI.Xaml.Controls;
using Wave.App.Services;
using Wave.Core.Music;

namespace Wave.App.Controls;

/// <summary>曲の一覧の1行（番号・画像・曲名・アーティスト・アルバム・長さ）。</summary>
public sealed partial class TrackRow : ObservableObject
{
    public TrackRow(int number, Song song, string? setVideoId = null)
    {
        Number = number;
        Song = song;
        SetVideoId = setVideoId;
        isLiked = AppServices.Library.IsLiked(song.VideoId);
        isDownloaded = AppServices.Downloads.IsDownloaded(song.VideoId);
        live.RemoveAll(r => !r.TryGetTarget(out _));
        live.Add(new WeakReference<TrackRow>(this));
    }

    public int Number { get; }
    public Song Song { get; }
    public string? SetVideoId { get; }
    public bool ShowAlbum { get; init; } = true;
    public bool ShowArtwork { get; init; } = true;
    /// <summary>この行のメニューを作る（ページごとに「このプレイリストから削除」などを足す）。</summary>
    public Func<TrackRow, MenuFlyout>? Menu { get; init; }
    /// <summary>行の下に添える引用（歌詞から探したときの、歌詞の合った行）。</summary>
    public string? Quote { get; init; }
    public bool HasQuote => Quote is not null;

    [ObservableProperty] private bool isCurrent;
    /// <summary>高く評価した曲（右に✓のバッジを出す。Android・Spotify と同じ）。</summary>
    [ObservableProperty] private bool isLiked;
    /// <summary>取り終えた曲（小さな印を出す。ADR-0016 の 16）。</summary>
    [ObservableProperty] private bool isDownloaded;

    /// <summary>作った行（評価が変わったら印を付け直す）。弱参照で持ち、ページが捨てた行は残さない。</summary>
    private static readonly List<WeakReference<TrackRow>> live = [];

    static TrackRow()
    {
        AppServices.Library.LikedIdsChanged += () =>
        {
            live.RemoveAll(r => !r.TryGetTarget(out _));
            foreach (var r in live)
                if (r.TryGetTarget(out var row)) row.IsLiked = AppServices.Library.IsLiked(row.Song.VideoId);
        };
        AppServices.Downloads.Changed += () =>
        {
            live.RemoveAll(r => !r.TryGetTarget(out _));
            foreach (var r in live)
                if (r.TryGetTarget(out var row)) row.IsDownloaded = AppServices.Downloads.IsDownloaded(row.Song.VideoId);
        };
    }

    /// <summary>アルバムの列の頭に添える短い文（統計の「3 回」「14:32」など）。</summary>
    public string Note { get; init; } = "";
    public string AlbumTitle => string.Join(" • ", new[] { Note, Song.Album?.Title }.Where(t => !string.IsNullOrEmpty(t)));

    public MenuFlyout BuildMenu() => Menu?.Invoke(this) ?? SongMenu.Build(Song);

    /// <summary>今の曲に合わせて印を付け直す。</summary>
    public static void MarkCurrent(IEnumerable<TrackRow> rows, string? videoId)
    {
        foreach (var row in rows) row.IsCurrent = row.Song.VideoId == videoId;
    }
}
