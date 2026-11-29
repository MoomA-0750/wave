package xyz.mooma0750.wave.stats

import android.content.ContentResolver
import android.net.Uri
import android.provider.DocumentsContract
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.util.zip.ZipInputStream
import xyz.mooma0750.wave.core.stats.HistoryFiles

/** SAF で選ばれたファイル・フォルダ・ZIP から、履歴らしい JSON を探して取り込む。 */
class HistoryFileReader(
    private val resolver: ContentResolver,
    private val store: ListenStore,
) {
    data class Result(
        val google: Int,
        val spotify: Int,
        val files: Int,
        val failed: Boolean,
    )

    suspend fun import(
        files: List<Uri>,
        trees: List<Uri>,
    ): Result {
        var google = 0
        var spotify = 0
        var found = 0
        var failed = false

        suspend fun handle(
            name: String,
            text: String,
        ) {
            val (isSpotify, entries) = HistoryFiles.parse(name, text) ?: return
            found++
            if (isSpotify) spotify += store.importSpotify(entries) else google += store.import(entries)
        }
        try {
            for (uri in files) {
                val name = displayName(uri) ?: uri.lastPathSegment.orEmpty()
                if (name.endsWith(".zip", ignoreCase = true)) {
                    readZip(uri) { entryName, text -> handle(entryName, text) }
                } else {
                    // 選んだ JSON は、名前が履歴らしくなくても中身を見て決める（Windows と同じく .json は読む）
                    val text = resolver.openInputStream(uri)?.use { limited(it) } ?: continue
                    if (HistoryFiles.parse(name, text) != null) handle(name, text) else handle(guessName(text, name), text)
                }
            }
            for (tree in trees) walk(tree, DocumentsContract.getTreeDocumentId(tree)) { name, uri ->
                if (HistoryFiles.isHistoryName(name)) resolver.openInputStream(uri)?.use { limited(it) }?.let { handle(name, it) }
            }
        } catch (e: IOException) {
            failed = true
        } catch (e: SecurityException) {
            failed = true
        } catch (e: IllegalArgumentException) {
            failed = true
        }
        return Result(google, spotify, found, failed)
    }

    /** 名前から決められない JSON は、中身の形（配列の最初の行の項目）で Google か Spotify かを決める。 */
    private fun guessName(
        text: String,
        name: String,
    ): String {
        val head = text.take(2000)
        return when {
            head.contains("\"titleUrl\"") -> "watch-history.json"
            head.contains("\"master_metadata_track_name\"") -> "Streaming_History_Audio_x.json"
            head.contains("\"trackName\"") -> "StreamingHistory_music_x.json"
            else -> name
        }
    }

    private suspend fun readZip(
        uri: Uri,
        onEntry: suspend (String, String) -> Unit,
    ) {
        resolver.openInputStream(uri)?.use { raw ->
            ZipInputStream(raw).use { zip ->
                while (true) {
                    val entry = zip.nextEntry ?: break
                    if (entry.isDirectory || !HistoryFiles.isHistoryName(entry.name)) continue
                    onEntry(entry.name, limited(zip))
                }
            }
        }
    }

    private suspend fun walk(
        tree: Uri,
        parentId: String,
        onFile: suspend (String, Uri) -> Unit,
    ) {
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, parentId)
        val rows = mutableListOf<Triple<String, String, String>>()
        resolver
            .query(
                children,
                arrayOf(DocumentsContract.Document.COLUMN_DOCUMENT_ID, DocumentsContract.Document.COLUMN_DISPLAY_NAME, DocumentsContract.Document.COLUMN_MIME_TYPE),
                null,
                null,
                null,
            )?.use { c -> while (c.moveToNext()) rows += Triple(c.getString(0), c.getString(1).orEmpty(), c.getString(2).orEmpty()) }
        for ((id, name, mime) in rows) {
            if (mime == DocumentsContract.Document.MIME_TYPE_DIR) {
                walk(tree, id, onFile)
            } else {
                onFile(name, DocumentsContract.buildDocumentUriUsingTree(tree, id))
            }
        }
    }

    private fun displayName(uri: Uri): String? =
        resolver.query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }

    private fun limited(input: java.io.InputStream): String {
        val out = ByteArrayOutputStream()
        val buffer = ByteArray(64 * 1024)
        var total = 0L
        while (true) {
            val n = input.read(buffer)
            if (n < 0) break
            total += n
            if (total > MAX_BYTES) throw IOException("too large")
            out.write(buffer, 0, n)
        }
        return out.toString(Charsets.UTF_8.name())
    }

    private companion object {
        const val MAX_BYTES = 300L * 1024 * 1024
    }
}
