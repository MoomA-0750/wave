package xyz.mooma0750.wave.handoff.v2

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement

/** 状態の種類（サーバーが版を持つもの）。 */
@Serializable
enum class StateKind {
    @SerialName("cursor")
    Cursor,

    @SerialName("queue")
    Queue,
}

/** 状態の種類に対応する doc の種類。 */
val StateKind.docKind: DocKind
    get() =
        when (this) {
            StateKind.Cursor -> DocKind.Cursor
            StateKind.Queue -> DocKind.Queue
        }

/** サーバーが持つ最新の状態（配るときの形）。 */
@Serializable
data class StoredState(
    val kind: StateKind,
    val version: Long,
    val doc: SealedDoc,
    val storeId: String,
    val receivedAtServerMs: Long,
    val serverNowMs: Long,
    val activeDeviceId: String? = null,
)

/** 中継が持つ最新のライブラリの文書（ADR-0013）。 */
@Serializable
data class LibraryState(
    val version: Long,
    val doc: SealedDoc,
    val storeId: String,
)

/** 中継が預かる聴取ログの塊 1 つ（ADR-0018）。deviceId はその塊を書いた端末。month は `YYYY-MM`（長いときは `YYYY-MM.N`）。 */
@Serializable
data class StatsBlock(
    val deviceId: String,
    val month: String,
    val version: Long,
    val doc: SealedDoc,
    val receivedAtServerMs: Long,
)

/**
 * 中継 v2 のメッセージ（`/v2/connect`、`/v2/pair`。判別子は `op`、`dev/active/phase6b-plan.md` のワイヤの表）。
 * サーバーは SealedDoc の中身を読まない。見出し（書き手・版・一覧の頭）と、送り手の接続の端末 ID だけで振り分ける。
 */
@Serializable
sealed interface RelayV2 {
    // --- 接続 ---

    @Serializable
    @SerialName("challenge")
    data class Challenge(
        val host: String,
        val nonce: String,
    ) : RelayV2

    @Serializable
    @SerialName("auth")
    data class Auth(
        val publicKey: String,
        val signature: String,
    ) : RelayV2

    @Serializable
    @SerialName("welcome")
    data class Welcome(
        val deviceId: String,
        val storeId: String,
        val householdId: String? = null,
        val headSeq: Long? = null,
        val headHash: String? = null,
        val activeDeviceId: String? = null,
        val online: List<String> = emptyList(),
        /** 最新の状態（welcome と一緒に渡し、端末が「最新を見た上で」つなぎ直しの判断をできるようにする）。 */
        val states: List<StoredState> = emptyList(),
        /** 端末ごとの最新の claim の順番（同時に始めたときの判断、D-8）。 */
        val claimOrders: Map<String, Long> = emptyMap(),
    ) : RelayV2

    // --- 端末一覧の鎖 ---

    @Serializable
    @SerialName("household_create")
    data class HouseholdCreate(
        val genesis: ChainRecord,
    ) : RelayV2

    @Serializable
    @SerialName("chain_get")
    data class ChainGet(
        val fromSeq: Long = 0,
    ) : RelayV2

    @Serializable
    @SerialName("chain")
    data class Chain(
        val records: List<ChainRecord>,
    ) : RelayV2

    @Serializable
    @SerialName("chain_append")
    data class ChainAppend(
        val record: ChainRecord,
    ) : RelayV2

    @Serializable
    @SerialName("chain_ok")
    data class ChainOk(
        val headSeq: Long,
        val headHash: String,
    ) : RelayV2

    @Serializable
    @SerialName("chain_conflict")
    data class ChainConflict(
        val headSeq: Long,
        val headHash: String,
    ) : RelayV2

    @Serializable
    @SerialName("chain_changed")
    data class ChainChanged(
        val headSeq: Long,
        val headHash: String,
    ) : RelayV2

    // --- 状態 ---

    @Serializable
    @SerialName("state_get")
    data object StateGet : RelayV2

    @Serializable
    @SerialName("state_put")
    data class StatePut(
        val requestId: String,
        val kind: StateKind,
        val expectVersion: Long,
        val doc: SealedDoc,
    ) : RelayV2

    @Serializable
    @SerialName("state_ok")
    data class StateOk(
        val requestId: String,
        val kind: StateKind,
        val version: Long,
    ) : RelayV2

    @Serializable
    @SerialName("state_conflict")
    data class StateConflict(
        val requestId: String,
        val kind: StateKind,
        val latest: StoredState? = null,
    ) : RelayV2

    @Serializable
    @SerialName("state")
    data class State(
        val state: StoredState,
    ) : RelayV2

    // --- ライブラリ（ADR-0013）。library_get を送った接続にだけ配る（知らない端末の版に新しい種類を流さない） ---

    @Serializable
    @SerialName("library_get")
    data object LibraryGet : RelayV2

    @Serializable
    @SerialName("library_put")
    data class LibraryPut(
        val requestId: String,
        val expectVersion: Long,
        val doc: SealedDoc,
    ) : RelayV2

    @Serializable
    @SerialName("library_ok")
    data class LibraryOk(
        val requestId: String,
        val version: Long,
    ) : RelayV2

