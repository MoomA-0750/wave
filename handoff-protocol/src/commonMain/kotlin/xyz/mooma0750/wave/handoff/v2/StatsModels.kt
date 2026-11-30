package xyz.mooma0750.wave.handoff.v2

import kotlinx.serialization.Serializable

/**
 * 聴取ログの 1 件（ADR-0018 の 4）。端末の保存の形であり、中継の塊の本文（[StatsBody]）の項目でもある。
 * 聴いたと数える規則は core の ListenCounter（30 秒か曲長の半分、シークは除く）。
 */
@Serializable
data class ListenEntry(
    val id: String,
    val deviceId: String,
    val videoId: String,
    val title: String,
    val artist: String,
    val album: String? = null,
    val durationSeconds: Int? = null,
    val playedAtMs: Long,
    val listenedSeconds: Int,
    val source: String,
)

/** 聴取ログの塊の本文（暗号化する側）。month は塊のキー（`YYYY-MM[.N]`）と同じでなければ取り込まない。 */
@Serializable
data class StatsBody(
    val v: Int = 1,
    val month: String,
    val entries: List<ListenEntry>,
)
