using System.Collections.Concurrent;
using System.Diagnostics;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Microsoft.UI.Dispatching;
using Wave.Core.Connect;
using Wave.Core.Music;

namespace Wave.App.Services.Connect;

/// <summary>
/// 端末の連携（Connect v2）の Windows 側の調停役（Android の ConnectV2Manager と同じ役割）。
/// ConnectClient を1本の作業スレッドに閉じ込め、中継 v2・再生サービス・画面をつなぐ。再生サービスの操作は UI のスレッドで行う。
/// ログは種類と件数だけ（端末 ID・本文・アカウントの識別子は出さない）。
/// </summary>
public sealed class ConnectService
{
    public const string RemotePlaying = "remote_playing";
    public const string RelayUnreachable = "relay_unreachable";
    public const string NotMemberPlay = "not_member_play";
    public const string AccountUnverifiedPlay = "account_unverified_play";
    public const string HouseholdCreateUnsent = "household_create_unsent";

    private const int TickMs = 1_000;
    private const int CursorDebounceMs = 1_000;
    private const int QueueDebounceMs = 1_000;
    private const int SettleWaitMs = 10_000;
    private const int MaxLabelChars = 64;
    /// <summary>キューの doc の handoffId（Android の V2_SNAPSHOT_ID と同じ。中身の同じキューは同じ文字列になる）。</summary>
    private const string SnapshotId = "00000000-0000-4000-8000-000000000000";
    private static readonly byte[] StorageEntropy = Encoding.UTF8.GetBytes("xyz.mooma0750.wave/connect-v2/v1");

    private readonly DispatcherQueue ui;
    private readonly PlayerService player;
    private readonly string storagePath = Path.Combine(AppPaths.Data, "connect-v2.bin");
    private readonly string labelsPath = Path.Combine(AppPaths.Data, "connect-v2-labels.json");
    private readonly Stopwatch clock = Stopwatch.StartNew();
    private readonly BlockingCollection<Action> work = new();
    private readonly SoftwareDevice? keys;
    private ConnectClient? client;

    public RelayConnection? Relay { get; }

    /// <summary>中継の場所が設定されていて、端末の鍵が読めた。</summary>
    public bool Configured => Relay is not null;

    /// <summary>端末の鍵か保存が読めない（作り直すまで使わない）。</summary>
    public bool Unreadable { get; private set; }

    // 画面に出す値（作業スレッドで作り、UI のスレッドで読む。参照ごと置き換える）
    public ConnectInfo Info { get; private set; } = new();
    public IReadOnlyList<MemberView> Members { get; private set; } = [];
    public RemoteView? Remote { get; private set; }
    public PairingView PairingState { get; private set; } = PairingView.Idle;

    /// <summary>画面の値が変わった（UI のスレッドで呼ぶ）。</summary>
    public event Action? Changed;

    /// <summary>知らせ（UI のスレッドで呼ぶ）。</summary>
    public event Action<string>? Notice;

    /// <summary>画面が前面にあるか（UI のスレッドで呼ぶ）。裏でメディアキーを押したときに、ほかの端末の再生を黙って引き取らない（D-9）。</summary>
    public Func<bool> IsForeground { get; set; } = () => true;

    private Dictionary<string, string> labels = new();

    /// <summary>グループの端末の種類（端末が知らせてきたもの。表示の絵だけ）。</summary>
    /// <summary>グループの端末の種類（表示の絵だけ）。相手は中継につながったときにしか知らせないので、名前と同じくファイルに覚える。</summary>
    private Dictionary<string, string> kinds = new();
    private readonly string kindsPath = Path.Combine(AppPaths.Data, "connect-v2-kinds.json");

    private sealed record TagState(string HouseholdId, string Tag, long Generation);

    private volatile TagState? tagState;
    private int tagComputing;
    private long? seenGeneration;
    private long playIntent;
    private CancellationTokenSource? waitCancel;
    private (string ItemId, bool Playing, HandoffRepeat Repeat)? lastSignificant;
    private DispatcherQueueTimer? cursorTimer;
    private DispatcherQueueTimer? queueTimer;
    private volatile bool writer;

    // 加入
    private CancellationTokenSource? pairingCancel;
    private System.Threading.Channels.Channel<string>? codes;
    private Pairing.Established? pendingOnB;
    private readonly System.Threading.Channels.Channel<RelayV2.PairHello> pairHellos = System.Threading.Channels.Channel.CreateUnbounded<RelayV2.PairHello>();
    private TaskCompletionSource<RelayV2>? chainReply;
    private TaskCompletionSource<ClientEvent>? joinWaiter;

    public ConnectService(DispatcherQueue ui, PlayerService player, string? relayUrl, string? relayHost)
    {
        this.ui = ui;
        this.player = player;
        new Thread(() =>
        {
            foreach (var action in work.GetConsumingEnumerable())
            {
                try
                {
                    action();
                }
                catch (Exception e)
                {
                    AppPaths.Log($"connect-v2 failed type={e.GetType().Name}");
                }
            }
        }) { IsBackground = true, Name = "connect-v2" }.Start();
        if (string.IsNullOrWhiteSpace(relayUrl) || string.IsNullOrWhiteSpace(relayHost)) return;
        var (state, device) = DeviceKeys.LoadOrCreate();
        AppPaths.Log($"connect-v2 keys state={state}");
        if (state == DeviceKeys.LoadState.Created)
        {
            // 新しい鍵（端末 ID が変わる）: 前の取り出せる鍵のファイルと、その端末 ID で入っていたグループの記録は使えないので消す（加入し直す）
            DeviceKeys.DeleteLegacyFile(Path.Combine(AppPaths.Data, "connect-keys.bin"));
            try
            {
                if (File.Exists(storagePath)) File.Delete(storagePath);
            }
            catch (IOException)
            {
            }
        }
        if (device is null)
        {
            Unreadable = true;
            return;
        }
        keys = device;
        Relay = new RelayConnection(relayUrl, relayHost, device.IdentityPub, device.Sign, Deliver, () => Post(() => client?.OnDisconnected()));
        Relay.StatusChanged += _ => Post(RefreshInfo);
        Post(Load);
        // RSS の登録と聴いたところを、グループの端末の間で合わせる（ADR-0013）
        AppServices.FeedLibrary.Changed += _ => Post(OnFeedLibraryChanged);
        player.QueueChanged += OnQueueChanged;
        player.CursorChanged += OnCursorChanged;
        player.UserStartedPlayback += OnUserStartedPlayback;
        player.UserPaused += () => Interlocked.Increment(ref playIntent);
        player.PlayOnRemote = target =>
        {
            if (client is null || Relay.Status != RelayStatus.Connected) return false;
            // UI のスレッドで手元のキュー（音を出さずに用意したもの）を読んでから渡す
            var snapshot = Snapshot();
            var cursor = player.CurrentCursor() is { } c ? ToLocal(c) with { Playing = false } : null;
            if (snapshot is null || cursor is null) return false;
            Post(() =>
            {
                if (client is not { } engine) return;
                engine.SetLocalQueue(snapshot);
                engine.SetLocalCursor(cursor);
                AppPaths.Log($"connect-v2 play on remote sent={engine.PlayOn(target)}");
            });
            return true;
        };
        player.SendRemoteControl = (action, positionMs) =>
        {
            if (client is null || Relay.Status != RelayStatus.Connected) return false;
            Post(() => AppPaths.Log($"connect-v2 control action={action} sent={client?.SendControl(action, positionMs)}"));
            return true;
        };
        player.SendRemoteVolume = percent =>
        {
            if (client is null || Relay.Status != RelayStatus.Connected) return false;
            Post(() => AppPaths.Log($"connect-v2 volume percent={percent} sent={client?.SendVolume(percent)}"));
            return true;
        };
        player.SendRemoteShuffle = on =>
        {
            if (client is null || Relay.Status != RelayStatus.Connected) return false;
            Post(() => AppPaths.Log($"connect-v2 shuffle on={on} sent={client?.SendShuffle(on)}"));
            return true;
        };
        player.SendRemoteRepeat = mode =>
        {
            if (client is null || Relay.Status != RelayStatus.Connected) return false;
            Post(() => AppPaths.Log($"connect-v2 repeat mode={mode} sent={client?.SendRepeat(RepeatOf(mode))}"));
            return true;
        };
        player.SendRemoteQueueAdd = (songs, next) =>
        {
            if (client is null || Relay.Status != RelayStatus.Connected) return false;
            var items = songs.Select(song => ItemOf(song, new QueueItemMeta(Guid.NewGuid().ToString(), QueueOrigin.UserAdded))).ToList();
            Post(() => AppPaths.Log($"connect-v2 queue add items={items.Count} next={next} sent={client?.SendQueueAdd(items, next)}"));
            return true;
        };
        player.SendRemoteQueueMove = (itemId, afterItemId) =>
        {
            if (client is null || Relay.Status != RelayStatus.Connected) return false;
            Post(() => AppPaths.Log($"connect-v2 queue move after={afterItemId is not null} sent={client?.SendQueueMove(itemId, afterItemId)}"));
            return true;
        };
        player.SendRemoteQueueRemove = itemIds =>
        {
            if (client is null || Relay.Status != RelayStatus.Connected) return false;
            var ids = itemIds.ToList();
            Post(() => AppPaths.Log($"connect-v2 queue remove items={ids.Count} sent={client?.SendQueueRemove(ids)}"));
            return true;
        };
        player.SendRemoteQueueClearFlow = currentItemId =>
        {
            if (client is null || Relay.Status != RelayStatus.Connected) return false;
            Post(() => AppPaths.Log($"connect-v2 queue clear-flow sent={client?.SendQueueClearFlow(currentItemId)}"));
            return true;
        };
        // 接続に関係なく回す（transfer の期限・アカウントタグの計算）
        _ = Task.Run(async () =>
        {
            while (true)
            {
                Post(() =>
                {
                    if (client is not { } engine) return;
                    CheckLoginGeneration(engine);
                    engine.Tick();
                    engine.Stats?.Tick();
                    RefreshInfo();
                    if (engine.HouseholdId is { } household) RefreshAccountTagIfNeeded(household);
                });
                await Task.Delay(TickMs);
            }
        });
        // PC は画面がある間ずっと中継につなぐ（グループに入っていなければ、中継は認証で断る）
        Relay.Acquire();
        // スリープから戻った・ネットにつながり直したら、つなぎ直しの待ちを捨てて、生きているかをすぐ確かめる（docs/decisions.md 2026-11-14）
        var relay = Relay;
        try
        {
            Microsoft.Windows.System.Power.PowerManager.SystemSuspendStatusChanged += (_, _) =>
            {
                if (Microsoft.Windows.System.Power.PowerManager.SystemSuspendStatus is Microsoft.Windows.System.Power.SystemSuspendStatus.AutoResume or Microsoft.Windows.System.Power.SystemSuspendStatus.ManualResume) relay.Wake();
            };
        }
        catch (Exception e) when (e is System.Runtime.InteropServices.COMException or InvalidOperationException or TypeInitializationException)
        {
            AppPaths.Log($"connect-v2 suspend notice unavailable type={e.GetType().Name}");
        }
        System.Net.NetworkInformation.NetworkChange.NetworkAddressChanged += (_, _) => relay.Wake();
        System.Net.NetworkInformation.NetworkChange.NetworkAvailabilityChanged += (_, e) =>
        {
            if (e.IsAvailable) relay.Wake();
        };
    }

