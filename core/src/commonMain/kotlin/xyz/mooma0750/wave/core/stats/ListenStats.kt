package xyz.mooma0750.wave.core.stats

import kotlinx.serialization.Serializable

/** 聴取ログの1件（ADR-0018 の 4）。聴いたと数える規則は ListenCounter（30秒か曲長の半分、シークは除く）。 */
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

enum class StatsPeriod { Week, Month, Year, All }

data class Ranked(
    val name: String,
    val sub: String?,
    val plays: Int,
    val seconds: Long,
    val key: String = "",
)

data class StatsSummary(
    val plays: Int,
    val seconds: Long,
    val distinctSongs: Int,
    val currentStreak: Int,
    val longestStreak: Int,
    val longestStart: Day?,
    val longestEnd: Day?,
    val topSongs: List<Ranked>,
    val topArtists: List<Ranked>,
    val byDevice: List<Ranked>,
    val bySource: List<Ranked>,
)

/** 暦の日付（1970-01-01 からの日数）。java.time に頼らず、common で使えるようにした。 */
data class Day(
    val epochDay: Long,
) : Comparable<Day> {
    override fun compareTo(other: Day): Int = epochDay.compareTo(other.epochDay)

    fun plusDays(n: Int): Day = Day(epochDay + n)

    /** 0 = 日曜日 … 6 = 土曜日 */
    val dayOfWeek: Int get() = (epochDay + 4).mod(7L).toInt()

    val year: Int get() = civil().first
    val month: Int get() = civil().second
    val dayOfMonth: Int get() = civil().third

    /** yyyyMMdd */
    val key: String get() = civil().let { (y, m, d) -> pad(y, 4) + pad(m, 2) + pad(d, 2) }

    override fun toString(): String = civil().let { (y, m, d) -> pad(y, 4) + "-" + pad(m, 2) + "-" + pad(d, 2) }

    private fun civil(): Triple<Int, Int, Int> {
        // Howard Hinnant の days_from_civil の逆
        val z = epochDay + 719468
        val era = z.floorDiv(146097L)
        val doe = z - era * 146097
        val yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365
        val y = yoe + era * 400
        val doy = doe - (365 * yoe + yoe / 4 - yoe / 100)
        val mp = (5 * doy + 2) / 153
        val d = (doy - (153 * mp + 2) / 5 + 1).toInt()
        val m = (if (mp < 10) mp + 3 else mp - 9).toInt()
        return Triple((if (m <= 2) y + 1 else y).toInt(), m, d)
    }

    companion object {
        private fun pad(
            n: Int,
            width: Int,
        ): String = n.toString().padStart(width, '0')

        fun of(
            year: Int,
            month: Int,
            day: Int,
        ): Day {
            val y = if (month <= 2) year - 1L else year.toLong()
            val era = y.floorDiv(400L)
            val yoe = y - era * 400
            val mp = (month + (if (month > 2) -3 else 9)).toLong()
            val doy = (153 * mp + 2) / 5 + day - 1
            val doe = yoe * 365 + yoe / 4 - yoe / 100 + doy
            return Day(era * 146097 + doe - 719468)
        }

        fun daysInMonth(
            year: Int,
            month: Int,
        ): Int = of(if (month == 12) year + 1 else year, if (month == 12) 1 else month + 1, 1).epochDay.let { (it - of(year, month, 1).epochDay).toInt() }
    }
}

/** 時間帯。指定の時刻での UTC からのずれ（ミリ秒）を返す。 */
fun interface Zone {
    fun offsetMs(utcMs: Long): Long

    /** その日の 0 時（この時間帯）の UTC ミリ秒。 */
    fun startOfDayMs(day: Day): Long = localToUtc(day.epochDay * DAY_MS)

    fun localToUtc(localMs: Long): Long = localMs - offsetMs(localMs - offsetMs(localMs))

    fun dayOf(utcMs: Long): Day = Day((utcMs + offsetMs(utcMs)).floorDiv(DAY_MS))

    companion object {
        const val DAY_MS = 86_400_000L
        val UTC = Zone { 0L }
    }
}

/** 統計の集計（画面に依らない。Windows の ListenStats.cs と同じ規則）。 */
object ListenStats {
    const val SOURCE_YOUTUBE_MUSIC = "ytm"
    const val SOURCE_RSS = "rss"
    const val SOURCE_SPOTIFY_IMPORT = "spotify-import"

