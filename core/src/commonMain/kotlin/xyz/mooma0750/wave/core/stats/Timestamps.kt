package xyz.mooma0750.wave.core.stats

/** ISO 8601 風の時刻（「2025-03-01T10:00:00.000Z」「2025-11-23 08:12」など。オフセットが無ければ UTC）を UTC ミリ秒にする。読めなければ null。 */
internal object Timestamps {
    private val pattern = Regex("""^\s*(\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2})(?::(\d{2})(?:[.,]\d+)?)?\s*(Z|[+-]\d{2}:?\d{2})?\s*$""")

    fun parse(text: String?): Long? {
        val m = pattern.matchEntire(text ?: return null) ?: return null
        val g = m.groupValues
        val month = g[2].toInt()
        val day = g[3].toInt()
        val hour = g[4].toInt()
        val minute = g[5].toInt()
        val second = g[6].ifEmpty { "0" }.toInt()
        if (month !in 1..12 || day !in 1..31 || hour > 23 || minute > 59 || second > 60) return null
        val offset =
            g[7].let { z ->
                if (z.isEmpty() || z == "Z") {
                    0L
                } else {
                    val sign = if (z[0] == '-') -1 else 1
                    val digits = z.drop(1).replace(":", "")
                    sign * (digits.take(2).toLong() * 60 + digits.drop(2).toLong()) * 60_000
                }
            }
        val local = Day.of(g[1].toInt(), month, day).epochDay * Zone.DAY_MS + ((hour * 60L + minute) * 60 + second) * 1000
        return local - offset
    }
}