    /// <summary>窓が前に出た（つながりを確かめ直す。ほかの端末の今の再生がすぐ映るように）。</summary>
    public void Wake() => Relay?.Wake();

    private void Post(Action action)
    {
        if (!work.IsAddingCompleted) work.Add(action);
    }

    private Task<T> OnEngine<T>(Func<T> func)
    {
        var done = new TaskCompletionSource<T>(TaskCreationOptions.RunContinuationsAsynchronously);
        Post(() =>
        {
            try
            {
                done.SetResult(func());
            }
            catch (Exception e)
            {
                done.SetException(e);
            }
        });
        return done.Task;
    }

    /// <summary>UI のスレッドで走らせて待つ（作業スレッドからだけ呼ぶ。UI のスレッドは作業スレッドを待たない）。</summary>
    private T OnUi<T>(Func<T> func)
    {
        var done = new TaskCompletionSource<T>(TaskCreationOptions.RunContinuationsAsynchronously);
        if (!ui.TryEnqueue(() =>
            {
                try
                {
                    done.SetResult(func());
                }
                catch (Exception e)
                {
                    done.SetException(e);
                }
            }))
            return default!;
        return done.Task.GetAwaiter().GetResult();
    }

    private void Deliver(string text)
    {
        if (RelayV2.Decode(text) is not { } message) return;
        switch (message)
        {
            case RelayV2.PairHello hello:
                pairHellos.Writer.TryWrite(hello);
                return;
            // 鎖の追記への返事（state_put への error は requestId が付くので除く）
            case RelayV2.ChainOk or RelayV2.ChainConflict or RelayV2.Error { RequestId: null }:
                chainReply?.TrySetResult(message);
                break;
        }
        Post(() => client?.OnMessage(message));
    }

    private bool Send(RelayV2 message) => Relay?.Send(RelayV2.Encode(message)) == true;

    // --- 保存 ---

    private void Load()
    {
        LoadLabels();
        ClientPersisted initial;
        if (!File.Exists(storagePath))
        {
            initial = new ClientPersisted();
        }
        else
        {
            try
            {
                var plain = ProtectedData.Unprotect(File.ReadAllBytes(storagePath), StorageEntropy, DataProtectionScope.CurrentUser);
                initial = ConnectJson.Decode<ClientPersisted>(plain) ?? throw new CryptographicException("unreadable");
            }
            catch (Exception e) when (e is CryptographicException or IOException or UnauthorizedAccessException or JsonException)
            {
                Unreadable = true;
                RefreshInfo();
                return;
            }
        }
        client = new ConnectClient(keys!, keys!, Role.Player, Send, new Effects(this), () => clock.ElapsedMilliseconds, () => DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(), () => Guid.NewGuid().ToString(), initial);
        seenGeneration = AppServices.Client.Generation;
        // 聴取ログの同期（ADR-0018）。記録が変わったら、まとめ書きの合図を出す
        client.AttachStats(AppServices.Listens.Db, () => AppServices.Settings.RecordListens && AppServices.Settings.SyncListens);
        AppServices.Listens.Changed -= OnListensChanged;
        AppServices.Listens.Changed += OnListensChanged;
        if (client.Stats is { } stats) stats.RemoteChanged += () => StatsRemoteChanged?.Invoke();
        // 新しい ConnectClient は手元のライブラリを知らないので、今のものを渡す（つながって中継の版を知ってから書く）
        PublishLibrary(AppServices.FeedLibrary.State);
        RefreshInfo();
    }

    // --- ライブラリの同期（ADR-0013。Android の AppContainer の init と同じ間引き） ---

    /// <summary>聴いたところだけの変化は、この間隔に1回まで書く（再生中は15秒ごとに変わる）。</summary>
    private const long LibraryPositionsEveryMs = 30_000;

    private FeedLibraryState? librarySent;
    private long librarySentAtMs;

    /// <summary>後で書く予定の番号（新しい変化が来たら、前の予定は取り消す）。</summary>
    private long libraryPending;

    /// <summary>登録・外した印の変化はすぐ、聴いたところだけの変化は30秒に1回まで書く（作業スレッドで呼ぶ）。</summary>
    private void OnListensChanged() => Post(() => client?.Stats?.NotifyChanged());

    /// <summary>ほかの端末の聴取ログの塊が手元に入った（作業スレッドで呼ばれる。統計ページが読み直す）。</summary>
    public event Action? StatsRemoteChanged;

    /// <summary>アプリを閉じる前に、聴取ログのまとめ書きを待たずに書く。送りきるまで少し（最大 1.5 秒）待つ。</summary>
    public void FlushStatsForExit()
    {
        if (work.IsAddingCompleted) return;
        using var done = new ManualResetEventSlim();
        Post(() =>
        {
            try
            {
                client?.Stats?.Flush();
            }
            finally
            {
                done.Set();
            }
        });
        done.Wait(1_500);
    }

    private void OnFeedLibraryChanged()
    {
        var state = AppServices.FeedLibrary.State;
        var sent = librarySent;
        var subscriptionsChanged = sent is null || !sent.Subscriptions.SequenceEqual(state.Subscriptions) ||
            sent.Removed.Count != state.Removed.Count || sent.Removed.Any(r => !state.Removed.TryGetValue(r.Key, out var at) || at != r.Value);
        var now = clock.ElapsedMilliseconds;
        var pending = ++libraryPending;
        if (subscriptionsChanged || now - librarySentAtMs >= LibraryPositionsEveryMs)
        {
            PublishLibrary(state);
            return;
        }
        _ = Task.Delay(TimeSpan.FromMilliseconds(LibraryPositionsEveryMs - (now - librarySentAtMs))).ContinueWith(_ => Post(() =>
        {
            if (pending == libraryPending) PublishLibrary(AppServices.FeedLibrary.State);
        }));
    }

    private void PublishLibrary(FeedLibraryState state)
    {
        librarySent = state;
        librarySentAtMs = clock.ElapsedMilliseconds;
        client?.Library.Publish(state.ToBody());
    }

    private void Save(ClientPersisted state)
    {
        try
        {
            var temp = storagePath + ".tmp";
            File.WriteAllBytes(temp, ProtectedData.Protect(ConnectJson.EncodeToUtf8(state), StorageEntropy, DataProtectionScope.CurrentUser));
            File.Move(temp, storagePath, overwrite: true);
        }
        catch (Exception e) when (e is CryptographicException or IOException or UnauthorizedAccessException)
        {
            AppPaths.Log($"connect-v2 persist failed type={e.GetType().Name}");
        }
    }