    fun sourceOf(videoId: String): String = if (videoId.startsWith("ext:")) SOURCE_RSS else SOURCE_YOUTUBE_MUSIC

    fun summarize(
        all: List<ListenEntry>,
        period: StatsPeriod,
        nowMs: Long,
        zone: Zone,
        top: Int = 10,
    ): StatsSummary {
        val day = Zone.DAY_MS
        val since =
            when (period) {
                StatsPeriod.Week -> nowMs - 7 * day
                StatsPeriod.Month -> nowMs - 30 * day
                StatsPeriod.Year -> nowMs - 365 * day
                StatsPeriod.All -> Long.MIN_VALUE
            }
        return summarize(all, since, nowMs, nowMs, zone, top)
    }

    /** from の日の始まりから to の日の終わりまで（どちらも端末の時間帯の日付。両端を含む。逆順なら入れ替える）。 */
    fun summarize(
        all: List<ListenEntry>,
        from: Day,
        to: Day,
        nowMs: Long,
        zone: Zone,
        top: Int = 10,
    ): StatsSummary {
        val (since, until) = rangeMs(from, to, zone)
        return summarize(all, since, until, nowMs, zone, top)
    }

    fun rangeMs(
        from: Day,
        to: Day,
        zone: Zone,
    ): Pair<Long, Long> {
        val a = minOf(from, to)
        val b = maxOf(from, to)
        return zone.startOfDayMs(a) to zone.startOfDayMs(b.plusDays(1)) - 1
    }

    private fun summarize(
        all: List<ListenEntry>,
        since: Long,
        until: Long,
        nowMs: Long,
        zone: Zone,
        top: Int,
    ): StatsSummary {
        val inRange = all.filter { it.playedAtMs in since..until }
        val streaks = streaks(all, nowMs, zone)
        return StatsSummary(
            plays = inRange.size,
            seconds = inRange.sumOf { it.listenedSeconds.toLong() },
            distinctSongs = inRange.map { it.videoId }.distinct().size,
            currentStreak = streaks.current,
            longestStreak = streaks.longest,
            longestStart = streaks.longestStart,
            longestEnd = streaks.longestEnd,
            topSongs = rank(inRange, { it.videoId }, { it.title }, { it.artist }, top),
            topArtists = rank(inRange, { it.artist }, { it.artist }, { null }, top),
            byDevice = rank(inRange, { it.deviceId }, { it.deviceId }, { null }, top),
            bySource = rank(inRange, { it.source }, { it.source }, { null }, top),
        )
    }

    private fun rank(
        entries: List<ListenEntry>,
        key: (ListenEntry) -> String,
        name: (ListenEntry) -> String,
        sub: (ListenEntry) -> String?,
        top: Int,
    ): List<Ranked> =
        entries
            .groupBy(key)
            .map { (k, g) -> Ranked(name(g.first()), sub(g.first()), g.size, g.sumOf { it.listenedSeconds.toLong() }, k) }
            .sortedWith(compareByDescending<Ranked> { it.plays }.thenByDescending { it.seconds }.thenBy { it.name })
            .take(top)

    data class Streaks(
        val current: Int,
        val longest: Int,
        val longestStart: Day?,
        val longestEnd: Day?,
    )

    /** 連続して聴いた日数。今の連続は、今日（まだ聴いていなければ昨日）から遡って数える。 */
    fun streaks(
        all: List<ListenEntry>,
        nowMs: Long,
        zone: Zone,
    ): Streaks {
        val days = all.map { zone.dayOf(it.playedAtMs) }.distinct().sorted()
        if (days.isEmpty()) return Streaks(0, 0, null, null)
        var longest = 1
        var run = 1
        var runStart = days[0]
        var bestStart = days[0]
        var bestEnd = days[0]
        for (i in 1 until days.size) {
            if (days[i].epochDay - days[i - 1].epochDay == 1L) {
                run++
            } else {
                run = 1
                runStart = days[i]
            }
            if (run > longest) {
                longest = run
                bestStart = runStart
                bestEnd = days[i]
            }
        }
        val today = zone.dayOf(nowMs)
        val set = days.toHashSet()
        var cursor = if (today in set) today else today.plusDays(-1)
        var current = 0
        while (cursor in set) {
            current++
            cursor = cursor.plusDays(-1)
        }
        return Streaks(current, longest, bestStart, bestEnd)
    }
}
