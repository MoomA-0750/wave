using Wave.Core.Connect;
using Wave.Core.Stats;

namespace Wave.Core.Tests.Connect;

/// <summary>聴取ログの同期（ADR-0018）を、偽の中継・ConnectClient・本物の ListenDb でつないで確かめる。</summary>
public sealed class StatsSyncSimulationTests : IDisposable
{
    private long now = 1_760_000_000_000L; // 2025-10
    private readonly FakeRelay relay;
    private readonly SimDevice a;
    private readonly SimDevice b;
    private readonly string dir = Path.Combine(Path.GetTempPath(), "wave-stats-" + Guid.NewGuid().ToString("N"));
    private readonly ListenDb dbA;
    private readonly ListenDb dbB;

    public StatsSyncSimulationTests()
    {
        Directory.CreateDirectory(dir);
        relay = new FakeRelay(() => now);
        a = new SimDevice("A", () => relay, () => now);
        b = new SimDevice("B", () => relay, () => now);
        dbA = new ListenDb(Path.Combine(dir, "a.db"));
        dbB = new ListenDb(Path.Combine(dir, "b.db"));
        a.Client.AttachStats(dbA, () => true);
        b.Client.AttachStats(dbB, () => true);
    }

    public void Dispose()
    {
        dbA.Dispose();
        dbB.Dispose();
        Microsoft.Data.Sqlite.SqliteConnection.ClearAllPools();
        try { Directory.Delete(dir, true); } catch (IOException) { }
    }

    private void SetUp()
    {
        a.Client.BeginCreateHousehold();
        a.Connect();
        relay.Run();
        Assert.True(relay.FromClient(a.DeviceId, new RelayV2.HouseholdCreate { Genesis = MemberChain.Genesis(a.Keys, a.MemberKeys) }));
        relay.Run();
        var responder = new Pairing.Responder(a.Keys, "A", "account-1", () => now, ConnectJson.Encode(a.Client.CurrentJoinInfo()!));
        var initiator = new Pairing.Initiator(Pairing.DecodeOffer(Pairing.EncodeOffer(responder.Offer))!, b.Keys, b.Name, "account-1", ConnectJson.Encode(b.MemberKeys));
        var confirmed = initiator.OnConfirm(responder.OnHello(initiator.Hello()).GetOrThrow()).GetOrThrow();
        var onA = responder.OnCodeEntered(confirmed.Code).GetOrThrow();
        Assert.True(relay.FromClient(a.DeviceId, new RelayV2.ChainAppend { Record = MemberChain.Add(a.Keys, a.Client.VerifiedChain()!, ConnectJson.Decode<MemberKeys>(onA.PeerExtension!)!) }));
        relay.Run();
        b.Client.ExpectJoin(ConnectJson.Decode<ConnectClient.JoinInfo>(confirmed.Pair.PeerExtension!)!, a.DeviceId);
        b.Connect();
        relay.Run();
        Assert.Contains(b.Events, e => e is ClientEvent.Joined);
    }

    private static ListenEntry Entry(string id, string device, long at, string title = "曲") =>
        new(id, device, "vid-" + id, title, "アーティスト", "アルバム", 200, at, 120, ListenStats.SourceYouTubeMusic);

    /// <summary>まとめ書きの待ちを過ぎて、書く。</summary>
    private void Sync(SimDevice device)
    {
        now += StatsSync.DebounceMs + 1_000;
        device.Client.Stats!.Tick();
        relay.Run();
    }

    [Fact]
    public void RecordsReachTheOtherDeviceAndDeletionsFollow()
    {
        SetUp();
        dbA.AddMany([Entry("a1", "devA", now), Entry("a2", "devA", now + 1)]);
        a.Client.Stats!.NotifyChanged();
        Sync(a);
        Assert.Equal(["a1", "a2"], dbB.Entries.Select(e => e.Id).Order().ToArray());
        // 手元で消した行は、ほかの端末からも消える（塊ごと置き換える）
        dbA.Remove(["a1"]);
        a.Client.Stats!.NotifyChanged();
        Sync(a);
        Assert.Equal(["a2"], dbB.Entries.Select(e => e.Id).ToArray());
        // 全消去: 空の塊で書く
        dbA.Clear();
        a.Client.Stats!.NotifyChanged();
        Sync(a);
        Assert.Empty(dbB.Entries);
    }

