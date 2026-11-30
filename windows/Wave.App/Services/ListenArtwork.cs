using System.Text.Json;
using Wave.Core.Music;
using Wave.Core.Stats;

namespace Wave.App.Services;

/// <summary>
/// 統計の行に出すアートワークと、再生できる曲の解決。聴取ログには画像が入っていない（Spotify の取り込みは曲名とアーティストだけ）ので、
/// 画面に出す行だけを YouTube Music で検索して見つけ、結果を %LOCALAPPDATA%\wave\listen-art.json に覚える（同じ曲は二度検索しない）。
/// </summary>
public static class ListenArtwork
{
    private sealed record Cached(string? VideoId, string? Album, string? AlbumId, string? Thumb, int? Duration);

    private static readonly object Gate = new();
    private static readonly string Path_ = Path.Combine(AppPaths.Data, "listen-art.json");
    private static readonly SemaphoreSlim Limit = new(8);
    private static Dictionary<string, Cached> cache = Load();
    private static bool dirty;

    private static Dictionary<string, Cached> Load()
    {
        try
        {
            return File.Exists(Path_) ? JsonSerializer.Deserialize<Dictionary<string, Cached>>(File.ReadAllText(Path_)) ?? [] : [];
        }
        catch (Exception e) when (e is IOException or JsonException)
        {
            return [];
        }
    }

    private static string Key(string title, string artist) => title.Trim().ToLowerInvariant() + "\u0001" + artist.Trim().ToLowerInvariant();

    private static string Key(ListenEntry e) => Key(e.Title, e.Artist);

    private static bool Real(string videoId) => !videoId.StartsWith("spotify:", StringComparison.Ordinal) && !videoId.StartsWith("ext:", StringComparison.Ordinal);

    /// <summary>
    /// 検索せずに、今わかっている範囲で作った曲。覚えてあればアートワーク付き（Known）、無ければ記録の中身だけ。
    /// 画面はまずこれで行を出し、Known でないものは <see cref="SongAsync"/> で探してから差し替える。
    /// </summary>
    public static (Song Song, bool Known) Quick(ListenEntry e)
    {
        Cached? hit;
        lock (Gate) cache.TryGetValue(Key(e), out hit);
        return (Build(e, hit ?? new Cached(null, null, null, null, null)), hit is not null);
    }

    private static Song Build(ListenEntry e, Cached hit)
    {
        var id = hit.VideoId ?? e.VideoId;
        var album = e.Album ?? hit.Album;
        return new Song(id, e.Title, [new ArtistRef(e.Artist, null)], album is { Length: > 0 } ? new AlbumRef(album, hit.AlbumId) : null,
            e.DurationSeconds ?? hit.Duration, hit.Thumb ?? (Real(e.VideoId) ? $"https://i.ytimg.com/vi/{e.VideoId}/hqdefault.jpg" : null));
    }

    /// <summary>この記録の曲（アートワーク付き）。見つからなければ記録の中身だけの曲。</summary>
    public static async Task<Song> SongAsync(ListenEntry e, CancellationToken cancel = default)
    {
        Cached? hit;
        lock (Gate) cache.TryGetValue(Key(e), out hit);
        if (hit is null)
        {
            var found = await SearchAsync(e, cancel);
            hit = found ?? new Cached(null, null, null, null, null);
            if (found is not null)
                lock (Gate)
                {
                    cache[Key(e)] = found;
                    dirty = true;
                }
        }
        return Build(e, hit);
    }

    private static async Task<Cached?> SearchAsync(ListenEntry e, CancellationToken cancel)
    {
        await Limit.WaitAsync(cancel);
        try
        {
            var result = await AppServices.Music.SearchSongsAsync($"{e.Title} {e.Artist}", cancel: cancel);
            if (!result.IsOk) return null; // 通信の失敗は覚えない（次に開いたとき探し直す）
            var songs = result.Value!.Songs;
            var title = e.Title.Trim();
            var match = songs.FirstOrDefault(s => Real(e.VideoId) && s.VideoId == e.VideoId)
                        ?? songs.FirstOrDefault(s => string.Equals(s.Title.Trim(), title, StringComparison.OrdinalIgnoreCase) && s.ArtistsText.Contains(e.Artist.Split(',')[0].Trim(), StringComparison.OrdinalIgnoreCase))
                        ?? songs.FirstOrDefault(s => string.Equals(s.Title.Trim(), title, StringComparison.OrdinalIgnoreCase));
            return match is null ? new Cached(null, null, null, null, null) : new Cached(match.VideoId, match.Album?.Title, match.Album?.BrowseId, match.ThumbnailUrl, match.DurationSeconds);
        }
        finally
        {
            Limit.Release();
        }
    }

    /// <summary>
    /// Spotify からの移行で突き合わせた結果（Spotify の曲 → YouTube Music の曲）を、統計の曲の解決に取り込む。
    /// 検索で探すより、移行で本人が確かめた・選んだ結果のほうが確かなので、同じ曲は上書きする。取り込んだ件数を返す。
    /// </summary>
    public static int AddMatches(Wave.Core.Transfer.TransferSession session)
    {
        var added = 0;
        lock (Gate)
        {
            foreach (var item in session.Items)
            {
                if (item.Kind != Wave.Core.Transfer.TransferKind.Track || item.Chosen is not { } chosen || item.Artists.Count == 0) continue;
                if (item.Imported) continue; // 他の出力から取り込んだだけで wave が確かめていない対応は、統計に使わない
                if (item.Status != Wave.Core.Transfer.MatchStatus.Matched && !item.Manual && !item.AiPicked) continue; // 自信のない自動の候補は使わない（検索で探す）
                var value = new Cached(chosen.Id, item.Album, null, chosen.ThumbnailUrl, chosen.DurationSeconds ?? (item.DurationMs is { } ms ? ms / 1000 : null));
                var key = Key(item.Title, item.Artists[0]);
                if (cache.TryGetValue(key, out var old) && old == value) continue;
                cache[key] = value;
                added++;
            }
            if (added > 0) dirty = true;
        }
        Save();
        return added;
    }

    /// <summary>本人が選んだ対応づけ（この曲名・アーティストは、この YouTube Music の曲）を覚える。検索の結果より優先する。</summary>
    public static void SetMatch(ListenEntry e, Song song)
    {
        lock (Gate)
        {
            cache[Key(e)] = new Cached(song.VideoId, song.Album?.Title, song.Album?.BrowseId, song.ThumbnailUrl, song.DurationSeconds);
            dirty = true;
        }
        Save();
    }

    /// <summary>覚えた結果をファイルに書く（画面の行を解決し終えたあとに呼ぶ）。</summary>
    public static void Save()
    {
        string json;
        lock (Gate)
        {
            if (!dirty) return;
            dirty = false;
            json = JsonSerializer.Serialize(cache);
        }
        try
        {
            File.WriteAllText(Path_, json);
        }
        catch (IOException)
        {
        }
    }
}
