using System.Text.Json;
using Wave.Core.Stats;

namespace Wave.App.Services;

/// <summary>
/// この端末の聴取ログ（ADR-0018 の 4）。端末の中に先に保存する。保存先は %LOCALAPPDATA%\wave\listens.json。
/// 中継への同期（stats_*）は次の段階。記録の入切は設定の `RecordListens`（既定は入）。
/// </summary>
public sealed class ListenStore
{
    private const int Limit = 50_000;

    private sealed class Persisted
    {
        public string DeviceId { get; set; } = "";
        public List<ListenEntry> Entries { get; set; } = [];
    }

    private readonly object gate = new();
    private readonly string path = Path.Combine(AppPaths.Data, "listens.json");
    private Persisted data;

    public ListenStore()
    {
        try
        {
            data = File.Exists(path) ? JsonSerializer.Deserialize<Persisted>(File.ReadAllText(path)) ?? new() : new();
        }
        catch (Exception e) when (e is IOException or JsonException)
        {
            data = new();
        }
        if (data.DeviceId.Length == 0) data.DeviceId = Guid.NewGuid().ToString("N");
    }

    public string DeviceId => data.DeviceId;

    public IReadOnlyList<ListenEntry> Entries
    {
        get
        {
            lock (gate) return data.Entries.ToList();
        }
    }

    /// <summary>1回聴いた（30秒か曲長の半分に達した）。</summary>
    public void Record(Wave.Core.Music.Song song, int listenedSeconds)
    {
        var now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        var entry = new ListenEntry(
            $"{data.DeviceId}:{now}:{song.VideoId}", data.DeviceId, song.VideoId, song.Title, song.ArtistsText, song.Album?.Title,
            song.DurationSeconds, now, Math.Max(0, listenedSeconds), ListenStats.SourceOf(song.VideoId));
        string json;
        lock (gate)
        {
            if (data.Entries.Any(e => e.Id == entry.Id)) return;
            data.Entries.Add(entry);
            if (data.Entries.Count > Limit) data.Entries.RemoveRange(0, data.Entries.Count - Limit);
            json = JsonSerializer.Serialize(data);
        }
        _ = Task.Run(() =>
        {
            try
            {
                lock (gate) File.WriteAllText(path, json);
            }
            catch (IOException)
            {
            }
        });
    }

    /// <summary>端末の中の聴取ログを全部消す（設定の「統計を全消去」）。</summary>
    public void Clear()
    {
        lock (gate)
        {
            data.Entries.Clear();
            try
            {
                File.WriteAllText(path, JsonSerializer.Serialize(data));
            }
            catch (IOException)
            {
            }
        }
    }
}