    private void LoadLabels()
    {
        try
        {
            labels = File.Exists(labelsPath) ? JsonSerializer.Deserialize<Dictionary<string, string>>(File.ReadAllText(labelsPath)) ?? new() : new();
        }
        catch (Exception e) when (e is JsonException or IOException)
        {
            labels = new();
        }
        try
        {
            kinds = File.Exists(kindsPath) ? JsonSerializer.Deserialize<Dictionary<string, string>>(File.ReadAllText(kindsPath)) ?? new() : new();
        }
        catch (Exception e) when (e is JsonException or IOException)
        {
            kinds = new();
        }
    }

    private void RememberKind(string deviceId, string kind)
    {
        kinds[deviceId] = kind;
        try
        {
            File.WriteAllText(kindsPath + ".tmp", JsonSerializer.Serialize(kinds));
            File.Move(kindsPath + ".tmp", kindsPath, overwrite: true);
        }
        catch (IOException)
        {
        }
    }

    private void RememberLabel(string deviceId, string name) => Post(() =>
    {
        labels[deviceId] = name.Length > MaxLabelChars ? name[..MaxLabelChars] : name;
        try
        {
            File.WriteAllText(labelsPath + ".tmp", JsonSerializer.Serialize(labels));
            File.Move(labelsPath + ".tmp", labelsPath, overwrite: true);
        }
        catch (IOException)
        {
        }
        RefreshInfo();
    });

    private string LabelOf(string deviceId) =>
        deviceId == keys?.DeviceId ? L.T("この PC", "This PC")
        : labels.TryGetValue(deviceId, out var name) ? name
        : L.T($"端末 {deviceId[..Math.Min(6, deviceId.Length)]}", $"Device {deviceId[..Math.Min(6, deviceId.Length)]}");

    // --- 画面の値 ---

    private int profileSentForMembers = -1;
    private HashSet<string> profileSeenOnline = new();
    private RelayStatus lastRelayStatus = RelayStatus.Disconnected;

    /// <summary>中継につながったとき・グループの端末が増えたときに、この PC の名前をグループに知らせる（作業スレッドで）。</summary>
    private void MaybeSendProfile(ConnectClient? engine)
    {
        var status = Relay?.Status ?? RelayStatus.Disconnected;
        if (status != lastRelayStatus)
        {
            lastRelayStatus = status;
            if (status == RelayStatus.Connected) profileSentForMembers = -1;
        }
        if (engine?.HouseholdId is null || status != RelayStatus.Connected) return;
        var count = engine.Members.Count;
        // 知らせはその時つながっている端末にしか届かないので、ほかの端末が新しくつながってきたときにも知らせる
        var online = engine.Online;
        var newcomer = online.Any(id => id != keys?.DeviceId && !profileSeenOnline.Contains(id));
        profileSeenOnline = new HashSet<string>(online);
        if (count == profileSentForMembers && !newcomer) return;
        if (engine.SendProfile(DeviceName, "pc")) profileSentForMembers = count;
    }

    private void RefreshInfo()
    {
        var engine = client;
        MaybeSendProfile(engine);
        writer = engine?.IsWriter == true;
        var online = engine?.Online ?? new HashSet<string>();
        var active = engine?.ActiveDeviceId;
        var info = new ConnectInfo(
            Configured,
            engine is not null,
            Unreadable,
            engine?.HouseholdId is not null,
            engine?.IsWriter == true,
            engine?.HasRetreated == true,
            engine?.StoreResetPending == true,
            Relay?.Status ?? RelayStatus.Disconnected);
        var members = (engine?.Members ?? []).Select(m => new MemberView(m.DeviceId, LabelOf(m.DeviceId), m.DeviceId == keys?.DeviceId, m.Role == Role.Controller, online.Contains(m.DeviceId), m.DeviceId == active, kinds.TryGetValue(m.DeviceId, out var k) && k == "pc", k == "api")).ToList();
        RemoteView? remote = null;
        if (engine?.LatestCursorBody() is { } latest && latest.Writer != keys?.DeviceId)
        {
            var tag = tagState?.Tag;
            HandoffItem? item = null;
            if (engine.LatestQueueBody() is { } queue && engine.LatestQueueHash() == latest.Cursor.QueueRef && ConnectJson.Decode<HandoffSnapshot>(queue.Queue.Snapshot) is { } snapshot)
                item = snapshot.Items.FirstOrDefault(i => i.ItemId == latest.Cursor.CurrentItemId);
            remote = new RemoteView(latest.Writer, LabelOf(latest.Writer), item?.Title, item is null ? null : string.Join(", ", item.Artists.Select(a => a.Name)), item?.ThumbnailUrl, item?.DurationSeconds,
                latest.Cursor.Playing, latest.Cursor.PositionMs, tag is not null && latest.Cursor.AccountTag == tag, online.Contains(latest.Writer));
        }
        if (engine is not null) StageLatest(engine, play: false);
        var mirror = MirrorOf(engine, remote);
        ui.TryEnqueue(() =>
        {
            Info = info;
            Members = members;
            Remote = remote;
            player.ShowRemote(mirror);
            Changed?.Invoke();
        });
    }

    /// <summary>前に合わせたグループの最新の再生（同じ状態で置き直さない）。</summary>
    private string? stagedKey;

    /// <summary>
    /// エンジンのスレッドで: この端末が鳴らしていない間、手元のキューと位置を、グループで最後に鳴った端末の再生（同じアカウント）に合わせておく
    /// （Android の stageLatest と同じ）。play なら（本人が手元で再生を押した直後）、今の位置まで合わせて鳴らす（この後 claim する）。
    /// </summary>
    private void StageLatest(ConnectClient engine, bool play)
    {
        if (engine.IsWriter || tagState is not { } state) return;
        if (engine.RemoteNowPosition() is not { } now || now.Cursor.AccountTag != state.Tag) return;
        if (engine.LatestQueueBody() is not { } queue || engine.LatestQueueHash() != now.Cursor.QueueRef) return;
        // 鳴っている端末の位置は刻々と変わるので、曲が替わったとき・止まったときだけ合わせ直す（鳴らすときは必ず合わせる）
        var key = $"{now.Cursor.QueueRef}|{now.Cursor.CurrentItemId}|{(now.Cursor.Playing ? "playing" : (now.PositionMs / 1000).ToString())}";
        if (!play && key == stagedKey) return;
        if (DecodeQueue(queue.Queue.Snapshot) is not { } decoded || AtCursor(decoded, now.Cursor, now.PositionMs) is not { } adjusted) return;
        var export = ToExport(adjusted);
        var done = OnUi(() =>
        {
            if (AppServices.Client.Generation != state.Generation) return false;
            var local = player.CurrentCursor();
            // 同じキューの同じ曲で位置も近ければそのまま。止まっていれば位置だけ合わせる（鳴らし始めた直後は読み込み中なので、読み直す）
            if (local?.CurrentItemId == now.Cursor.CurrentItemId && Snapshot() == queue.Queue.Snapshot)
            {
                if (Math.Abs(local.PositionMs - adjusted.PositionMs) <= PositionToleranceMs) return true;
                if (!play)
                {
                    player.ConnectStagePosition(adjusted.PositionMs);
                    return true;
                }
            }
            return play
                ? player.ConnectAdopt(export, adjusted.PositionMs, RepeatOf(adjusted.Repeat), adjusted.ListenedMs, adjusted.HistorySent)
                : player.ConnectStage(export, adjusted.PositionMs, RepeatOf(adjusted.Repeat));
        });
        if (!done) return;
        stagedKey = key;
        AppPaths.Log($"connect-v2 staged latest play={play}");
    }

    /// <summary>合わせるとき、手元の位置がこれ以上ずれていればシークする。</summary>
    private const long PositionToleranceMs = 3_000;

    private string? mirroredSnapshot;
    private QueueExport? mirroredQueue;
    private string? mirroredKey;

    /// <summary>下のバーに映す、ほかの端末の再生（同じアカウントで、その端末が中継につながっているときだけ）。</summary>
    private RemoteSnapshot? MirrorOf(ConnectClient? engine, RemoteView? remote)
    {
        if (engine is null || engine.IsWriter || remote is not { AccountMatches: true, Online: true }) return null;
        if (engine.RemoteNowPosition() is not { } now || now.Writer != remote.DeviceId) return null;
        // キューは引き取りの後も前の端末が書いた doc を指すので、書き手ではなくカーソルの QueueRef で照らす
        if (engine.LatestQueueBody() is not { } queue || engine.LatestQueueHash() != now.Cursor.QueueRef) return null;
        if (!ReferenceEquals(queue.Queue.Snapshot, mirroredSnapshot))
        {
            mirroredSnapshot = queue.Queue.Snapshot;
            mirroredQueue = DecodeQueue(queue.Queue.Snapshot) is { } decoded ? ToExport(decoded) : null;
            mirroredKey = Guid.NewGuid().ToString();
        }
        if (mirroredQueue is not { } export || export.Items.All(i => i.Meta.ItemId != now.Cursor.CurrentItemId)) return null;
        var song = export.Items.First(i => i.Meta.ItemId == now.Cursor.CurrentItemId).Song;
        return new RemoteSnapshot(remote.DeviceId, remote.DeviceLabel, mirroredKey, export, now.Cursor.CurrentItemId, now.PositionMs, player.ClockMs, now.Cursor.Playing, RepeatOf(now.Cursor.Repeat), song.DurationSeconds, now.Version, now.Cursor.VolumePercent, song.IsLive, now.Cursor.Shuffle);
    }

