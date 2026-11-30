package xyz.mooma0750.wave.relay

import io.ktor.server.cio.CIO
import io.ktor.server.engine.embeddedServer
import xyz.mooma0750.wave.relay.v2.HouseholdStore
import xyz.mooma0750.wave.relay.v2.RelayV2Config
import xyz.mooma0750.wave.relay.v2.relayV2Module
import java.io.File

/**
 * 環境変数:
 * - WAVE_RELAY_PROTOCOL: `v2` であること（必須）。v1 は消した（2026-10-14）。v1 のコンテナが新しい配布物で起き直したときに、
 *   v1 の登録ファイルをグループのファイルとして読みにいかず、はっきり止まるように残している
 * - WAVE_RELAY_HOST: 署名の対象に入れるホスト名（例 <tailnet のホスト>:<ポート>。端末の wave.relayV2Host と同じ値）
 * - WAVE_RELAY_DATA: グループ（鎖・最新の状態・storeId）を保存するファイル（Docker のボリューム）
 * - WAVE_RELAY_BOOTSTRAP_KEYS: グループを作れる端末の署名公開鍵（base64url の SPKI、カンマ区切り）
 * - WAVE_RELAY_STATS_MAX_BLOCK / _MAX_GROUP / _RATE: 統計の塊の上限（1 回の暗号文の文字数・1 グループの合計の文字数・端末ごとの 1 分あたりの書き込み回数。ADR-0018）
 * - WAVE_RELAY_PORT: 待ち受けのポート（既定 8791）。tailscale serve からだけ届くよう 127.0.0.1 に置く
 *
 * 引数 `household-reset [グループ ID]`: グループ（鎖・状態・統計）を消す。storeId は残す（L-13。アプリからは消せない）。中継を止めてから打つ
 */
fun main(args: Array<String>) {
    val protocol = System.getenv("WAVE_RELAY_PROTOCOL")
    require(protocol == "v2") { "WAVE_RELAY_PROTOCOL=v2 を設定すること（v1 の中継は消した。値: ${protocol ?: "なし"}）" }
    val data = File(System.getenv("WAVE_RELAY_DATA") ?: "relay-household.json")
    if (args.firstOrNull() == "household-reset") {
        println(HouseholdStore.reset(data, args.getOrNull(1)))
        return
    }
    val host = System.getenv("WAVE_RELAY_HOST") ?: error("WAVE_RELAY_HOST")
    val bootstrap = System.getenv("WAVE_RELAY_BOOTSTRAP_KEYS").orEmpty().split(',').map { it.trim() }.filter { it.isNotEmpty() }
    val port = System.getenv("WAVE_RELAY_PORT")?.toIntOrNull() ?: 8791
    val bind = System.getenv("WAVE_RELAY_BIND") ?: "127.0.0.1"
    val defaults = HouseholdStore.StatsLimits()
    val limits =
        HouseholdStore.StatsLimits(
            System.getenv("WAVE_RELAY_STATS_MAX_BLOCK")?.toIntOrNull() ?: defaults.maxBlockChars,
            System.getenv("WAVE_RELAY_STATS_MAX_GROUP")?.toLongOrNull() ?: defaults.maxGroupChars,
            System.getenv("WAVE_RELAY_STATS_RATE")?.toIntOrNull() ?: defaults.ratePerMinute,
        )
    val store = HouseholdStore(data, bootstrap, limits = limits)
    println("relay-v2 starting members=${store.members().size}")
    embeddedServer(CIO, port = port, host = bind) { relayV2Module(RelayV2Config(host, store)) }.start(wait = true)
}
