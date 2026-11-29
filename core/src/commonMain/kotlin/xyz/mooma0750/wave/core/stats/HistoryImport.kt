package xyz.mooma0750.wave.core.stats

import xyz.mooma0750.wave.core.music.Feed
import xyz.mooma0750.wave.core.music.HistorySection

/**
 * YouTube Music の再生履歴（全端末ぶん）を聴取ログに取り込む（Windows の HistoryImport.cs と同じ規則）。履歴の区切りは「今日」「昨日」「今週」のように大まかなので、
 * 日付は区切りから決める（今日・昨日・曜日は正確、今週・先週・月・年は区切りの真ん中あたり）。聴いた秒数は曲の長さ（分からなければ 180 秒）。
 * この端末が自分で記録した同じ曲の同じ日は、二重に数えないよう取り込まない。
 */
object HistoryImport {
    const val DEVICE_ID = "youtube-history"
    private const val UNKNOWN_SECONDS = 180

    private val weekdays = listOf("日曜日", "月曜日", "火曜日", "水曜日", "木曜日", "金曜日", "土曜日")
    private val weekdaysEn = listOf("Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday")
    private val monthDay = Regex("""^(\d{1,2})月(\d{1,2})日$""")
    private val monthOnly = Regex("""^(\d{1,2})月$""")
    private val yearOnly = Regex("""^(\d{4})年?$""")

    /** 区切りの題から日付を決める。決められなければ null。 */
    fun dayOf(
        title: String?,
        today: Day,
    ): Day? {
        if (title.isNullOrBlank()) return null
        val t = title.trim()
        if (t == "今日" || t == "Today") return today
        if (t == "昨日" || t == "Yesterday") return today.plusDays(-1)
        for (i in 0 until 7) {
            if (t == weekdays[i] || t.equals(weekdaysEn[i], ignoreCase = true)) {
                val back = (today.dayOfWeek - i + 7) % 7
                return today.plusDays(-(if (back == 0) 7 else back))
            }
        }
        when (t) {
            "今週", "This week" -> return today.plusDays(-3)
            "先週", "Last week" -> return today.plusDays(-10)
            "今月", "This month" -> return today.plusDays(-14)
            "先月", "Last month" -> return today.plusDays(-45)
        }
        monthDay.matchEntire(t)?.let { return nearest(today, it.groupValues[1].toInt(), it.groupValues[2].toInt()) }
        monthOnly.matchEntire(t)?.let { return nearest(today, it.groupValues[1].toInt(), 15) }
        yearOnly.matchEntire(t)?.let {
            val y = it.groupValues[1].toInt()
            if (y in 2005..2100) {
                val year = minOf(y, today.year)
                return Day.of(year, if (y == today.year) minOf(today.month, 6) else 6, 15)
            }
        }
        return null
    }

    private fun nearest(
        today: Day,
        month: Int,
        day: Int,
    ): Day? {
        if (month !in 1..12 || day < 1 || day > Day.daysInMonth(2024, month)) return null
        val year = today.year
        val d = Day.of(year, month, minOf(day, Day.daysInMonth(year, month)))
        return if (d > today) Day.of(year - 1, month, minOf(day, Day.daysInMonth(year - 1, month))) else d
    }

    fun toEntries(
        sections: List<HistorySection>,
        nowMs: Long,
        zone: Zone,
        existing: List<ListenEntry>,
    ): List<ListenEntry> {
        val today = zone.dayOf(nowMs)
        val own = existing.filter { it.deviceId != DEVICE_ID }.map { it.videoId to zone.dayOf(it.playedAtMs).key }.toHashSet()
        val result = mutableListOf<ListenEntry>()
        val seen = HashMap<String, Int>()
        for (section in sections) {
            val day = dayOf(section.title, today) ?: continue
            val key = day.key
            for (song in section.songs) {
                if (Feed.isExternal(song.videoId) || song.isLive) continue
                if ((song.videoId to key) in own) continue
                val n = (seen["${song.videoId}:$key"] ?: 0) + 1
                seen["${song.videoId}:$key"] = n
                val at = zone.localToUtc(day.epochDay * Zone.DAY_MS + 12 * 3_600_000L)
                result +=
                    ListenEntry(
                        "yth:${song.videoId}:$key:$n", DEVICE_ID, song.videoId, song.title, song.artistsText, song.album?.title,
                        song.durationSeconds, at, song.durationSeconds ?: UNKNOWN_SECONDS, ListenStats.SOURCE_YOUTUBE_MUSIC,
                    )
            }
        }
        return result
    }
}