    private void SetPairing(PairingView view) => ui.TryEnqueue(() =>
    {
        PairingState = view;
        Changed?.Invoke();
    });

    private void Notify(string text) => ui.TryEnqueue(() => Notice?.Invoke(text));

    // --- ConnectClient の外の作用 ---

    private sealed class Effects(ConnectService owner) : ConnectClient.IEffects
    {
        public ConnectClient.LocalCursor? Pause() => owner.OnUi(() =>
        {
            owner.player.ConnectPause();
            return owner.player.CurrentCursor() is { } cursor ? owner.ToLocal(cursor) : null;
        });

        public bool Adopt(string snapshot, CursorBody cursor, long positionMs)
        {
            var state = owner.tagState;
            if (state is null || cursor.AccountTag != state.Tag) return false;
            if (DecodeQueue(snapshot) is not { } decoded || AtCursor(decoded, cursor, positionMs) is not { } adjusted) return false;
            var export = ToExport(adjusted);
            return owner.OnUi(() =>
                AppServices.Client.Generation == state.Generation &&
                owner.player.ConnectAdopt(export, adjusted.PositionMs, RepeatOf(adjusted.Repeat), adjusted.ListenedMs, adjusted.HistorySent));
        }

        public void Event(ClientEvent clientEvent)
        {
            AppPaths.Log($"connect-v2 event={clientEvent.GetType().Name}" + (clientEvent is ClientEvent.ServerError error ? $" code={error.Code}" : ""));
            owner.OnEvent(clientEvent);
            owner.RefreshInfo();
        }

        public void Persist(ClientPersisted state)
        {
            owner.Save(state);
            owner.RefreshInfo();
        }

        public bool Control(ControlAction action, long? positionMs)
        {
            AppPaths.Log($"connect-v2 control received action={action}");
            if (action == ControlAction.Transfer)
            {
                Interlocked.Exchange(ref owner.remoteTransferRequestedAt, Environment.TickCount64);
                return true;
            }
            return owner.OnUi(() => owner.player.ApplyControl(action, positionMs));
        }

        public bool Volume(int volumePercent)
        {
            AppPaths.Log($"connect-v2 volume received percent={volumePercent}");
            return owner.OnUi(() => owner.player.ApplyVolume(volumePercent));
        }

        public bool Shuffle(bool on)
        {
            AppPaths.Log($"connect-v2 shuffle received on={on}");
            return owner.OnUi(() => owner.player.ApplyShuffle(on));
        }

        public bool Repeat(HandoffRepeat mode)
        {
            AppPaths.Log($"connect-v2 repeat received mode={mode}");
            return owner.OnUi(() => owner.player.ApplyRepeat(RepeatOf(mode)));
        }

        public bool QueueAdd(IReadOnlyList<HandoffItem> items, bool next, string? afterItemId)
        {
            var entries = items.Select(EntryOf).ToList();
            var added = owner.OnUi(() => owner.player.ApplyQueueAdd(entries, next, afterItemId));
            AppPaths.Log($"connect-v2 queue add received items={items.Count} next={next} added={added}");
            return added;
        }

        public bool QueueMove(string itemId, string? afterItemId)
        {
            var moved = owner.OnUi(() => owner.player.ApplyQueueMove(itemId, afterItemId));
            AppPaths.Log($"connect-v2 queue move received after={afterItemId is not null} moved={moved}");
            return moved;
        }

        public bool QueueRemove(IReadOnlyList<string> itemIds)
        {
            var removed = owner.OnUi(() => owner.player.ApplyQueueRemove(itemIds));
            AppPaths.Log($"connect-v2 queue remove received items={itemIds.Count} removed={removed}");
            return removed;
        }

        public bool QueueClearFlow(string currentItemId)
        {
            var cleared = owner.OnUi(() => owner.player.ApplyQueueClearFlow(currentItemId));
            AppPaths.Log($"connect-v2 queue clear-flow received cleared={cleared}");
            return cleared;
        }

        /// <summary>ほかの端末と合わせたライブラリが届いた。手元の登録と聴いたところに取り込む（変われば保存し、画面も変わる）。</summary>
        public void LibraryChanged(LibraryBody body)
        {
            AppPaths.Log($"connect-v2 library feeds={body.Feeds.Count} positions={body.Positions.Count}");
            AppServices.FeedLibrary.Apply(body);
        }

        public string? AccountTag() =>
            owner.tagState is { } state && state.Generation == AppServices.Client.Generation && state.HouseholdId == owner.client?.HouseholdId ? state.Tag : null;
    }

    private void OnEvent(ClientEvent e)
    {
        if (e is ClientEvent.Profile profile)
        {
            var name = new string(profile.Name.Where(ch => !char.IsControl(ch) && ch is not ('\u202A' or '\u202B' or '\u202C' or '\u202D' or '\u202E' or '\u2066' or '\u2067' or '\u2068' or '\u2069' or '\u200E' or '\u200F')).ToArray()).Trim();
            if (profile.Kind is "pc" or "phone" or "api" && (!kinds.TryGetValue(profile.DeviceId, out var knownKind) || knownKind != profile.Kind)) RememberKind(profile.DeviceId, profile.Kind);
            if (name.Length > 0 && (!labels.TryGetValue(profile.DeviceId, out var known) || known != name)) RememberLabel(profile.DeviceId, name);
            else RefreshInfo();
            return;
        }
        if (e is ClientEvent.Joined or ClientEvent.ChainForked or ClientEvent.ChainRolledBack or ClientEvent.ChainInvalid) joinWaiter?.TrySetResult(e);
        var text = e switch
        {
            ClientEvent.Stopped stopped => L.T($"{LabelOf(stopped.By)} で再生を始めたので、ここでは止めました", $"Paused here because {LabelOf(stopped.By)} started playing"),
            ClientEvent.TransferCompleted from => L.T($"{LabelOf(from.From)} から引き継ぎました", $"Took over from {LabelOf(from.From)}"),
            ClientEvent.TransferFailed => L.T("引き継げませんでした", "Couldn't take over playback"),
            ClientEvent.StoreReset => L.T("中継の状態が作り直されました。「端末の連携」で確かめてください", "The relay's state was reset. Check Devices"),
            ClientEvent.ChainForked or ClientEvent.ChainRolledBack or ClientEvent.ChainInvalid => L.T("中継から届いた端末の一覧を確かめられませんでした", "Couldn't verify the device list from the relay"),
            ClientEvent.StateEquivocation => L.T("中継から食い違った状態が届きました", "The relay sent conflicting state"),
            ClientEvent.ServerError { Code: RemotePlaying } => L.T("ほかの端末で再生中なので、ここでは鳴らしませんでした", "Another device is playing, so playback didn't start here"),
            ClientEvent.ServerError { Code: RelayUnreachable } => L.T("中継につながらず、ほかの端末の再生を確かめられませんでした", "Couldn't reach the relay to check your other devices"),
            ClientEvent.ServerError { Code: NotMemberPlay } => L.T("中継がこの PC を連携した端末として受け付けませんでした", "The relay didn't accept this PC as one of your devices"),
            ClientEvent.ServerError { Code: AccountUnverifiedPlay } => L.T("アカウントを確かめられませんでした", "Couldn't verify your account"),
            ClientEvent.ServerError { Code: HouseholdCreateUnsent } => L.T("中継に送れませんでした（この PC では新しく始められない設定かもしれません）", "Couldn't reach the relay (this PC may not be allowed to start a new group)"),
            _ => null,
        };
        if (text is null) return;
        if (e is ClientEvent.Stopped)
        {
            // ほかの端末が曲を選んで「この PC で鳴らして」と頼む流れでは、止められた直後に引き取りを頼まれる。そのときは知らせない
            var stoppedAt = Environment.TickCount64;
            _ = Task.Delay(2_000).ContinueWith(_ =>
            {
                if (Interlocked.Read(ref remoteTransferRequestedAt) < stoppedAt) Notify(text);
            });
            return;
        }
        Notify(text);
    }

    /// <summary>ほかの端末に「ここで再生」を頼まれた時刻（止められた知らせを抑えるのに使う）。</summary>
    private long remoteTransferRequestedAt;

    // --- アカウントタグ ---

    private void RefreshAccountTagIfNeeded(string householdId)
    {
        var current = tagState;
        if (current is not null && current.HouseholdId == householdId && current.Generation == AppServices.Client.Generation) return;
        if (!AppServices.Client.IsLoggedIn) return;
        if (Interlocked.Exchange(ref tagComputing, 1) == 1) return;
        _ = Task.Run(async () =>
        {
            try
            {
                if (await AppServices.Music.VerifiedAccountAsync() is not { } account) return;
                var next = new TagState(householdId, AccountTag.Of(householdId, account.Id), account.Generation);
                Post(() => OnTagComputed(next));
            }
            catch (Exception e) when (e is HttpRequestException or TaskCanceledException)
            {
            }
            finally
            {
                Interlocked.Exchange(ref tagComputing, 0);
            }
        });
    }

