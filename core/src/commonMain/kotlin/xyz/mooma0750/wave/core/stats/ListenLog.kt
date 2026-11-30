package xyz.mooma0750.wave.core.stats

import kotlin.math.abs

/** 聴取ログの取り込み・上限の規則（Windows の ListenStore.cs と同じ。保存は各 OS が持つ）。 */
object ListenLog {
    const val LIMIT = 300_000
    private const val SPOTIFY_WINDOW_MS = 120_000L
    private const val SPOTIFY_EXPORT = "spotify:export"

    /** 外から来た記録を足す（同じ ID は足さない）。時刻順に並べ、上限を超えた古い方を捨てる。足した件数も返す。 */
    fun merge(
        current: List<ListenEntry>,
        incoming: List<ListenEntry>,
    ): Pair<List<ListenEntry>, Int> {
        val known = current.mapTo(HashSet()) { it.id }
        val fresh = incoming.filter { known.add(it.id) }
        if (fresh.isEmpty()) return current to 0
        return (current + fresh).sortedBy { it.playedAtMs }.takeLast(LIMIT) to fresh.size
    }

    /**
     * Spotify の履歴を足す。通常版（endTime が分まで）と拡張版（秒まで）は同じ再生を別の時刻の形で持つので、
     * 同じ曲が 2 分以内にあれば同じ再生とみなす。重なったときは、端末名の付いた拡張版を残す。
     */
    fun mergeSpotify(
        current: List<ListenEntry>,
        incoming: List<ListenEntry>,
    ): Pair<List<ListenEntry>, Int> {
        val (drop, fresh) = planSpotify(current, incoming)
        val base = if (drop.isEmpty()) current else current.filter { it.id !in drop }
        val (merged, added) = merge(base, fresh)
        // 拡張版で置き換えた分は、足した件数には数えるが、減った分は別に返さない
        return merged to added
    }

    /**
     * [mergeSpotify] の計画だけ（保存が SQLite の端末は、全件を読まずに差分だけ書くために使う）。
     * current は自分の記録のうち Spotify の取り込み分（それ以外が混じっていてもよい）。返すのは、消す記録の ID と、足す記録。
     */
    fun planSpotify(
        current: List<ListenEntry>,
        incoming: List<ListenEntry>,
    ): Pair<Set<String>, List<ListenEntry>> {
        fun k(e: ListenEntry) = e.title + "\u0001" + e.artist
        val byKey = HashMap<String, MutableList<ListenEntry>>()
        for (e in current) if (e.source == ListenStats.SOURCE_SPOTIFY_IMPORT) byKey.getOrPut(k(e)) { mutableListOf() } += e
        val drop = HashSet<String>()
        val fresh = mutableListOf<ListenEntry>()
        val known = current.mapTo(HashSet()) { it.id }
        for (e in incoming) {
            if (e.id in known) continue
            val near = byKey[k(e)]?.firstOrNull { abs(it.playedAtMs - e.playedAtMs) <= SPOTIFY_WINDOW_MS && it.id !in drop }
            if (near != null) {
                if (near.deviceId == SPOTIFY_EXPORT && e.deviceId != SPOTIFY_EXPORT) drop += near.id else continue
            }
            fresh += e
        }
        return drop to fresh
    }
}
