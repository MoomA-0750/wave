using Wave.Core.Stats;

namespace Wave.Core.Connect;

/// <summary>塊の本文（暗号化する側）。Month は塊のキー（<c>YYYY-MM[.N]</c>）と同じでなければ取り込まない。</summary>
public sealed record StatsBody
{
    public int V { get; init; } = 1;
    public required string Month { get; init; }
    public required IReadOnlyList<ListenEntry> Entries { get; init; }
}

/// <summary>
/// 聴取ログを、中継のグループの端末の間で合わせる（ADR-0018、設計は docs/relay-sqlite-stats-design.md）。
/// 自分の記録を月ごとの塊にして、自分の塊にだけ版の CAS で書く。ほかの端末の塊は、開いて塊ごと置き換える。
/// 書き込みは 1 本ずつ。呼ぶ側は ConnectClient と同じ 1 本の流れから呼ぶ。
/// </summary>
public sealed class StatsSync(
    IDeviceSigner signer,
    IKxOpener opener,
    Func<RelayV2, bool> send,
    Func<VerifiedChain?> chain,
    Func<string?> storeId,
    Func<long> epochMs,
    Func<string> newId,
    IStatsStorage storage,
    Func<bool> enabled)
{
    /// <summary>1 つの塊の本文の目安の大きさ（バイト）。超える月は <c>YYYY-MM.N</c> に分ける（平文の上限は 1MB）。</summary>
    public const int ChunkBytes = 500_000;

    /// <summary>記録してから書くまで待つ（まとめ書き）。</summary>
    public const long DebounceMs = 30_000;

    private readonly string me = signer.DeviceId;
    private readonly Dictionary<string, long> versions = [];
    private readonly HashSet<string> pendingMonths = [];
    private readonly Dictionary<string, (byte[] Plain, string Hash)> queue = [];
    private readonly HashSet<string> blocked = [];
    private readonly Dictionary<string, int> conflicts = [];
    private readonly List<StatsBlock> deferred = [];
    private bool synced;
    private bool fullScan;
    private string? inflight;
    private string? inflightKey;
    private string? inflightHash;
    private byte[]? inflightPlain;
    private long? dueAt;
    private long retryAt;

    /// <summary>ほかの端末の塊が手元に入った（統計の画面を更新する）。</summary>
    public event Action? RemoteChanged;

    /// <summary>直近に断られた・開けなかった理由（記録用。値は含めない）。</summary>
    public string? LastProblem { get; private set; }

    /// <summary>返事を待っている書き込みの requestId か。</summary>
    public bool OwnsRequest(string? requestId) => requestId is not null && requestId == inflight;

    public void OnConnected()
    {
        synced = false;
        inflight = null;
        if (!enabled() || storeId() is not { } sid) return;
        versions.Clear();
        var rows = storage.SyncRows();
        // 中継の保存が作り直された（storeId が違う）: 覚えていた版を捨てる（覚えた版のまま書くと食い違いが回り続ける）
        if (rows.Any(r => r.StoreId is not null && r.StoreId != sid))
        {
            storage.ForgetSync();
            rows = [];
        }
        foreach (var r in rows) versions[$"{r.BlockDevice}/{r.BlockKey}"] = r.Version;
        blocked.Clear();
        conflicts.Clear();
        queue.Clear();
        fullScan = true;
        send(new RelayV2.StatsGet { Have = new Dictionary<string, long>(versions) });
    }

    public void OnDisconnected()
    {
        synced = false;
        inflight = null;
    }

    /// <summary>一覧が新しくなった（端末の追加・取り外し）。開けずにいた塊を開き直し、自分の塊を包み直す。</summary>
    public void OnChainUpdated()
    {
        var waiting = deferred.ToList();
        deferred.Clear();
        foreach (var block in waiting) Adopt(block);
        fullScan = true;
        queue.Clear();
        Flush();
    }

    /// <summary>手元の記録が変わった。しばらくまとめてから書く。</summary>
    public void NotifyChanged() => dueAt = epochMs() + DebounceMs;

    /// <summary>時間待ちの処理（まとめ書き・断られた後の再開）。定期的に呼ぶ。</summary>
    public void Tick()
    {
        var now = epochMs();
        if (dueAt is { } due && now >= due)
        {
            dueAt = null;
            Flush();
        }
        else if (retryAt != 0 && now >= retryAt)
        {
            retryAt = 0;
            Flush();
        }
    }

    public void OnMessage(RelayV2 message)
    {
        switch (message)
        {
            case RelayV2.Stats stats:
                foreach (var block in stats.Blocks) Adopt(block);
                if (!synced && stats.Done)
                {
                    if (stats.More) send(new RelayV2.StatsGet { Have = new Dictionary<string, long>(versions) });
                    else
                    {
                        synced = true;
                        Flush();
                    }
                }
                break;
            case RelayV2.StatsOk ok:
                if (ok.RequestId != inflight || inflightKey is null) return;
                versions[$"{me}/{inflightKey}"] = ok.Version;
                storage.SetSync(new SyncRow(me, inflightKey, ok.Version, inflightHash, storeId(), MembersHash()));
                Clear();
                Flush();
                break;
            case RelayV2.StatsConflict conflict:
                if (conflict.RequestId != inflight || inflightKey is null) return;
                var key = inflightKey;
                var lostPlain = inflightPlain;
                var lostHash = inflightHash;
                Clear();
                conflicts[key] = conflicts.GetValueOrDefault(key) + 1;
                if (conflicts[key] > 3) blocked.Add(key);
                else if (conflict.Latest is { } latest)
                {
                    var known = versions.GetValueOrDefault($"{me}/{key}");
                    Adopt(latest);
                    // 中継の版が覚えていた版より古く取り込まれなかった: 中継の版に合わせ、書いていたものを積み直す
                    if (latest.Version <= known && lostPlain is not null && lostHash is not null)
                    {
                        versions[$"{me}/{key}"] = latest.Version;
                        queue[key] = (lostPlain, lostHash);
                    }
                }
                else
                {
                    // 中継がその塊を失った: 版を 0 に戻し、書いていたものを積み直す（次の変更を待たない）
                    versions[$"{me}/{key}"] = 0;
                    if (lostPlain is not null && lostHash is not null) queue[key] = (lostPlain, lostHash);
                }
                Flush();
                break;
            case RelayV2.Error error:
                if (error.RequestId != inflight || inflightKey is null) return;
                LastProblem = error.Code;
                // 回数の上限は待ってやり直す。それ以外（大きすぎる・容量・形）は、この接続では書き直さない
                if (error.Code == "rate_limited")
                {
                    retryAt = epochMs() + 61_000;
                    if (inflightPlain is not null && inflightHash is not null) queue[inflightKey] = (inflightPlain, inflightHash);
                }
                else blocked.Add(inflightKey);
                Clear();
                Flush();
                break;
        }
    }

    private void Clear()
    {
        inflight = null;
        inflightKey = null;
        inflightHash = null;
        inflightPlain = null;
    }

    private string MembersHash() => Hash(System.Text.Encoding.UTF8.GetBytes(string.Join(",", (chain()?.Members.Keys ?? (IEnumerable<string>)[]).OrderBy(k => k, StringComparer.Ordinal))));

    private static string Hash(byte[] bytes) => B64.Encode(WaveCrypto.Sha256(bytes));

    /// <summary>中継の塊を開いて取り込む。古い版・開けない・見出しや本文が合わないものは捨てる。</summary>
    private void Adopt(StatsBlock block)
    {
        var key = $"{block.DeviceId}/{block.Month}";
        if (versions.TryGetValue(key, out var known) && block.Version <= known) return;
        var current = chain();
        if (current is null)
        {
            deferred.Add(block);
            LastProblem = "no_chain";
            return;
        }
        DocOpen.Ok opened;
        switch (DocSealer.Open(block.Doc, current, opener))
        {
            case DocOpen.Ok ok:
                opened = ok;
                break;
            case DocOpen.NeedChain:
                deferred.Add(block);
                LastProblem = "need_chain";
                return;
            case DocOpen.Rejected rejected:
                LastProblem = rejected.Reason;
                return;
            default:
                LastProblem = "unreadable";
                return;
        }
        // 中継が付ける deviceId・month・version は署名されていないので、署名された見出しと本文で確かめる
        if (opened.Header.Kind != DocKind.Stats || opened.Header.WriterId != block.DeviceId || opened.Header.Version != block.Version)
        {
            LastProblem = "header";
            return;
        }
        if (ConnectJson.Decode<StatsBody>(opened.Plaintext) is not { V: 1 } body || body.Month != block.Month)
        {
            LastProblem = "body";
            return;
        }
        var entries = body.Entries.Where(e => !string.IsNullOrEmpty(e.Id)).ToList();
        var sid = storeId();
        versions[key] = block.Version;
        if (block.DeviceId == me)
        {
            // 自分の塊が中継にあった（端末のデータを失った後・別の書き手に追い越された）: 手元に無い記録を足してから、合わせて書き直す
            storage.MergeOwn(entries);
            storage.SetSync(new SyncRow(me, block.Month, block.Version, Hash(opened.Plaintext), sid, null));
            fullScan = true;
            queue.Clear();
        }
        else
        {
            storage.ReplaceRemote(block.DeviceId, block.Month, entries);
            storage.SetSync(new SyncRow(block.DeviceId, block.Month, block.Version, null, sid, null));
        }
        RemoteChanged?.Invoke();
    }

    private static string MonthOfKey(string key) => key.Contains('.') ? key[..key.IndexOf('.')] : key;

    private static string KeyOf(string month, int part) => part == 0 ? month : $"{month}.{part}";

    /// <summary>1 つの月の記録を、本文が大きくなりすぎない塊に分ける。</summary>
    public static IReadOnlyList<IReadOnlyList<ListenEntry>> Chunk(IReadOnlyList<ListenEntry> entries)
    {
        var chunks = new List<IReadOnlyList<ListenEntry>>();
        var current = new List<ListenEntry>();
        long bytes = 0;
        foreach (var e in entries)
        {
            var size = 160L + 3L * (e.Id.Length + e.VideoId.Length + e.Title.Length + e.Artist.Length + (e.Album?.Length ?? 0) + e.DeviceId.Length + e.Source.Length);
            if (current.Count > 0 && bytes + size > ChunkBytes)
            {
                chunks.Add(current);
                current = [];
                bytes = 0;
            }
            current.Add(e);
            bytes += size;
        }
        if (current.Count > 0) chunks.Add(current);
        return chunks;
    }

    /// <summary>書く必要のある塊（キー → 本文）を集める。</summary>
    private void Collect(VerifiedChain current)
    {
        foreach (var m in storage.TakeChangedMonths()) pendingMonths.Add(m);
        var rows = storage.SyncRows().Where(r => r.BlockDevice == me).ToDictionary(r => r.BlockKey);
        if (fullScan)
        {
            fullScan = false;
            foreach (var m in storage.OwnMonths()) pendingMonths.Add(m);
            foreach (var r in rows.Values) pendingMonths.Add(MonthOfKey(r.BlockKey));
        }
        if (pendingMonths.Count == 0) return;
        var members = MembersHash();
        foreach (var month in pendingMonths.ToList())
        {
            var chunks = Chunk(storage.OwnEntries(month));
            var live = new HashSet<string>();
            for (var part = 0; part < chunks.Count && part < 100; part++)
            {
                var key = KeyOf(month, part);
                live.Add(key);
                var plain = ConnectJson.EncodeToUtf8(new StatsBody { Month = key, Entries = chunks[part] });
                var hash = Hash(plain);
                if (rows.TryGetValue(key, out var row) && row.ContentHash == hash && row.MembersHash == members) continue;
                queue[key] = (plain, hash);
            }
            // 前は書いたが今は空になった塊（消した・入れ替えた）は、空の塊で書き直す（ほかの端末も消える）
            foreach (var (key, row) in rows)
            {
                if (MonthOfKey(key) != month || live.Contains(key)) continue;
                var plain = ConnectJson.EncodeToUtf8(new StatsBody { Month = key, Entries = [] });
                var hash = Hash(plain);
                if (row.ContentHash == hash && row.MembersHash == members) continue;
                queue[key] = (plain, hash);
            }
            pendingMonths.Remove(month);
        }
    }

    /// <summary>手元に中継より新しいものがあれば、次の 1 本を書く。</summary>
    public void Flush()
    {
        if (!enabled() || !synced || inflight is not null || storeId() is null) return;
        if (retryAt > epochMs()) return;
        var current = chain();
        if (current is null || !current.Members.ContainsKey(me)) return;
        Collect(current);
        foreach (var (key, item) in queue.Where(q => !blocked.Contains(q.Key)).OrderBy(q => q.Key, StringComparer.Ordinal).ToList())
        {
            var version = versions.GetValueOrDefault($"{me}/{key}");
            var requestId = newId();
            var doc = DocSealer.Seal(signer, current, DocKind.Stats, version + 1, null, epochMs(), item.Plain);
            if (!send(new RelayV2.StatsPut { RequestId = requestId, Month = key, ExpectVersion = version, Doc = doc })) return;
            inflight = requestId;
            inflightKey = key;
            inflightHash = item.Hash;
            inflightPlain = item.Plain;
            queue.Remove(key);
            return;
        }
    }
}
