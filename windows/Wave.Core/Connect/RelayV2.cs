using System.Text.Json;
using System.Text.Json.Serialization;

namespace Wave.Core.Connect;

/// <summary>状態の種類（サーバーが版を持つもの）。</summary>
public enum StateKind
{
    [JsonStringEnumMemberName("cursor")] Cursor,
    [JsonStringEnumMemberName("queue")] Queue,
}

public static class StateKindExtensions
{
    /// <summary>状態の種類に対応する doc の種類。</summary>
    public static DocKind DocKind(this StateKind kind) => kind == StateKind.Cursor ? Connect.DocKind.Cursor : Connect.DocKind.Queue;
}

/// <summary>サーバーが持つ最新の状態（配るときの形）。</summary>
public sealed record StoredState
{
    public required StateKind Kind { get; init; }
    public required long Version { get; init; }
    public required SealedDoc Doc { get; init; }
    public required string StoreId { get; init; }
    public required long ReceivedAtServerMs { get; init; }
    public required long ServerNowMs { get; init; }
    public string? ActiveDeviceId { get; init; }
}

/// <summary>中継が持つ最新のライブラリの文書（ADR-0013）。</summary>
public sealed record LibraryState
{
    public required long Version { get; init; }
    public required SealedDoc Doc { get; init; }
    public required string StoreId { get; init; }
}

/// <summary>中継が預かる聴取ログの塊 1 つ（ADR-0018）。DeviceId はその塊を書いた端末、Month は <c>YYYY-MM</c>（長いときは <c>YYYY-MM.N</c>）。</summary>
public sealed record StatsBlock
{
    public required string DeviceId { get; init; }
    public required string Month { get; init; }
    public required long Version { get; init; }
    public required SealedDoc Doc { get; init; }
    public required long ReceivedAtServerMs { get; init; }
}

/// <summary>
/// 中継 v2 のメッセージ（<c>/v2/connect</c>、<c>/v2/pair</c>。判別子は <c>op</c>）。Android 版の RelayV2 と同じ JSON。
/// サーバーは SealedDoc の中身を読まない。
/// </summary>
[JsonPolymorphic(TypeDiscriminatorPropertyName = "op")]
[JsonDerivedType(typeof(Challenge), "challenge")]
[JsonDerivedType(typeof(Auth), "auth")]
[JsonDerivedType(typeof(Welcome), "welcome")]
[JsonDerivedType(typeof(HouseholdCreate), "household_create")]
[JsonDerivedType(typeof(ChainGet), "chain_get")]
[JsonDerivedType(typeof(Chain), "chain")]
[JsonDerivedType(typeof(ChainAppend), "chain_append")]
[JsonDerivedType(typeof(ChainOk), "chain_ok")]
[JsonDerivedType(typeof(ChainConflict), "chain_conflict")]
[JsonDerivedType(typeof(ChainChanged), "chain_changed")]
[JsonDerivedType(typeof(StateGet), "state_get")]
[JsonDerivedType(typeof(StatePut), "state_put")]
[JsonDerivedType(typeof(StateOk), "state_ok")]
[JsonDerivedType(typeof(StateConflict), "state_conflict")]
[JsonDerivedType(typeof(State), "state")]
[JsonDerivedType(typeof(LibraryGet), "library_get")]
[JsonDerivedType(typeof(LibraryPut), "library_put")]
[JsonDerivedType(typeof(LibraryOk), "library_ok")]
[JsonDerivedType(typeof(LibraryConflict), "library_conflict")]
[JsonDerivedType(typeof(Library), "library")]
[JsonDerivedType(typeof(StatsGet), "stats_get")]
[JsonDerivedType(typeof(StatsPut), "stats_put")]
[JsonDerivedType(typeof(StatsOk), "stats_ok")]
[JsonDerivedType(typeof(StatsConflict), "stats_conflict")]
[JsonDerivedType(typeof(Stats), "stats")]
[JsonDerivedType(typeof(Claim), "claim")]
[JsonDerivedType(typeof(Transfer), "transfer")]
[JsonDerivedType(typeof(YieldDelivery), "yield")]
[JsonDerivedType(typeof(Yielded), "yielded")]
[JsonDerivedType(typeof(Control), "control")]
[JsonDerivedType(typeof(Release), "release")]
[JsonDerivedType(typeof(ActiveChanged), "active_changed")]
[JsonDerivedType(typeof(PendingExpired), "pending_expired")]
[JsonDerivedType(typeof(Presence), "presence")]
[JsonDerivedType(typeof(PairingOpen), "pairing_open")]
[JsonDerivedType(typeof(PairHelloIn), "pair_hello_in")]
[JsonDerivedType(typeof(PairHello), "pair_hello")]
[JsonDerivedType(typeof(PairConfirm), "pair_confirm")]
[JsonDerivedType(typeof(PairConfirmed), "pair_confirmed")]
[JsonDerivedType(typeof(Error), "error")]
public abstract record RelayV2
{
    public const string AuthLabel = "wave-relay-v2-auth";
    public const int MaxFrameChars = 1_200_000;
    public const int MaxPairFrameChars = 8 * 1024;