    @Serializable
    @SerialName("library_conflict")
    data class LibraryConflict(
        val requestId: String,
        val latest: LibraryState? = null,
    ) : RelayV2

    /** library_get の返事と、ほかの端末が書いたときの配信。まだ無ければ state は null。 */
    @Serializable
    @SerialName("library")
    data class Library(
        val state: LibraryState? = null,
    ) : RelayV2

    // --- 聴取ログ（ADR-0018）。stats_get を送った接続にだけ配る ---

    /** have は端末が持っている塊の版（キーは `端末ID/月`）。中継は版の違うものだけ `stats` で返す。 */
    @Serializable
    @SerialName("stats_get")
    data class StatsGet(
        val have: Map<String, Long> = emptyMap(),
    ) : RelayV2

    /** 自分の塊を書く。中継は送り手の端末 ID の塊にだけ書く。版の CAS。 */
    @Serializable
    @SerialName("stats_put")
    data class StatsPut(
        val requestId: String,
        val month: String,
        val expectVersion: Long,
        val doc: SealedDoc,
    ) : RelayV2

    @Serializable
    @SerialName("stats_ok")
    data class StatsOk(
        val requestId: String,
        val month: String,
        val version: Long,
    ) : RelayV2

    @Serializable
    @SerialName("stats_conflict")
    data class StatsConflict(
        val requestId: String,
        val month: String,
        val latest: StatsBlock? = null,
    ) : RelayV2

    /** stats_get の返事（何通かに分け、最後が done=true）と、ほかの端末が書いたときの配信（1 塊・done=true）。 */
    @Serializable
    @SerialName("stats")
    data class Stats(
        val blocks: List<StatsBlock> = emptyList(),
        val done: Boolean = true,
        /** 返事の上限で打ち切った（最後の通だけ true。端末は have を更新してもう一度 stats_get を送る）。 */
        val more: Boolean = false,
    ) : RelayV2

    // --- 再生を始める・引き取る ---

    @Serializable
    @SerialName("claim")
    data class Claim(
        val claimId: String,
        val yieldDoc: SealedDoc,
    ) : RelayV2

    @Serializable
    @SerialName("transfer")
    data class Transfer(
        val claimId: String,
        val basedOnVersion: Long,
        val yieldDoc: SealedDoc,
    ) : RelayV2

    @Serializable
    @SerialName("yield")
    data class YieldDelivery(
        val claimId: String,
        val yieldDoc: SealedDoc,
    ) : RelayV2

    @Serializable
    @SerialName("yielded")
    data class Yielded(
        val claimId: String,
        val expectVersion: Long,
        val doc: SealedDoc,
    ) : RelayV2

    /** 遠隔操作（命令の doc）。中継は書き手が送り主であることだけを確かめ、グループのほかの端末に配る。保存しない。 */
    @Serializable
    @SerialName("control")
    data class Control(
        val doc: SealedDoc,
    ) : RelayV2

    @Serializable
    @SerialName("release")
    data class Release(
        val claimId: String,
    ) : RelayV2

    @Serializable
    @SerialName("active_changed")
    data class ActiveChanged(
        val activeDeviceId: String?,
        val claimId: String? = null,
        val claimOrder: Long,
        /** transfer の途中（新しい端末の最初の書き込みを待っている）。 */
        val pendingOwner: String? = null,
    ) : RelayV2

    @Serializable
    @SerialName("pending_expired")
    data class PendingExpired(
        val claimId: String,
    ) : RelayV2

    @Serializable
    @SerialName("presence")
    data class Presence(
        val online: List<String>,
    ) : RelayV2

    // --- 加入（v1 と同じ手順、Hello・Confirm は不透明な JSON） ---

    @Serializable
    @SerialName("pairing_open")
    data class PairingOpen(
        val tokenHash: String,
    ) : RelayV2

    @Serializable
    @SerialName("pair_hello_in")
    data class PairHelloIn(
        val token: String,
        val hello: JsonElement,
    ) : RelayV2

    @Serializable
    @SerialName("pair_hello")
    data class PairHello(
        val tokenHash: String,
        val hello: JsonElement,
    ) : RelayV2

    @Serializable
    @SerialName("pair_confirm")
    data class PairConfirm(
        val tokenHash: String,
        val confirm: JsonElement,
    ) : RelayV2

    @Serializable
    @SerialName("pair_confirmed")
    data class PairConfirmed(
        val confirm: JsonElement,
    ) : RelayV2

    @Serializable
    @SerialName("error")
    data class Error(
        val code: String,
        val requestId: String? = null,
    ) : RelayV2

    companion object {
        const val AUTH_LABEL = "wave-relay-v2-auth"
        const val MAX_FRAME_CHARS = 1_200_000
        const val MAX_PAIR_FRAME_CHARS = 8 * 1024

        val json =
            Json {
                ignoreUnknownKeys = true
                classDiscriminator = "op"
                encodeDefaults = true
            }

        fun encode(message: RelayV2): String = json.encodeToString(serializer(), message)

        fun decode(text: String): RelayV2? = runCatching { json.decodeFromString(serializer(), text) }.getOrNull()
    }
}