    /// <summary>アプリを閉じる前の Flush: まとめ書きの待ちを待たずに書き、受け側は RemoteChanged で統計の画面へ知らせられる。</summary>
    [Fact]
    public void FlushBeforeExitWritesWithoutWaitingAndNotifiesTheOtherDevice()
    {
        SetUp();
        var remoteChanges = 0;
        b.Client.Stats!.RemoteChanged += () => remoteChanges++;
        dbA.Add(Entry("a1", "devA", now));
        a.Client.Stats!.NotifyChanged();
        relay.Run();
        Assert.Empty(dbB.Entries);
        a.Client.Stats!.Flush();
        relay.Run();
        Assert.Equal(["a1"], dbB.Entries.Select(e => e.Id).ToArray());
        Assert.True(remoteChanges > 0);
    }

    [Fact]
    public void AnOfflineDeviceCatchesUpAndSeesAnotherDevicesBlocksOnConnect()
    {
        SetUp();
        b.Disconnect();
        dbA.Add(Entry("a1", "devA", now));
        a.Client.Stats!.NotifyChanged();
        Sync(a);
        Assert.Empty(dbB.Entries);
        b.Connect();
        relay.Run();
        Assert.Equal(["a1"], dbB.Entries.Select(e => e.Id).ToArray());
    }

    [Fact]
    public void ALostLocalDbIsRestoredFromTheRelayBeforeWritingAgain()
    {
        SetUp();
        dbA.AddMany([Entry("a1", "devA", now), Entry("a2", "devA", now + 1)]);
        a.Client.Stats!.NotifyChanged();
        Sync(a);
        var version = relay.StatsVersion(a.DeviceId, ListenDb.MonthOf(now));
        // 端末のデータを失った（新しい空の DB）。中継の履歴を上書きしない
        a.Disconnect();
        using var fresh = new ListenDb(Path.Combine(dir, "a2.db"));
        a.Client.AttachStats(fresh, () => true);
        a.Connect();
        relay.Run();
        Assert.Equal(["a1", "a2"], fresh.OwnEntriesAll().Select(e => e.Id).ToArray());
        Assert.Equal(["a1", "a2"], dbB.Entries.Select(e => e.Id).ToArray());
        Assert.True(relay.StatsVersion(a.DeviceId, ListenDb.MonthOf(now)) >= version);
    }

    [Fact]
    public void ARateLimitedWriteIsRetriedAfterAWhile()
    {
        SetUp();
        relay.RateLimitNextStatsPut = true;
        dbA.Add(Entry("a1", "devA", now));
        a.Client.Stats!.NotifyChanged();
        Sync(a);
        Assert.Empty(dbB.Entries);
        Assert.Equal("rate_limited", a.Client.Stats!.LastProblem);
        now += 62_000;
        a.Client.Stats!.Tick();
        relay.Run();
        Assert.Equal(["a1"], dbB.Entries.Select(e => e.Id).ToArray());
    }

    [Fact]
    public void ABlockForAnotherMonthKeyOrWriterIsNotAdopted()
    {
        SetUp();
        dbA.Add(Entry("a1", "devA", now));
        a.Client.Stats!.NotifyChanged();
        Sync(a);
        // 中継が月を入れ替えて配っても、本文の month と合わないので取り込まない
        var real = relay.StatsBlocksFor(a.DeviceId).Single();
        var swapped = real with { Month = "1999-01" };
        b.Client.OnMessage(new RelayV2.Stats { Blocks = [swapped], Done = true });
        Assert.DoesNotContain(dbB.SyncRows(), r => r.BlockKey == "1999-01");
    }

    [Fact]
    public void LargeMonthsAreSplitIntoChunks()
    {
        var entries = Enumerable.Range(0, 4000).Select(i => Entry("id" + i, "devA", now + i, new string('あ', 200))).ToList();
        var chunks = StatsSync.Chunk(entries);
        Assert.True(chunks.Count > 1);
        Assert.Equal(entries.Count, chunks.Sum(c => c.Count));
        foreach (var chunk in chunks)
            Assert.True(ConnectJson.EncodeToUtf8(new StatsBody { Month = "2025-10.1", Entries = chunk }).Length < DocSealer.MaxPlaintext);
    }
}