    public static string Encode(RelayV2 message) => JsonSerializer.Serialize(message, ConnectJson.Options);

    /// <summary>読めない・知らない op なら null。</summary>
    public static RelayV2? Decode(string text) => ConnectJson.Decode<RelayV2>(text);

    // --- 接続 ---

    public sealed record Challenge : RelayV2
    {
        public required string Host { get; init; }
        public required string Nonce { get; init; }
    }

    public sealed record Auth : RelayV2
    {
        public required string PublicKey { get; init; }
        public required string Signature { get; init; }
    }

    public sealed record Welcome : RelayV2
    {
        public required string DeviceId { get; init; }
        public required string StoreId { get; init; }
        public string? HouseholdId { get; init; }
        public long? HeadSeq { get; init; }
        public string? HeadHash { get; init; }
        public string? ActiveDeviceId { get; init; }
        public IReadOnlyList<string> Online { get; init; } = [];

        /// <summary>最新の状態（welcome と一緒に渡し、端末が「最新を見た上で」つなぎ直しの判断をできるようにする）。</summary>
        public IReadOnlyList<StoredState> States { get; init; } = [];

        /// <summary>端末ごとの最新の claim の順番（同時に始めたときの判断、D-8）。</summary>
        public IReadOnlyDictionary<string, long> ClaimOrders { get; init; } = new Dictionary<string, long>();
    }

    // --- 端末一覧の鎖 ---

    public sealed record HouseholdCreate : RelayV2
    {
        public required ChainRecord Genesis { get; init; }
    }

    public sealed record ChainGet : RelayV2
    {
        public long FromSeq { get; init; }
    }

    public sealed record Chain : RelayV2
    {
        public required IReadOnlyList<ChainRecord> Records { get; init; }
    }

    public sealed record ChainAppend : RelayV2
    {
        public required ChainRecord Record { get; init; }
    }

    public sealed record ChainOk : RelayV2
    {
        public required long HeadSeq { get; init; }
        public required string HeadHash { get; init; }
    }

    public sealed record ChainConflict : RelayV2
    {
        public required long HeadSeq { get; init; }
        public required string HeadHash { get; init; }
    }

    public sealed record ChainChanged : RelayV2
    {
        public required long HeadSeq { get; init; }
        public required string HeadHash { get; init; }
    }

    // --- 状態 ---

    public sealed record StateGet : RelayV2
    {
        public static readonly StateGet Instance = new();
    }

    public sealed record StatePut : RelayV2
    {
        public required string RequestId { get; init; }
        public required StateKind Kind { get; init; }
        public required long ExpectVersion { get; init; }
        public required SealedDoc Doc { get; init; }
    }

    public sealed record StateOk : RelayV2
    {
        public required string RequestId { get; init; }
        public required StateKind Kind { get; init; }
        public required long Version { get; init; }
    }

    public sealed record StateConflict : RelayV2
    {
        public required string RequestId { get; init; }
        public required StateKind Kind { get; init; }
        public StoredState? Latest { get; init; }
    }

    public sealed record State : RelayV2
    {
        [JsonPropertyName("state")]
        public required StoredState Stored { get; init; }
    }

    // --- ライブラリ（ADR-0013）。library_get を送った接続にだけ配る（知らない端末の版に新しい種類を流さない） ---

    public sealed record LibraryGet : RelayV2
    {
        public static readonly LibraryGet Instance = new();
    }

    public sealed record LibraryPut : RelayV2
    {
        public required string RequestId { get; init; }
        public required long ExpectVersion { get; init; }
        public required SealedDoc Doc { get; init; }
    }

    public sealed record LibraryOk : RelayV2
    {
        public required string RequestId { get; init; }
        public required long Version { get; init; }
    }