    private void CheckLoginGeneration(ConnectClient engine)
    {
        var generation = AppServices.Client.Generation;
        var previous = seenGeneration;
        seenGeneration = generation;
        if (previous is null || previous == generation) return;
        var finalTag = tagState is { } state && state.Generation == previous ? state.Tag : null;
        tagState = null;
        engine.EndLocal(finalTag);
        AppPaths.Log("connect-v2 login changed ended local");
    }

    private void OnTagComputed(TagState state)
    {
        if (client is not { } engine) return;
        CheckLoginGeneration(engine);
        if (state.HouseholdId != engine.HouseholdId || state.Generation != AppServices.Client.Generation) return;
        tagState = state;
        if (!engine.IsWriter) LoadLocalFromPlayer(engine);
        engine.OnAccountTagAvailable();
        RefreshInfo();
    }

    // --- 再生サービスからの知らせ（UI のスレッド） ---

    private void OnQueueChanged()
    {
        // 書き手でなければ書き出さない（再生を始めたときに書き出す）。続けて変わるときは1秒に間引く
        if (!writer) return;
        queueTimer ??= Debounce(QueueDebounceMs, () =>
        {
            if (Snapshot() is { } text) Post(() => client?.SetLocalQueue(text));
        });
        queueTimer.Start();
    }

    private void OnCursorChanged(bool significant)
    {
        // ほかの端末を映している間は、手元の再生の変化ではない
        if (player.IsRemote) return;
        cursorTimer ??= Debounce(CursorDebounceMs, PushCursor);
        cursorTimer.Stop();
        var key = player.CurrentCursor() is { } c ? (c.CurrentItemId, c.Playing, RepeatOf(c.Repeat)) : ((string, bool, HandoffRepeat)?)null;
        if (significant && key != lastSignificant)
        {
            lastSignificant = key;
            PushCursor();
        }
        else
        {
            cursorTimer.Start();
        }
    }

    private DispatcherQueueTimer Debounce(int ms, Action action)
    {
        var timer = ui.CreateTimer();
        timer.Interval = TimeSpan.FromMilliseconds(ms);
        timer.IsRepeating = false;
        timer.Tick += (_, _) => action();
        return timer;
    }

    private void PushCursor()
    {
        // ほかの端末を映している間は手元の再生ではない（間引きのタイマーが映し始めた後に鳴っても、手元の再生を終わらせない）
        if (player.IsRemote) return;
        var cursor = player.CurrentCursor() is { } c ? ToLocal(c) : null;
        Post(() =>
        {
            if (client is not { } engine) return;
            if (cursor is not null) engine.SetLocalCursor(cursor);
            else engine.EndLocal(new Effects(this).AccountTag());
            AppPaths.Log($"connect-v2 cursor playing={cursor?.Playing} writer={engine.IsWriter}");
        });
    }

    private void OnUserStartedPlayback(bool newSelection)
    {
        var intent = Interlocked.Increment(ref playIntent);
        var foreground = IsForeground();
        var hasLocalQueue = player.Queue.Count > 0;
        Post(() =>
        {
            if (client is not { } engine) return;
            waitCancel?.Cancel();
            waitCancel = null;
            var effects = new Effects(this);
            var decision = PlayButtonPolicy.OnPlay(newSelection, engine.HasRetreated, engine.HouseholdId is not null, engine.StateSettled, effects.AccountTag() is not null, engine.RemotePlayingNow(), foreground, hasLocalQueue, offline: !NetworkState.IsConnected);
            if (decision == PlayButtonPolicy.Decision.Wait)
            {
                ui.TryEnqueue(player.ConnectPause);
                var cancel = new CancellationTokenSource();
                waitCancel = cancel;
                _ = DecideAfterWaitAsync(intent, foreground, cancel.Token);
                return;
            }
            Apply(engine, decision);
        });
    }

    private void Apply(ConnectClient engine, PlayButtonPolicy.Decision decision)
    {
        switch (decision)
        {
            case PlayButtonPolicy.Decision.Claim:
                ClaimLocal(engine);
                break;
            case PlayButtonPolicy.Decision.SyncAndClaim:
                // グループで最後に鳴った再生（今ほかの端末で鳴っていれば、その位置）に合わせてから、この端末の再生にする
                StageLatest(engine, play: true);
                ClaimLocal(engine);
                break;
            case PlayButtonPolicy.Decision.ResumeAndClaim:
                StageLatest(engine, play: false);
                OnUi(() =>
                {
                    player.ConnectResume();
                    return true;
                });
                ClaimLocal(engine);
                break;
            case PlayButtonPolicy.Decision.TakeOver:
                ui.TryEnqueue(player.ConnectPause);
                if (engine.RequestTransfer()) AppPaths.Log("connect-v2 play button became transfer");
                else OnEvent(new ClientEvent.ServerError(RemotePlaying));
                break;
            case PlayButtonPolicy.Decision.BlockRemotePlaying:
                ui.TryEnqueue(player.ConnectPause);
                OnEvent(new ClientEvent.ServerError(RemotePlaying));
                break;
            case PlayButtonPolicy.Decision.NotifyNotMember:
                OnEvent(new ClientEvent.ServerError(NotMemberPlay));
                break;
            case PlayButtonPolicy.Decision.NotifyUnreachable:
                OnEvent(new ClientEvent.ServerError(RelayUnreachable));
                break;
            case PlayButtonPolicy.Decision.NotifyUnverified:
                OnEvent(new ClientEvent.ServerError(AccountUnverifiedPlay));
                break;
        }
    }

    /// <summary>中継の最新の状態とアカウントタグがそろうまで（最大 10 秒）待ってから、D-9 の判断をする。</summary>
    private async Task DecideAfterWaitAsync(long intent, bool foreground, CancellationToken cancel)
    {
        var relay = Relay!;
        relay.Acquire();
        try
        {
            PlayButtonPolicy.WaitOutcome? outcome = null;
            var deadline = Stopwatch.StartNew();
            while (outcome is null && deadline.ElapsedMilliseconds < SettleWaitMs)
            {
                var status = relay.Status;
                var ready = await OnEngine(() => client is { } c && c.StateSettled && new Effects(this).AccountTag() is not null);
                outcome = PlayButtonPolicy.WaitStep(status == RelayStatus.NotMember, status == RelayStatus.TailnetUnreachable, () => ready);
                if (outcome is null) await Task.Delay(100, cancel);
            }
            outcome ??= await OnEngine(() => PlayButtonPolicy.TimeoutOutcome(client?.StateSettled == true));
            if (cancel.IsCancellationRequested) return;
            var final = outcome.Value;
            Post(() =>
            {
                if (client is not { } engine) return;
                var decision = PlayButtonPolicy.AfterWait(final, Interlocked.Read(ref playIntent) == intent, engine.HasRetreated, engine.RemotePlayingNow(), foreground);
                Apply(engine, decision);
                AppPaths.Log($"connect-v2 play button waited outcome={final} decision={decision}");
            });
        }
        catch (OperationCanceledException)
        {
        }
        finally
        {
            relay.Release();
        }
    }

    private void LoadLocalFromPlayer(ConnectClient engine)
    {
        var (snapshot, cursor) = OnUi(() => (Snapshot(), player.CurrentCursor() is { } c ? ToLocal(c) : null));
        if (snapshot is not null) engine.SetLocalQueue(snapshot);
        if (cursor is not null) engine.SetLocalCursor(cursor);
    }

    private void ClaimLocal(ConnectClient engine)
    {
        LoadLocalFromPlayer(engine);
        var claimed = engine.UserStartedPlayback();
        RefreshInfo();
        AppPaths.Log($"connect-v2 user started claimed={claimed}");
    }

    private ConnectClient.LocalCursor ToLocal(PlaybackCursor c) =>
        new(c.CurrentItemId, c.PositionMs, c.Playing, RepeatOf(c.Repeat), c.ListenedMs, c.HistorySent, clock.ElapsedMilliseconds, c.VolumePercent, c.Shuffle);

    // --- キューの書き出し・取り込み ---

