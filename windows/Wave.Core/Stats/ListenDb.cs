using Microsoft.Data.Sqlite;

namespace Wave.Core.Stats;

/// <summary>
/// この端末の聴取ログの保存（SQLite、ADR-0018）。記録の追加は 1 行の INSERT で、全体を書き直さない。
/// 自分が書いた記録（listens）と、ほかの端末の塊から来た記録（remote_listens。塊ごとに丸ごと置き換える）を分けて持つ。
/// 中継との同期の窓口（<see cref="IStatsStorage"/>）も兼ねる。
/// </summary>
public sealed class ListenDb : IStatsStorage, IDisposable
{
    private readonly object gate = new();
    private readonly SqliteConnection conn;
    private readonly HashSet<string> changedMonths = [];

    public string DeviceId { get; }

    public ListenDb(string path, string? legacyJson = null)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(path))!);
        conn = new SqliteConnection($"Data Source={path}");
        conn.Open();
        Exec("PRAGMA journal_mode=WAL");
        Exec("PRAGMA synchronous=FULL");
        Exec("CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL)");
        Exec(@"CREATE TABLE IF NOT EXISTS listens(
            id TEXT PRIMARY KEY, device_id TEXT NOT NULL, video_id TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT,
            duration INTEGER, played_at_ms INTEGER NOT NULL, listened_s INTEGER NOT NULL, source TEXT NOT NULL, month TEXT NOT NULL)");
        Exec("CREATE INDEX IF NOT EXISTS listens_month ON listens(month)");
        Exec(@"CREATE TABLE IF NOT EXISTS remote_listens(
            block_device TEXT NOT NULL, block_key TEXT NOT NULL,
            id TEXT NOT NULL, device_id TEXT NOT NULL, video_id TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT,
            duration INTEGER, played_at_ms INTEGER NOT NULL, listened_s INTEGER NOT NULL, source TEXT NOT NULL,
            PRIMARY KEY(block_device, block_key, id))");
        Exec(@"CREATE TABLE IF NOT EXISTS sync_state(
            block_device TEXT NOT NULL, block_key TEXT NOT NULL, version INTEGER NOT NULL, content_hash TEXT, store_id TEXT, members_hash TEXT,
            PRIMARY KEY(block_device, block_key))");
        // 「移行済み」の印（meta.ready）を最後に入れる。途中で落ちたら印が無いので、次の起動で作り直す
        if (Scalar("SELECT value FROM meta WHERE key='ready'") is null)
        {
            using var tx = conn.BeginTransaction();
            Exec("DELETE FROM listens");
            string? deviceId = null;
            if (legacyJson is not null && File.Exists(legacyJson))
            {
                // 壊れていれば例外で止める（空の DB を作って JSON を退けてしまわない）
                var legacy = System.Text.Json.JsonSerializer.Deserialize<LegacyFile>(File.ReadAllText(legacyJson), LegacyOptions)
                    ?? throw new InvalidDataException("listens.json");
                deviceId = legacy.DeviceId;
                foreach (var e in legacy.Entries) Insert(e);
            }
            deviceId = string.IsNullOrEmpty(deviceId) ? Guid.NewGuid().ToString("N") : deviceId;
            Exec("INSERT OR REPLACE INTO meta(key,value) VALUES('device_id', $v)", ("$v", deviceId));
            Exec("INSERT OR REPLACE INTO meta(key,value) VALUES('ready','1')");
            tx.Commit();
            if (legacyJson is not null && File.Exists(legacyJson)) File.Move(legacyJson, legacyJson + ".migrated", overwrite: true);
        }
        DeviceId = (string)Scalar("SELECT value FROM meta WHERE key='device_id'")!;
        // 取り込み済みの Spotify の端末名のゆれ（OS / osx / ios など）をそろえる（記録の ID は変えない）
        foreach (var (id, dev) in Query("SELECT id, device_id FROM listens WHERE source=$s", ("$s", ListenStats.SourceSpotifyImport), r => (r.GetString(0), r.GetString(1))))
        {
            var fixedId = SpotifyHistoryImport.NormalizeDevice(dev);
            if (fixedId != dev) Exec("UPDATE listens SET device_id=$d WHERE id=$i", ("$d", fixedId), ("$i", id));
        }
    }

    private sealed class LegacyFile
    {
        public string DeviceId { get; set; } = "";
        public List<ListenEntry> Entries { get; set; } = [];
    }

    private static readonly System.Text.Json.JsonSerializerOptions LegacyOptions = new() { PropertyNameCaseInsensitive = true };

    /// <summary>UTC の月（<c>YYYY-MM</c>）。</summary>
    public static string MonthOf(long playedAtMs) => DateTimeOffset.FromUnixTimeMilliseconds(playedAtMs).UtcDateTime.ToString("yyyy-MM");

    // --- 読む ---

    /// <summary>自分の記録とほかの端末の塊の記録（同じ ID は自分のものを残す）。古い順。</summary>
    public IReadOnlyList<ListenEntry> Entries
    {
        get
        {
            lock (gate)
            {
                return Query(@"SELECT id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source FROM (
                        SELECT id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source FROM listens
                        UNION ALL SELECT id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source FROM remote_listens
                        WHERE id NOT IN (SELECT id FROM listens)) GROUP BY id ORDER BY played_at_ms, id", null, ReadEntry);
            }
        }
    }

    public int OwnCount
    {
        get
        {
            lock (gate) return (int)(long)Scalar("SELECT COUNT(*) FROM listens")!;
        }
    }

    // --- 書く（自分の記録） ---

    /// <summary>1 回聴いた。同じ ID は足さない。足したか。</summary>
    public bool Add(ListenEntry entry)
    {
        lock (gate)
        {
            var added = Insert(entry);
            if (added) changedMonths.Add(MonthOf(entry.PlayedAtMs));
            return added;
        }
    }

    /// <summary>まとめて足す（取り込み）。足した件数。</summary>
    public int AddMany(IEnumerable<ListenEntry> entries)
    {
        lock (gate)
        {
            using var tx = conn.BeginTransaction();
            var added = 0;
            foreach (var e in entries)
            {
                if (!Insert(e)) continue;
                added++;
                changedMonths.Add(MonthOf(e.PlayedAtMs));
            }
            tx.Commit();
            return added;
        }
    }

    /// <summary>ID で消す。消した件数。</summary>
    public int Remove(IEnumerable<string> ids)
    {
        lock (gate)
        {
            using var tx = conn.BeginTransaction();
            var removed = 0;
            foreach (var id in ids)
            {
                var month = Scalar("SELECT month FROM listens WHERE id=$i", ("$i", id)) as string;
                if (month is null) continue;
                Exec("DELETE FROM listens WHERE id=$i", ("$i", id));
                changedMonths.Add(month);
                removed++;
            }
            tx.Commit();
            return removed;
        }
    }

    /// <summary>自分の記録を全部消す（設定の「統計を全消去」）。同期は、書いてあった塊を空にして書く。</summary>
    public void Clear()
    {
        lock (gate)
        {
            foreach (var m in Query("SELECT DISTINCT month FROM listens", null, r => r.GetString(0))) changedMonths.Add(m);
            Exec("DELETE FROM listens");
        }
    }

    /// <summary>自分の記録のうち、条件に合うものを返す（取り込みの重なり判定用）。</summary>
    public IReadOnlyList<ListenEntry> OwnWhereSource(string source)
    {
        lock (gate)
        {
            return Query("SELECT id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source FROM listens WHERE source=$s", ("$s", source), ReadEntry);
        }
    }

    public IReadOnlyList<ListenEntry> OwnEntriesAll()
    {
        lock (gate)
        {
            return Query("SELECT id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source FROM listens ORDER BY played_at_ms, id", null, ReadEntry);
        }
    }

    // --- IStatsStorage ---

    public IReadOnlyCollection<string> TakeChangedMonths()
    {
        lock (gate)
        {
            var taken = changedMonths.ToList();
            changedMonths.Clear();
            return taken;
        }
    }

    public void MarkAllChanged()
    {
        lock (gate)
        {
            foreach (var m in Query("SELECT DISTINCT month FROM listens", null, r => r.GetString(0))) changedMonths.Add(m);
        }
    }

    public IReadOnlyList<string> OwnMonths()
    {
        lock (gate) return Query("SELECT DISTINCT month FROM listens ORDER BY month", null, r => r.GetString(0));
    }

    public IReadOnlyList<ListenEntry> OwnEntries(string month)
    {
        lock (gate)
        {
            return Query("SELECT id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source FROM listens WHERE month=$m ORDER BY played_at_ms, id", ("$m", month), ReadEntry);
        }
    }

    public IReadOnlyList<SyncRow> SyncRows()
    {
        lock (gate)
        {
            return Query("SELECT block_device, block_key, version, content_hash, store_id, members_hash FROM sync_state", null,
                r => new SyncRow(r.GetString(0), r.GetString(1), r.GetInt64(2), r.IsDBNull(3) ? null : r.GetString(3), r.IsDBNull(4) ? null : r.GetString(4), r.IsDBNull(5) ? null : r.GetString(5)));
        }
    }

    public void SetSync(SyncRow row)
    {
        lock (gate)
        {
            Exec("INSERT OR REPLACE INTO sync_state(block_device, block_key, version, content_hash, store_id, members_hash) VALUES($d,$k,$v,$h,$s,$m)",
                ("$d", row.BlockDevice), ("$k", row.BlockKey), ("$v", row.Version), ("$h", row.ContentHash), ("$s", row.StoreId), ("$m", row.MembersHash));
        }
    }

    public void ForgetSync()
    {
        lock (gate) Exec("DELETE FROM sync_state");
    }

    /// <summary>ほかの端末の塊を丸ごと置き換える（消した・入れ替えた行も伝わる）。</summary>
    public void ReplaceRemote(string blockDevice, string blockKey, IReadOnlyList<ListenEntry> entries)
    {
        lock (gate)
        {
            using var tx = conn.BeginTransaction();
            Exec("DELETE FROM remote_listens WHERE block_device=$d AND block_key=$k", ("$d", blockDevice), ("$k", blockKey));
            foreach (var e in entries)
            {
                Exec(@"INSERT OR IGNORE INTO remote_listens(block_device, block_key, id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source)
                    VALUES($bd,$bk,$id,$dev,$vid,$t,$a,$al,$du,$p,$l,$s)",
                    ("$bd", blockDevice), ("$bk", blockKey), ("$id", e.Id), ("$dev", e.DeviceId), ("$vid", e.VideoId), ("$t", e.Title), ("$a", e.Artist),
                    ("$al", e.Album), ("$du", e.DurationSeconds), ("$p", e.PlayedAtMs), ("$l", e.ListenedSeconds), ("$s", e.Source));
            }
            tx.Commit();
        }
    }

    /// <summary>中継にあった自分の塊の記録を、まだ手元に無いものだけ足す（端末のデータを失った後の復元）。足した件数。</summary>
    public int MergeOwn(IReadOnlyList<ListenEntry> entries)
    {
        lock (gate)
        {
            using var tx = conn.BeginTransaction();
            var added = 0;
            foreach (var e in entries) if (Insert(e)) added++;
            tx.Commit();
            return added; // 中継から来たものなので、変更の印は付けない（内容が変わらなければ書き直さない）
        }
    }

    // --- 下請け ---

    private bool Insert(ListenEntry e) =>
        Exec(@"INSERT OR IGNORE INTO listens(id, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source, month)
            VALUES($id,$dev,$vid,$t,$a,$al,$du,$p,$l,$s,$m)",
            ("$id", e.Id), ("$dev", e.DeviceId), ("$vid", e.VideoId), ("$t", e.Title), ("$a", e.Artist), ("$al", e.Album), ("$du", e.DurationSeconds),
            ("$p", e.PlayedAtMs), ("$l", e.ListenedSeconds), ("$s", e.Source), ("$m", MonthOf(e.PlayedAtMs))) > 0;

    private static ListenEntry ReadEntry(SqliteDataReader r) =>
        new(r.GetString(0), r.GetString(1), r.GetString(2), r.GetString(3), r.GetString(4), r.IsDBNull(5) ? null : r.GetString(5),
            r.IsDBNull(6) ? null : (int)r.GetInt64(6), r.GetInt64(7), (int)r.GetInt64(8), r.GetString(9));

    private int Exec(string sql, params (string Name, object? Value)[] args)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = sql;
        foreach (var (name, value) in args) cmd.Parameters.AddWithValue(name, value ?? DBNull.Value);
        return cmd.ExecuteNonQuery();
    }

    private object? Scalar(string sql, params (string Name, object? Value)[] args)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = sql;
        foreach (var (name, value) in args) cmd.Parameters.AddWithValue(name, value ?? DBNull.Value);
        var result = cmd.ExecuteScalar();
        return result is DBNull ? null : result;
    }

    private List<T> Query<T>(string sql, (string Name, object? Value)? arg, Func<SqliteDataReader, T> read)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = sql;
        if (arg is { } a) cmd.Parameters.AddWithValue(a.Name, a.Value ?? DBNull.Value);
        using var reader = cmd.ExecuteReader();
        var list = new List<T>();
        while (reader.Read()) list.Add(read(reader));
        return list;
    }

    public void Dispose() => conn.Dispose();
}

/// <summary>同期の記録 1 行。BlockDevice は塊を書いた端末（Connect の端末 ID）、BlockKey は <c>YYYY-MM[.N]</c>。</summary>
public sealed record SyncRow(string BlockDevice, string BlockKey, long Version, string? ContentHash, string? StoreId, string? MembersHash);

/// <summary>StatsSync が使う保存の窓口（ListenDb が実装する。試験では別の実装でもよい）。</summary>
public interface IStatsStorage
{
    string DeviceId { get; }
    IReadOnlyCollection<string> TakeChangedMonths();
    void MarkAllChanged();
    IReadOnlyList<string> OwnMonths();
    IReadOnlyList<ListenEntry> OwnEntries(string month);
    IReadOnlyList<SyncRow> SyncRows();
    void SetSync(SyncRow row);
    void ForgetSync();
    void ReplaceRemote(string blockDevice, string blockKey, IReadOnlyList<ListenEntry> entries);
    int MergeOwn(IReadOnlyList<ListenEntry> entries);
}