    public sealed record LibraryConflict : RelayV2
    {
        public required string RequestId { get; init; }
        public LibraryState? Latest { get; init; }
    }

    /// <summary>library_get の返事と、ほかの端末が書いたときの配信。まだ無ければ Stored は null。</summary>
    public sealed record Library : RelayV2
    {
        [JsonPropertyName("state")]
        public LibraryState? Stored { get; init; }
    }

    // --- 聴取ログ（ADR-0018）。stats_get を送った接続にだけ配る ---

    /// <summary>Have は端末が持っている塊の版（キーは <c>端末ID/月</c>）。中継は版の違うものだけ <c>stats</c> で返す。</summary>
    public sealed record StatsGet : RelayV2
    {
        public IReadOnlyDictionary<string, long> Have { get; init; } = new Dictionary<string, long>();
    }

    public sealed record StatsPut : RelayV2
    {
        public required string RequestId { get; init; }
        public required string Month { get; init; }
        public required long ExpectVersion { get; init; }
        public required SealedDoc Doc { get; init; }
    }

    public sealed record StatsOk : RelayV2
    {
        public required string RequestId { get; init; }
        public required string Month { get; init; }
        public required long Version { get; init; }
    }

    public sealed record StatsConflict : RelayV2
    {
        public required string RequestId { get; init; }
        public required string Month { get; init; }
        public StatsBlock? Latest { get; init; }
    }

    /// <summary>stats_get の返事（何通かに分け、最後が Done=true。打ち切ったら最後の通が More=true）と、ほかの端末が書いたときの配信（1 塊・Done=true）。</summary>
    public sealed record Stats : RelayV2
    {
        public IReadOnlyList<StatsBlock> Blocks { get; init; } = [];
        public bool Done { get; init; } = true;
        public bool More { get; init; }
    }

    // --- 再生を始める・引き取る ---

    public sealed record Claim : RelayV2
    {
        public required string ClaimId { get; init; }
        public required SealedDoc YieldDoc { get; init; }
    }

    public sealed record Transfer : RelayV2
    {
        public required string ClaimId { get; init; }
        public required long BasedOnVersion { get; init; }
        public required SealedDoc YieldDoc { get; init; }
    }

    public sealed record YieldDelivery : RelayV2
    {
        public required string ClaimId { get; init; }
        public required SealedDoc YieldDoc { get; init; }
    }

    public sealed record Yielded : RelayV2
    {
        public required string ClaimId { get; init; }
        public required long ExpectVersion { get; init; }
        public required SealedDoc Doc { get; init; }
    }

    /// <summary>遠隔操作（命令の doc）。中継は書き手が送り主であることだけを確かめ、グループのほかの端末に配る。保存しない。</summary>
    public sealed record Control : RelayV2
    {
        public required SealedDoc Doc { get; init; }
    }

    public sealed record Release : RelayV2
    {
        public required string ClaimId { get; init; }
    }

    public sealed record ActiveChanged : RelayV2
    {
        /// <summary>Kotlin では既定値の無い null 可の項目。欠けていても null として読む。</summary>
        public string? ActiveDeviceId { get; init; }

        public string? ClaimId { get; init; }
        public required long ClaimOrder { get; init; }

        /// <summary>transfer の途中（新しい端末の最初の書き込みを待っている）。</summary>
        public string? PendingOwner { get; init; }
    }

    public sealed record PendingExpired : RelayV2
    {
        public required string ClaimId { get; init; }
    }

    public sealed record Presence : RelayV2
    {
        public required IReadOnlyList<string> Online { get; init; }
    }

    // --- 加入（Hello・Confirm は不透明な JSON） ---

    public sealed record PairingOpen : RelayV2
    {
        public required string TokenHash { get; init; }
    }

    public sealed record PairHelloIn : RelayV2
    {
        public required string Token { get; init; }
        public required JsonElement Hello { get; init; }
    }

    public sealed record PairHello : RelayV2
    {
        public required string TokenHash { get; init; }
        public required JsonElement Hello { get; init; }
    }

    public sealed record PairConfirm : RelayV2
    {
        public required string TokenHash { get; init; }
        public required JsonElement Confirm { get; init; }
    }

    public sealed record PairConfirmed : RelayV2
    {
        public required JsonElement Confirm { get; init; }
    }

    public sealed record Error : RelayV2
    {
        public required string Code { get; init; }
        public string? RequestId { get; init; }
    }
}