    /// <summary>今のキューの doc の文字列（UI のスレッドで呼ぶ）。中身が同じなら同じ文字列にするため、位置・履歴・時刻は入れない。</summary>
    private string? Snapshot()
    {
        if (!AppServices.Client.IsLoggedIn || player.ExportQueue() is not { } queue) return null;
        var index = queue.Items.FindIndex(i => i.Meta.ItemId == queue.CurrentItemId);
        if (index < 0) return null;
        var items = queue.Items.Where(i => ValidVideoId(i.Song.VideoId) && i.Song.Title.Length > 0).ToList();
        index = items.FindIndex(i => i.Meta.ItemId == queue.CurrentItemId);
        if (index < 0) return null;
        var (window, windowIndex, truncated) = HandoffCodec.Window(items, index);
        // 出どころは Android の handoffSnapshot と同じ形にする（一覧は終わりでラジオへつなぐので、続きが無いとは書かない。AutoRadio）
        var (radioSeed, radioPlaylistId, exhausted) = AutoRadio.ForHandoff(queue.Items.Select(i => i.Song).ToList(), queue.SourceId, queue.RadioSeed, queue.RadioPlaylistId, queue.FlowStopped);
        HandoffSource? source = radioSeed is { } seed ? new HandoffSource.Radio { SeedVideoId = seed }
            : queue.SourceId is { } id && System.Text.RegularExpressions.Regex.IsMatch(id, @"\A[A-Za-z0-9_-]{2,128}\z") ? new HandoffSource.Playlist { PlaylistId = id }
            : null;
        var snapshot = new HandoffSnapshot
        {
            SchemaVersion = HandoffCodec.SchemaVersion,
            HandoffId = SnapshotId,
            Items = window.Select(i => ItemOf(i.Song, i.Meta)).ToList(),
            CurrentItemId = window[windowIndex].Meta.ItemId,
            PositionMs = 0,
            Playing = false,
            Repeat = HandoffRepeat.Off,
            Source = source,
            Continuation = truncated ? null : queue.Continuation,
            RadioPlaylistId = radioPlaylistId,
            Exhausted = exhausted && !truncated,
            ListenedMs = 0,
            HistorySent = false,
            CapturedAtEpochMs = 0,
        };
        return HandoffCodec.Validate(snapshot, SnapshotId) is HandoffDecodeResult.Ok ? HandoffCodec.Encode(snapshot) : null;
    }

    private static bool ValidVideoId(string id) => HandoffCodec.IsItemVideoId(id);

    private static HandoffItem ItemOf(Song song, QueueItemMeta meta) => new()
    {
        ItemId = meta.ItemId,
        VideoId = song.VideoId,
        Title = song.Title.Length > 500 ? song.Title[..500] : song.Title,
        Artists = song.Artists.Where(a => a.Name.Length is > 0 and <= 500).Take(20).Select(a => new HandoffRef { Name = a.Name, BrowseId = ValidBrowseId(a.BrowseId) }).ToList(),
        Album = song.Album is { Title.Length: > 0 and <= 500 } album ? new HandoffRef { Name = album.Title, BrowseId = ValidBrowseId(album.BrowseId) } : null,
        DurationSeconds = song.DurationSeconds is >= 0 and <= 24 * 3600 ? song.DurationSeconds : null,
        ThumbnailUrl = song.ThumbnailUrl,
        Origin = meta.Origin switch
        {
            QueueOrigin.Suggestion => HandoffOrigin.Suggestion,
            QueueOrigin.UserAdded => HandoffOrigin.UserAdded,
            _ => HandoffOrigin.Source,
        },
        IsLive = song.IsLive,
    };

    private static string? ValidBrowseId(string? id) => id is not null && System.Text.RegularExpressions.Regex.IsMatch(id, @"\A[A-Za-z0-9_-]{2,64}\z") ? id : null;

    private static HandoffSnapshot? DecodeQueue(string text)
    {
        var id = ConnectJson.Decode<HandoffSnapshot>(text)?.HandoffId;
        return id is not null && HandoffCodec.Decode(text, id) is HandoffDecodeResult.Ok ok ? ok.Snapshot : null;
    }

    /// <summary>キューの doc を、カーソルの今の曲・リピート・履歴に合わせる（Android の RemoteQueue.atCursor と同じ）。</summary>
    private static HandoffSnapshot? AtCursor(HandoffSnapshot snapshot, CursorBody cursor, long positionMs)
    {
        var items = snapshot.Items.ToList();
        var index = items.FindIndex(i => i.ItemId == cursor.CurrentItemId);
        if (index < 0) return null;
        var (window, _, truncatedTail) = HandoffCodec.Window(items, index);
        var moved = snapshot with
        {
            Items = window.ToList(),
            Continuation = truncatedTail ? null : snapshot.Continuation,
            Exhausted = !truncatedTail && snapshot.Exhausted,
            CurrentItemId = cursor.CurrentItemId,
            PositionMs = Math.Max(0, positionMs),
            Repeat = cursor.Repeat,
            ListenedMs = Math.Max(0, cursor.ListenedMs),
            HistorySent = cursor.HistorySent,
        };
        return HandoffCodec.Validate(moved, moved.HandoffId) is HandoffDecodeResult.Ok ok ? ok.Snapshot : null;
    }

    /// <summary>受け渡しの項目を、キューの曲と項目の情報へ。</summary>
    private static (Song Song, QueueItemMeta Meta) EntryOf(HandoffItem i) => (
        new Song(i.VideoId, i.Title, i.Artists.Select(a => new ArtistRef(a.Name, a.BrowseId)).ToList(), i.Album is { } album ? new AlbumRef(album.Name, album.BrowseId) : null, i.IsLive ? null : i.DurationSeconds, i.ThumbnailUrl, IsLive: i.IsLive),
        new QueueItemMeta(i.ItemId, i.Origin switch
        {
            HandoffOrigin.Suggestion => QueueOrigin.Suggestion,
            HandoffOrigin.UserAdded => QueueOrigin.UserAdded,
            _ => QueueOrigin.Source,
        }));

    private static QueueExport ToExport(HandoffSnapshot snapshot) => new(
        snapshot.Items.Select(EntryOf).ToList(),
        snapshot.CurrentItemId,
        (snapshot.Source as HandoffSource.Playlist)?.PlaylistId,
        (snapshot.Source as HandoffSource.Radio)?.SeedVideoId,
        // プレイリストの続き（Android が途中まで読んだもの）は、Windows のラジオの続きとは別物なので使わない
        snapshot.Source is HandoffSource.Playlist || snapshot.Exhausted ? null : snapshot.Continuation,
        snapshot.RadioPlaylistId,
        // 続きが無い（「次に流れる曲」を消去した・ラジオが尽きた）キューは、受け取ってからも埋め直さない（Android の exhausted と同じ）
        snapshot.Exhausted);

    private static HandoffRepeat RepeatOf(RepeatMode mode) => mode switch
    {
        RepeatMode.One => HandoffRepeat.One,
        RepeatMode.All => HandoffRepeat.All,
        _ => HandoffRepeat.Off,
    };

    private static RepeatMode RepeatOf(HandoffRepeat repeat) => repeat switch
    {
        HandoffRepeat.One => RepeatMode.One,
        HandoffRepeat.All => RepeatMode.All,
        _ => RepeatMode.Off,
    };

    // --- 画面からの操作 ---

    /// <summary>デバイスの一覧で、ほかの端末を選んだ（その端末に再生を移す）。</summary>
    public void PlayOnDevice(string deviceId) => Post(() => AppPaths.Log($"connect-v2 remote transfer requested={client?.RequestRemoteTransfer(deviceId)}"));

    /// <summary>「この PC で再生」。</summary>
    public void Transfer() => Post(() => AppPaths.Log($"connect-v2 transfer requested={client?.RequestTransfer()}"));

    public void AcceptStoreReset() => Post(() => client?.AcceptStoreReset());

    /// <summary>起動時の設定の鍵の端末で、グループを作る（グループが無いときだけ中継が受ける）。</summary>
    public void CreateHousehold() => Post(() =>
    {
        if (client is not { } engine || engine.HouseholdId is not null || keys is null) return;
        engine.BeginCreateHousehold();
        var self = keys.MemberKeys(Role.Player);
        Relay!.Reconnect();
        var sent = Send(new RelayV2.HouseholdCreate { Genesis = MemberChain.Genesis(keys, self) }) && Send(new RelayV2.ChainGet { FromSeq = 0 });
        if (!sent) OnEvent(new ClientEvent.ServerError(HouseholdCreateUnsent));
        AppPaths.Log($"connect-v2 household create sent={sent}");
    });

    /// <summary>グループから外された端末で、本人が押したら、この端末のグループの記録を消す。</summary>
    public void ForgetHousehold() => Post(() =>
    {
        client?.ClearLocal();
        try
        {
            File.Delete(storagePath);
        }
        catch (IOException)
        {
        }
        tagState = null;
        seenGeneration = null;
        Unreadable = false;
        Load();
        Relay?.Restart();
        AppPaths.Log("connect-v2 household forgotten");
    });

    /// <summary>グループから他の端末を外す。@return 外したか</summary>
    /// <summary>
    /// グループの wave-api にログインを渡す（ADR-0015）。本人が確かめて押したときだけ呼ぶ。宛先の鍵にだけ包む。
    /// </summary>
    /// <returns>送ったか（届いたかは分からない）。ログインしていなければ false</returns>
    public async Task<bool> GrantLoginAsync(string deviceId)
    {
        if (deviceId == keys?.DeviceId) return false;
        var (_, credentials) = AppServices.Credentials.Load();
        if (credentials is null) return false;
        var sent = await OnEngine(() => client?.SendLoginGrant(deviceId, credentials.RevealCookie(), credentials.VisitorData, credentials.RevealDataSyncId(), credentials.ObtainedAtEpochMs) == true);
        AppPaths.Log($"connect-v2 login grant sent={sent}");
        return sent;
    }

    /// <summary>開発用: グループの端末（表示名）の種類を覚え直す（wave-api の行を、wave-api が加わる前に確かめる）。</summary>
    public void DebugSetKind(string label, string kind) => Post(() =>
    {
        if (Members.FirstOrDefault(m => m.Label == label) is not { } member) return;
        RememberKind(member.DeviceId, kind);
        RefreshInfo();
    });

