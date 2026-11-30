using Wave.Core.Stats;

namespace Wave.App.Services;

/// <summary>
/// この端末の聴取ログ（ADR-0018 の 4）。端末の中に先に保存する。保存先は %LOCALAPPDATA%\wave\listens.db（SQLite。追加は 1 行の INSERT）。
/// 以前の listens.json があれば、最初の起動で 1 回だけ移して .migrated に残す。壊れていれば .corrupt に退けて作り直す。
/// 中継への同期は <see cref="Db"/> を ConnectClient.AttachStats に渡す。記録の入切は設定の `RecordListens`（既定は入）。
/// </summary>
public sealed class ListenStore
{
    private readonly object gate = new();

    public ListenDb Db { get; }

    /// <summary>自分の記録が変わった（中継へ書く合図）。</summary>
    public event Action? Changed;

    public ListenStore()
    {
        var path = Path.Combine(AppPaths.Data, "listens.db");
        var json = Path.Combine(AppPaths.Data, "listens.json");
        try
        {
            Db = new ListenDb(path, json);
        }
        catch (Exception e) when (e is System.Text.Json.JsonException or InvalidDataException)
        {
            // 壊れた listens.json は、消さずに退けて空の記録から始める（気づけるよう記録に残す）
            File.Move(json, json + ".corrupt", overwrite: true);
            AppPaths.Log("listen store: listens.json is corrupt, moved aside");
            Db = new ListenDb(path, json);
        }
    }

    public string DeviceId => Db.DeviceId;

    public IReadOnlyList<ListenEntry> Entries => Db.Entries;

    /// <summary>1回聴いた（30秒か曲長の半分に達した）。</summary>
    public void Record(Wave.Core.Music.Song song, int listenedSeconds)
    {
        var now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        var entry = new ListenEntry(
            $"{Db.DeviceId}:{now}:{song.VideoId}", Db.DeviceId, song.VideoId, song.Title, song.ArtistsText, song.Album?.Title,
            song.DurationSeconds, now, Math.Max(0, listenedSeconds), ListenStats.SourceOf(song.VideoId));
        if (Db.Add(entry)) Changed?.Invoke();
    }

    /// <summary>外から来た記録（YouTube の履歴など）を足す。同じ ID は足さない。足した件数を返す。</summary>
    public int Import(IReadOnlyList<ListenEntry> incoming)
    {
        // 手元に同じ ID（自分の記録・ほかの端末から来たもの）があれば足さない
        var known = Db.Entries.Select(e => e.Id).ToHashSet();
        var added = Db.AddMany(incoming.Where(e => known.Add(e.Id)));
        if (added > 0) Changed?.Invoke();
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
            foreach (var e in Db.OwnWhereSource(ListenStats.SourceSpotifyImport))
            {
                if (!byKey.TryGetValue(K(e), out var list)) byKey[K(e)] = list = [];
                list.Add(e);
            }
            var drop = new HashSet<string>();
            var fresh = new List<ListenEntry>();
            var known = Db.Entries.Select(e => e.Id).ToHashSet();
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
            if (drop.Count > 0) Db.Remove(drop);
            return Import(fresh);
        }
    }

    /// <summary>条件に合う自分の記録を消す（取り込みの作り直し用）。消した件数を返す。</summary>
    public int RemoveWhere(Func<ListenEntry, bool> match)
    {
        var removed = Db.Remove(Db.OwnEntriesAll().Where(match).Select(e => e.Id).ToList());
        if (removed > 0) Changed?.Invoke();
        return removed;
    }

    /// <summary>端末の中の自分の記録を全部消す（設定の「統計を全消去」）。中継の自分の塊は、同期が空の塊で書き直す。</summary>
    public void Clear()
    {
        Db.Clear();
        Changed?.Invoke();
    }
}
