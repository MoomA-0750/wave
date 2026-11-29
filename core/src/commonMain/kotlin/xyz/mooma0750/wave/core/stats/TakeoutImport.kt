package xyz.mooma0750.wave.core.stats

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/**
 * Google の「データのダウンロード」（Takeout）の YouTube の視聴履歴（watch-history.json）を聴取ログへ取り込む。
 * 時刻は正確（ISO 8601）。YouTube Music の再生（header が YouTube Music、または music.youtube.com の URL）だけを取り、
 * 聴いた秒数は分からないので 180 秒とみなす。広告・コミュニティ投稿など動画でない項目は飛ばす。
 */
object TakeoutImport {
    const val DEVICE_ID = "google-takeout"
    private const val UNKNOWN_SECONDS = 180
    private val videoId = Regex("""[?&]v=([\w-]{11})""")
    private val titleSuffix = Regex("""(\s*を視聴しました$|^Watched\s+)""")

    data class Result(
        val entries: List<ListenEntry>,
        val skipped: Int,
    )

    fun parse(json: String): Result {
        val root = runCatching { Json.parseToJsonElement(json) }.getOrNull() as? JsonArray ?: return Result(emptyList(), 0)
        val entries = mutableListOf<ListenEntry>()
        var skipped = 0
        val seen = HashMap<String, Int>()
        for (item in root) {
            val header = str(item, "header")
            val url = str(item, "titleUrl")
            var title = str(item, "title")
            val video = url?.let { videoId.find(it)?.groupValues?.get(1) }
            val music = header == "YouTube Music" || url?.contains("music.youtube.com") == true
            val at = Timestamps.parse(str(item, "time"))
            if (!music || video == null || title == null || at == null) {
                skipped++
                continue
            }
            title = titleSuffix.replace(title, "").trim()
            var artist = ((item as? JsonObject)?.get("subtitles") as? JsonArray)?.firstOrNull()?.let { str(it, "name") } ?: ""
            if (artist.endsWith(" - Topic")) artist = artist.dropLast(8)
            val key = "$video:$at"
            val n = (seen[key] ?: 0) + 1
            seen[key] = n
            entries += ListenEntry("tko:$video:$at:$n", DEVICE_ID, video, title, artist, null, null, at, UNKNOWN_SECONDS, ListenStats.SOURCE_YOUTUBE_MUSIC)
        }
        return Result(entries, skipped)
    }

    internal fun str(
        e: JsonElement,
        name: String,
    ): String? = ((e as? JsonObject)?.get(name) as? JsonPrimitive)?.takeIf { it.isString }?.content
}
