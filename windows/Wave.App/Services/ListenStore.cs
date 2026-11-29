using System.Text.Json;
using Wave.Core.Stats;

namespace Wave.App.Services;

/// <summary>
/// この端末の聴取ログ（ADR-0018 の 4）。端末の中に先に保存する。保存先は %LOCALAPPDATA%\wave\listens.json。
/// 中継への同期（stats_*）は次の段階。記録の入切は設定の `RecordListens`（既定は入）。
/// </summary>
public sealed class ListenStore
{
    private const int Limit = 300_000;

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
        // 取り込み済みの Spotify の端末名のゆれ（OS / osx / ios など）をそろえる
        var changed = false;
        for (var i = 0; i < data.Entries.Count; i++)
        {
            var fixedId = SpotifyHistoryImport.NormalizeDevice(data.Entries[i].DeviceId);
            if (fixedId == data.Entries[i].DeviceId) continue;
            data.Entries[i] = data.Entries[i] with { DeviceId = fixedId };
            changed = true;
        }
        if (changed)
        {
            try { File.WriteAllText(path, JsonSerializer.Serialize(data)); }
            catch (IOException) { }
        }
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

    /// <summary>外から来た記録（YouTube の履歴など）を足す。同じ ID は足さない。足した件数を返す。</summary>
    public int Import(IReadOnlyList<ListenEntry> incoming)
    {
        string json;
        int added;
        lock (gate)
        {
            var known = data.Entries.Select(e => e.Id).ToHashSet();
            var fresh = incoming.Where(e => known.Add(e.Id)).ToList();
            if (fresh.Count == 0) return 0;
            data.Entries.AddRange(fresh);
            data.Entries.Sort((a, b) => a.PlayedAtMs.CompareTo(b.PlayedAtMs));
            if (data.Entries.Count > Limit) data.Entries.RemoveRange(0, data.Entries.Count - Limit);
            json = JsonSerializer.Serialize(data);
            added = fresh.Count;
        }
        try
        {
            lock (gate) File.WriteAllText(path, json);
        }
        catch (IOException)
        {
        }
        return added;
    }

    /// <summary>
    /// Spotify の履歴を足す。通常版（endTime が分まで）と拡張版（秒まで）は同じ再生を別の時刻の形で持つので、
    /// 同じ曲が 2 分以内にあれば同じ再生とみなす。重なったときは、新しい platform の付いた拡張版を残す。
    /// </summary>
    public int ImportSpotify(IReadOnlyList<ListenEntry> incoming)
    {
        const long Window = 120_000;
        lock (gate)
        {
            string K(ListenEntry e) => e.Title + "\u0001" + e.Artist;
            var byKey = new Dictionary<string, List<ListenEntry>>();
            foreach (var e in data.Entries.Where(e => e.Source == ListenStats.SourceSpotifyImport))
            {
                if (!byKey.TryGetValue(K(e), out var list)) byKey[K(e)] = list = [];
                list.Add(e);
            }
            var drop = new HashSet<string>();
            var fresh = new List<ListenEntry>();
            var known = data.Entries.Select(e => e.Id).ToHashSet();
            foreach (var e in incoming)
            {
                if (known.Contains(e.Id)) continue;
                var near = byKey.GetValueOrDefault(K(e))?.FirstOrDefault(x => Math.Abs(x.PlayedAtMs - e.PlayedAtMs) <= Window && !drop.Contains(x.Id));
                if (near is not null)
                {
                    // 既にある方が通常版で、これが拡張版なら入れ替える。それ以外は同じ再生なので足さない
                    if (near.DeviceId == "spotify:export" && e.DeviceId != "spotify:export") drop.Add(near.Id);
                    else continue;
                }
                fresh.Add(e);
            }
            if (drop.Count > 0) data.Entries.RemoveAll(e => drop.Contains(e.Id));
            return Import(fresh);
        }
    }

    /// <summary>条件に合う記録を消す（取り込みの作り直し用）。消した件数を返す。</summary>
    public int RemoveWhere(Func<ListenEntry, bool> match)
    {
        lock (gate)
        {
            var removed = data.Entries.RemoveAll(e => match(e));
            if (removed > 0)
            {
                try
                {
                    File.WriteAllText(path, JsonSerializer.Serialize(data));
                }
                catch (IOException)
                {
                }
            }
            return removed;
        }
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