    public async Task<bool> RemoveMemberAsync(string deviceId)
    {
        if (deviceId == keys?.DeviceId) return false;
        var record = await OnEngine(() => client?.VerifiedChain() is { } chain && chain.Members.ContainsKey(deviceId) ? MemberChain.Remove(keys!, chain, deviceId) : null);
        if (record is null) return false;
        var removed = await AppendRecordAsync(record, members => members.All(m => m.DeviceId != deviceId));
        AppPaths.Log($"connect-v2 remove member ok={removed}");
        return removed;
    }

    private async Task<bool> AppendRecordAsync(ChainRecord record, Func<IReadOnlyList<MemberKeys>, bool> done)
    {
        var reply = new TaskCompletionSource<RelayV2>(TaskCreationOptions.RunContinuationsAsynchronously);
        chainReply = reply;
        if (!Send(new RelayV2.ChainAppend { Record = record })) return false;
        var finished = await Task.WhenAny(reply.Task, Task.Delay(10_000));
        if (finished == reply.Task)
        {
            if (reply.Task.Result is RelayV2.ChainOk) return true;
            if (reply.Task.Result is not RelayV2.Error { RequestId: not null }) return false;
        }
        // 返事が来なかった: 鎖を取り直して、今の端末一覧で済んでいるかを見る（やり直すと二重の記録になる）
        Send(new RelayV2.ChainGet { FromSeq = 0 });
        for (var i = 0; i < 25; i++)
        {
            if (await OnEngine(() => client is { } c && done(c.Members))) return true;
            await Task.Delay(200);
        }
        return false;
    }

    // --- 加入（A: グループの端末が QR を出す、B: 加わる端末が文字列を貼る） ---

    private string DeviceName => Environment.MachineName.Length > 0 ? Environment.MachineName : "Windows PC";

    public void CancelPairing()
    {
        pairingCancel?.Cancel();
        pairingCancel = null;
        codes = null;
        if (pendingOnB is not null || joinWaiter is not null) Post(() => client?.CancelJoin());
        pendingOnB = null;
        SetPairing(PairingView.Idle);
    }

    public void EnterCode(string code) => codes?.Writer.TryWrite(code);

    /// <summary>A: グループの端末として、加わる端末に QR（と文字列）を出す。</summary>
    public void StartOffer()
    {
        CancelPairing();
        var cancel = new CancellationTokenSource();
        pairingCancel = cancel;
        var entered = System.Threading.Channels.Channel.CreateUnbounded<string>();
        codes = entered;
        _ = RunPairingAsync(() => RunOfferAsync(entered, cancel.Token), cancel.Token);
    }

    /// <summary>B: グループの端末が出した文字列（wave-pair:…）で加わる。</summary>
    public void Accept(string offerText)
    {
        CancelPairing();
        var cancel = new CancellationTokenSource();
        pairingCancel = cancel;
        _ = RunPairingAsync(() => RunAcceptAsync(offerText.Trim(), cancel.Token), cancel.Token);
    }

    /// <summary>B: 相手に6桁を入力してもらった後の「続ける」。</summary>
    public void ConfirmOnB()
    {
        if (pendingOnB is not { } established) return;
        if (established.PeerExtension is not { } extension)
        {
            SetPairing(PairingView.Failed(L.T("相手のアプリが古く、加われません", "The other device's app is too old")));
            return;
        }
        pendingOnB = null;
        pairingCancel?.Cancel();
        var cancel = new CancellationTokenSource();
        pairingCancel = cancel;
        _ = RunPairingAsync(() => RunJoinOnBAsync(established, extension, cancel.Token), cancel.Token);
    }

    private async Task RunPairingAsync(Func<Task> block, CancellationToken cancel)
    {
        try
        {
            await block();
        }
        catch (OperationCanceledException) when (cancel.IsCancellationRequested)
        {
        }
        catch (Exception e)
        {
            AppPaths.Log($"pairing-v2 error type={e.GetType().Name}");
            Fail(L.T("連携できませんでした", "Couldn't connect the device"));
        }
    }

    private void Fail(string message)
    {
        codes = null;
        pendingOnB = null;
        SetPairing(PairingView.Failed(message));
        AppPaths.Log("pairing-v2 failed");
    }

    private async Task RunOfferAsync(System.Threading.Channels.Channel<string> entered, CancellationToken cancel)
    {
        SetPairing(PairingView.Working(L.T("中継に接続しています…", "Connecting to the relay…")));
        var relay = Relay!;
        relay.Acquire();
        try
        {
            for (var i = 0; i < 150 && relay.Status is RelayStatus.Connecting or RelayStatus.Disconnected; i++) await Task.Delay(100, cancel);
            if (relay.Status != RelayStatus.Connected)
            {
                Fail(L.T("中継につながりませんでした（Tailscale につながっているか確かめてください）", "Couldn't reach the relay (check that Tailscale is connected)"));
                return;
            }
            var joinInfo = await OnEngine(() => client?.CurrentJoinInfo() is { } info ? ConnectJson.Encode(info) : null);
            if (joinInfo is null)
            {
                Fail(L.T("この PC はまだ連携していません", "This PC isn't set up yet"));
                return;
            }
            if (await AppServices.Music.VerifiedAccountAsync(cancel) is not { } account)
            {
                Fail(L.T("アカウントを確かめられませんでした", "Couldn't verify your account"));
                return;
            }
            var responder = new Pairing.Responder(keys!, DeviceName, account.Id, () => clock.ElapsedMilliseconds, joinInfo);
            var tokenHash = B64.Encode(responder.TokenHash);
            while (pairHellos.Reader.TryRead(out _))
            {
            }
            if (!Send(new RelayV2.PairingOpen { TokenHash = tokenHash }))
            {
                Fail(L.T("中継に送れませんでした", "Couldn't send to the relay"));
                return;
            }
            SetPairing(PairingView.ShowingOffer(Wave.Core.Connect.Pairing.EncodeOffer(responder.Offer)));
            using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(cancel);
            lifetime.CancelAfter(TimeSpan.FromMilliseconds(Wave.Core.Connect.Pairing.LifetimeMs));
            RelayV2.PairHello? hello = null;
            try
            {
                // 中継が切れたら待たない（Android と同じ）
                void OnStatus(RelayStatus s)
                {
                    if (s != RelayStatus.Connected) lifetime.Cancel();
                }
                relay.StatusChanged += OnStatus;
                try
                {
                    while (hello is null)
                    {
                        var next = await pairHellos.Reader.ReadAsync(lifetime.Token);
                        if (next.TokenHash == tokenHash) hello = next;
                    }
                }
                finally
                {
                    relay.StatusChanged -= OnStatus;
                }
            }
            catch (OperationCanceledException) when (!cancel.IsCancellationRequested)
            {
                Fail(relay.Status != RelayStatus.Connected
                    ? L.T("中継との接続が切れました", "Lost the connection to the relay")
                    : L.T("時間内に読み取られませんでした", "The code wasn't used in time"));
                return;
            }
            if (Wave.Core.Connect.Pairing.DecodeHello(hello.Hello) is not { } decoded)
            {
                Fail(L.T("相手から届いた内容を読めませんでした", "Couldn't read the reply from the other device"));
                return;
            }
            var confirm = responder.OnHello(decoded);
            if (!confirm.IsSuccess)
            {
                Fail(confirm.Error == Wave.Core.Connect.Pairing.Failure.AccountMismatch
                    ? L.T("相手は別のアカウントでログインしています", "The other device is signed in to a different account")
                    : L.T("相手を確かめられませんでした", "Couldn't verify the other device"));
                return;
            }
            if (!Send(new RelayV2.PairConfirm { TokenHash = tokenHash, Confirm = Wave.Core.Connect.Pairing.ToJson(confirm.Value!) }))
            {
                Fail(L.T("中継に送れませんでした", "Couldn't send to the relay"));
                return;
            }
            SetPairing(PairingView.EnterCode(null));
            try
            {
                while (true)
                {
                    var code = await entered.Reader.ReadAsync(lifetime.Token);
                    var result = responder.OnCodeEntered(code);
                    if (!result.IsSuccess)
                    {
                        if (result.Error == Wave.Core.Connect.Pairing.Failure.WrongCode)
                        {
                            SetPairing(PairingView.EnterCode(L.T("数字が違います", "That code doesn't match")));
                            continue;
                        }
                        Fail(L.T("連携できませんでした", "Couldn't connect the device"));
                        return;
                    }
                    if (AppServices.Client.Generation != account.Generation)
                    {
                        Fail(L.T("途中でログインが変わりました", "Your sign-in changed during setup"));
                        return;
                    }
                    var established = result.Value!;
                    SetPairing(PairingView.Working(L.T("端末を加えています…", "Adding the device…")));
                    if (established.PeerExtension is not { } memberKeys || !await AddMemberAsync(memberKeys, established.PeerPublicKey))
                    {
                        Fail(L.T("端末を加えられませんでした", "Couldn't add the device"));
                        return;
                    }
                    var peerId = WaveCrypto.DeviceId(established.PeerPublicKey);
                    RememberLabel(peerId, established.PeerDeviceName);
                    AppPaths.Log($"pairing-v2 established role=A accountless={established.PeerAccountless}");
                    // ログインをまだ持たない相手（wave-api、ADR-0015）なら、続けてログインを渡すよう促す
                    SetPairing(PairingView.Done(established.PeerDeviceName, established.PeerAccountless ? peerId : null));
                    return;
                }
            }
            catch (OperationCanceledException) when (!cancel.IsCancellationRequested)
            {
                Fail(L.T("時間切れになりました。もう一度やり直してください", "Timed out. Please try again"));
            }
        }
        finally
        {
            relay.Release();
        }
    }

