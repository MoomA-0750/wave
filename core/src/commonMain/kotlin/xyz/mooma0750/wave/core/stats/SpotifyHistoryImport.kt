package xyz.mooma0750.wave.core.stats

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.longOrNull

/**
 * Spotify のデータのダウンロードの再生履歴を聴取ログへ取り込む（ADR-0018 の 5。Windows の SpotifyHistoryImport.cs と同じ規則）。
 * 拡張版（Streaming_History_Audio_*.json）と、通常のアカウントデータ（StreamingHistory_music_*.json）の両方を読む。
 * 聴いたと数えるのは 30 秒以上。ポッドキャストのエピソードと、シークレットモードの行は取り込まない。
 * ip_addr・conn_country・offline_timestamp は読まず、保存もしない。
 */
object SpotifyHistoryImport {
    const val DEVICE_PREFIX = "spotify:"
    private const val MIN_MS = 30_000L

    data class Result(
        val entries: List<ListenEntry>,
        val skipped: Int,
    )

    /** ファイル名が Spotify の再生履歴（音楽）か。 */
    fun isHistoryFile(name: String): Boolean {
        val n = name.substringAfterLast('/').substringAfterLast('\\')
        return (n.startsWith("Streaming_History_Audio_", ignoreCase = true) || n.startsWith("StreamingHistory_music_", ignoreCase = true)) && n.endsWith(".json", ignoreCase = true)
    }

    fun parse(json: String): Result {
        val root = runCatching { Json.parseToJsonElement(json) }.getOrNull() as? JsonArray ?: return Result(emptyList(), 0)
        val entries = mutableListOf<ListenEntry>()
        var skipped = 0
        val seen = HashMap<String, Int>()
        for (row in root) {
            val obj = row as? JsonObject ?: continue
            val extended = obj.containsKey("ts")
            val title = str(row, if (extended) "master_metadata_track_name" else "trackName")
            val artist = str(row, if (extended) "master_metadata_album_artist_name" else "artistName")
            val ms = (obj[if (extended) "ms_played" else "msPlayed"] as? JsonPrimitive)?.takeIf { !it.isString }?.longOrNull ?: 0L
            val stamp = Timestamps.parse(str(row, if (extended) "ts" else "endTime"))
            val incognito = extended && (obj["incognito_mode"] as? JsonPrimitive)?.content == "true"
            if (title == null || artist == null || ms < MIN_MS || stamp == null || incognito) {
                skipped++
                continue
            }
            val key = str(row, "spotify_track_uri") ?: "$artist|$title"
            // 通常版（分まで）と拡張版（秒まで）が重なる期間でも二重にならないよう、ID は曲の名前と「分」で作る
            val idKey = "${stamp / 60_000}:$artist|$title"
            val n = (seen[idKey] ?: 0) + 1
            seen[idKey] = n
            val platform = if (extended) str(row, "platform") else null
            entries +=
                ListenEntry(
                    "spotify:$idKey:$n", DEVICE_PREFIX + (if (!platform.isNullOrEmpty()) short(platform) else "export"), "spotify:$key", title, artist,
                    str(row, "master_metadata_album_album_name"), null, stamp, (ms / 1000).toInt(), ListenStats.SOURCE_SPOTIFY_IMPORT,
                )
        }
        return Result(entries, skipped)
    }

    /** "iOS 17.0 (iPhone14,2)"・"OS X 10.15.7 [x86 8]"・"ios" のような名前を、OS の表示名にそろえる。 */
    private fun short(platform: String): String {
        val p = platform.trim()
        val lower = p.lowercase()
        if (lower.startsWith("os x") || lower.startsWith("osx") || lower.startsWith("macos") || lower.startsWith("mac os")) return "macOS"
        if (lower.startsWith("ios")) return "iOS"
        if (lower.startsWith("windows")) return "Windows"
        if (lower.startsWith("android")) return "Android"
        if (lower.startsWith("linux")) return "Linux"
        if (lower.startsWith("cast")) return "Cast"
        val cut = p.indexOfFirst { it == ' ' || it == '(' || it == '/' }
        val name = if (cut > 0) p.substring(0, cut) else p
        return if (name.isNotEmpty()) name[0].uppercaseChar() + name.substring(1) else name
    }

    /** 取り込み済みの端末名（"spotify:OS"・"spotify:ios" など）を今の呼び名にそろえる。そろえ直し不要なら同じ値を返す。 */
    fun normalizeDevice(deviceId: String): String {
        if (!deviceId.startsWith(DEVICE_PREFIX)) return deviceId
        val rest = deviceId.substring(DEVICE_PREFIX.length)
        if (rest == "export") return deviceId
        return DEVICE_PREFIX + (if (rest == "OS") "macOS" else short(rest))
    }

    /**
     * Spotify の曲のリンク。曲の URI があればその曲（open.spotify.com/track/ID）、無ければ（通常版の書き出し）曲名とアーティストでの検索のリンク。
     */
    fun linkOf(
        videoId: String,
        title: String,
        artist: String,
    ): String {
        val marker = "spotify:track:"
        val i = videoId.indexOf(marker)
        if (i >= 0) {
            val id = videoId.substring(i + marker.length)
            if (id.isNotEmpty()) return "https://open.spotify.com/track/$id"
        }
        return "https://open.spotify.com/search/" + percentEncode("$title $artist")
    }

    private fun percentEncode(text: String): String =
        buildString {
            for (b in text.encodeToByteArray()) {
                val c = b.toInt() and 0xFF
                if ((c in 'A'.code..'Z'.code) || (c in 'a'.code..'z'.code) || (c in '0'.code..'9'.code) || c == '-'.code || c == '_'.code || c == '.'.code || c == '~'.code) {
                    append(c.toChar())
                } else {
                    append('%')
                    append("0123456789ABCDEF"[c shr 4])
                    append("0123456789ABCDEF"[c and 15])
                }
            }
        }

    private fun str(
        e: JsonElement,
        name: String,
    ): String? = ((e as? JsonObject)?.get(name) as? JsonPrimitive)?.takeIf { it.isString && it.content.isNotEmpty() }?.content
}
