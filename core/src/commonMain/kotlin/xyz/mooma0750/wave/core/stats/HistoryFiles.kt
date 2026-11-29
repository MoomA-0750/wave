package xyz.mooma0750.wave.core.stats

/** 取り込みの窓に置かれた・選ばれたファイルのうち、履歴らしいものを見分けて読む（Windows の StatsPage.Candidates と同じ判定）。 */
object HistoryFiles {
    private const val TAKEOUT_NAME = "watch-history.json"

    /** ZIP の中・フォルダの中で、読む対象か（Google の視聴履歴か、Spotify の再生履歴）。 */
    fun isHistoryName(name: String): Boolean = name.endsWith(TAKEOUT_NAME, ignoreCase = true) || SpotifyHistoryImport.isHistoryFile(name)

    data class Imported(
        val google: List<ListenEntry>,
        val spotify: List<ListenEntry>,
        /** 履歴のファイルとして読んだ数。 */
        val files: Int,
    )

    /** 1 ファイルの中身を、名前に応じて読む。履歴の名前でなければ null。 */
    fun parse(
        name: String,
        text: String,
    ): Pair<Boolean, List<ListenEntry>>? =
        when {
            name.endsWith(TAKEOUT_NAME, ignoreCase = true) -> false to TakeoutImport.parse(text).entries
            SpotifyHistoryImport.isHistoryFile(name) -> true to SpotifyHistoryImport.parse(text).entries
            else -> null
        }
}