    /// <summary>A: 6桁の照合の後、B をグループに加える。</summary>
    private async Task<bool> AddMemberAsync(string memberKeysJson, byte[] peerPublicKey)
    {
        var prepared = await OnEngine<(ChainRecord? Record, string? MemberId)?>(() =>
        {
            if (client?.VerifiedChain() is not { } chain) return null;
            if (ConnectJson.Decode<MemberKeys>(memberKeysJson) is not { Role: Role.Player } member) return null;
            // 6桁で確かめた相手の身元鍵と同じであること
            if (B64.Decode(member.IdentityPub) is not { } identity || !identity.AsSpan().SequenceEqual(peerPublicKey)) return null;
            // 保存を作り直した端末が同じ鍵で加わり直す: 既にいるので追記しない
            if (chain.Members.TryGetValue(member.DeviceId, out var existing) && existing.Keys.KxPub == member.KxPub) return (null, member.DeviceId);
            var record = MemberChain.Add(keys!, chain, member);
            // 積む前に、鎖として通ることを確かめる（相手の kx の署名が壊れていると、グループの全端末がその鎖を拒んで止まる）
            if (client!.VerifiedRecords() is not { } records || MemberChain.Verify([.. records, record]) is not ChainVerification.Ok) return null;
            return (record, member.DeviceId);
        });
        if (prepared is not { } added) return false;
        if (added.Record is null) return true;
        return await AppendRecordAsync(added.Record, members => members.Any(m => m.DeviceId == added.MemberId));
    }

    private async Task RunAcceptAsync(string offerText, CancellationToken cancel)
    {
        if (Wave.Core.Connect.Pairing.DecodeOffer(offerText) is not { } offer)
        {
            Fail(L.T("wave の連携の文字列ではありません", "That isn't a wave pairing code"));
            return;
        }
        if (await AppServices.Music.VerifiedAccountAsync(cancel) is not { } account)
        {
            Fail(L.T("アカウントを確かめられませんでした（ログインしてください）", "Couldn't verify your account (sign in first)"));
            return;
        }
        SetPairing(PairingView.Working(L.T("相手の端末に送っています…", "Sending to the other device…")));
        var initiator = new Pairing.Initiator(offer, keys!, DeviceName, account.Id, ConnectJson.Encode(keys!.MemberKeys(Role.Player)));
        var reply = await Relay!.PairAsync(RelayV2.Encode(new RelayV2.PairHelloIn { Token = offer.Token, Hello = Wave.Core.Connect.Pairing.ToJson(initiator.Hello()) }));
        cancel.ThrowIfCancellationRequested();
        if ((reply is null ? null : RelayV2.Decode(reply)) is not RelayV2.PairConfirmed confirmed)
        {
            Fail(reply is null
                ? L.T("中継につながりませんでした（Tailscale につながっているか確かめてください）", "Couldn't reach the relay (check that Tailscale is connected)")
                : L.T("相手が待っていません。相手でもう一度「端末を追加」を押してください", "The other device isn't waiting. Tap “Add device” on it again"));
            return;
        }
        if (Wave.Core.Connect.Pairing.DecodeConfirm(confirmed.Confirm) is not { } confirm)
        {
            Fail(L.T("相手から届いた内容を読めませんでした", "Couldn't read the reply from the other device"));
            return;
        }
        var result = initiator.OnConfirm(confirm);
        if (!result.IsSuccess)
        {
            Fail(result.Error == Wave.Core.Connect.Pairing.Failure.AccountMismatch
                ? L.T("相手は別のアカウントでログインしています", "The other device is signed in to a different account")
                : L.T("相手を確かめられませんでした", "Couldn't verify the other device"));
            return;
        }
        if (AppServices.Client.Generation != account.Generation)
        {
            Fail(L.T("途中でログインが変わりました", "Your sign-in changed during setup"));
            return;
        }
        pendingOnB = result.Value!.Pair;
        SetPairing(PairingView.ShowCode(result.Value.Code, result.Value.Pair.PeerDeviceName));
    }

    private async Task RunJoinOnBAsync(Pairing.Established established, string extension, CancellationToken cancel)
    {
        if (ConnectJson.Decode<ConnectClient.JoinInfo>(extension) is not { } info)
        {
            Fail(L.T("相手から届いた内容を読めませんでした", "Couldn't read the reply from the other device"));
            return;
        }
        var inviter = WaveCrypto.DeviceId(established.PeerPublicKey);
        var started = await OnEngine(() =>
        {
            if (client is not { } engine || engine.HouseholdId is not null) return false;
            engine.ExpectJoin(info, inviter);
            return true;
        });
        if (!started)
        {
            Fail(L.T("この PC は今は加われません", "This PC can't join right now"));
            return;
        }
        SetPairing(PairingView.Working(L.T("相手が加えるのを待っています…", "Waiting for the other device to add this PC…")));
        var waiter = new TaskCompletionSource<ClientEvent>(TaskCreationOptions.RunContinuationsAsynchronously);
        joinWaiter = waiter;
        var accepted = false;
        try
        {
            var relay = Relay!;
            var deadline = Stopwatch.StartNew();
            ClientEvent? outcome = null;
            foreach (var wait in new[] { 2_000, 5_000, 10_000, 13_000 })
            {
                if (await OnEngine(() => client?.HouseholdId is not null))
                {
                    outcome = new ClientEvent.Joined();
                    break;
                }
                // グループに入れてもらったら、つなぎ直して鎖を取る（認証は中継の鎖の今の端末で行う）
                relay.Reconnect();
                var finished = await Task.WhenAny(waiter.Task, Task.Delay(wait, cancel));
                cancel.ThrowIfCancellationRequested();
                if (finished == waiter.Task)
                {
                    outcome = waiter.Task.Result;
                    break;
                }
                if (deadline.ElapsedMilliseconds > 30_000) break;
            }
            accepted = outcome is ClientEvent.Joined;
            if (accepted)
            {
                RememberLabel(inviter, established.PeerDeviceName);
                AppPaths.Log("pairing-v2 established role=B");
                SetPairing(PairingView.Done(established.PeerDeviceName));
            }
            else
            {
                Fail(outcome is null ? L.T("加われませんでした（時間切れ）", "Couldn't join (timed out)") : L.T("端末の一覧を確かめられませんでした", "Couldn't verify the device list"));
            }
        }
        finally
        {
            joinWaiter = null;
            if (!accepted) Post(() => client?.CancelJoin());
        }
    }
}

public sealed record ConnectInfo(
    bool Configured = false,
    bool Loaded = false,
    bool Unreadable = false,
    bool InHousehold = false,
    bool IsWriter = false,
    bool Retreated = false,
    bool StoreResetPending = false,
    RelayStatus Relay = RelayStatus.Disconnected);

/// <param name="IsApi">wave-api（ほかのアプリ向けの API、ADR-0015）。音を出さないので「ここで再生」の行き先にしない。ログインを渡せる</param>
public sealed record MemberView(string DeviceId, string Label, bool IsSelf, bool IsController, bool Online, bool Active, bool IsPc = false, bool IsApi = false);

public sealed record RemoteView(string DeviceId, string DeviceLabel, string? Title, string? Artist, string? ThumbnailUrl, int? DurationSeconds, bool Playing, long PositionMs, bool AccountMatches, bool Online);

public enum PairingKind { Idle, Working, ShowingOffer, EnterCode, ShowCode, Done, Failed }

/// <param name="GrantDeviceId">加えた相手がログインをまだ持たない（wave-api、ADR-0015）。加えた直後にログインを渡すよう促す相手の ID</param>
public sealed record PairingView(PairingKind Kind, string? Text = null, string? OfferText = null, string? Code = null, string? PeerName = null, string? GrantDeviceId = null)
{
    public static readonly PairingView Idle = new(PairingKind.Idle);
    public static PairingView Working(string text) => new(PairingKind.Working, text);
    public static PairingView ShowingOffer(string offer) => new(PairingKind.ShowingOffer, OfferText: offer);
    public static PairingView EnterCode(string? message) => new(PairingKind.EnterCode, message);
    public static PairingView ShowCode(string code, string peer) => new(PairingKind.ShowCode, Code: code, PeerName: peer);
    public static PairingView Done(string peer, string? grantDeviceId = null) => new(PairingKind.Done, PeerName: peer, GrantDeviceId: grantDeviceId);
    public static PairingView Failed(string message) => new(PairingKind.Failed, message);
}
