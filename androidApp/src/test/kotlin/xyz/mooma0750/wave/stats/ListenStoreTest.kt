package xyz.mooma0750.wave.stats

import java.io.File
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import xyz.mooma0750.wave.core.music.ArtistRef
import xyz.mooma0750.wave.core.music.Song
import xyz.mooma0750.wave.core.stats.ListenEntry
import xyz.mooma0750.wave.core.stats.ListenStats
import xyz.mooma0750.wave.handoff.v2.SyncRow

class ListenStoreTest {
    @get:Rule val folder = TemporaryFolder()

    private val song = Song("abc", "曲", listOf(ArtistRef("X", null)), null, 200, null)

    private fun open(dir: File) = ListenStore(dir, JdbcListenSql::open)

    private fun entry(
        id: String,
        at: Long,
        source: String = ListenStats.SOURCE_YOUTUBE_MUSIC,
        device: String = "dev",
    ) = ListenEntry(id, device, "v$id", "曲 $id", "X", null, 200, at, 100, source)

    @Test
    fun recordingAddsARowPerListenAndSurvivesReopening() =
        runBlocking {
            val dir = folder.newFolder()
            val store = open(dir)
            store.record(song, 31, 1_000)
            store.record(song, 40, 2_000)
            store.record(song, 40, 2_000) // 同じ ID は足さない
            val reopened = open(dir)
            assertEquals(listOf(31, 40), reopened.entries().map { it.listenedSeconds })
            assertEquals(store.deviceId(), reopened.deviceId())
            assertEquals(ListenStats.SOURCE_YOUTUBE_MUSIC, reopened.entries()[0].source)
            assertTrue(File(dir, "listens.db").exists())
        }

    @Test
    fun importSkipsKnownIdsAndNotifiesOnlyWhenSomethingChanged() =
        runBlocking {
            val store = open(folder.newFolder())
            var notified = 0
            store.onLocalChange = { notified++ }
            val e = ListenEntry("t1", "google-takeout", "v", "曲", "X", null, null, 5_000, 180, ListenStats.SOURCE_YOUTUBE_MUSIC)
            assertEquals(1, store.import(listOf(e)))
            assertEquals(0, store.import(listOf(e)))
            assertEquals(1, notified)
            assertEquals(1, store.removeWhere { it.id == "t1" })
            assertEquals(2, notified)
            assertEquals(0, store.entries().size)
        }

    @Test
    fun theJsonlLogIsMigratedOnceAndRenamed() =
        runBlocking {
            val dir = folder.newFolder()
            val json = kotlinx.serialization.json.Json
            val old = ListenEntry("s1", "spotify:ios", "spotify:a|b", "b", "a", null, null, 6_000, 200, ListenStats.SOURCE_SPOTIFY_IMPORT)
            File(dir, "listens.jsonl").writeText(
                json.encodeToString(ListenEntry.serializer(), old) + "\n" + json.encodeToString(ListenEntry.serializer(), entry("e2", 7_000)) + "\n{broken",
            )
            File(dir, "listen_device_id").writeText("olddevice\n")
            val store = open(dir)
            assertEquals("olddevice", store.deviceId())
            // 取り込み済みの Spotify の端末名のゆれはそろえる
            assertEquals(listOf("spotify:iOS", "dev"), store.entries().map { it.deviceId })
            assertFalse(File(dir, "listens.jsonl").exists())
            assertTrue(File(dir, "listens.jsonl.migrated").exists())
            // 2 回目は移さない（.migrated を戻しても、完了印があるので読まない）
            File(dir, "listens.jsonl.migrated").renameTo(File(dir, "listens.jsonl"))
            assertEquals(2, open(dir).entries().size)
        }

    @Test
    fun aMigrationThatDiedBeforeTheReadyMarkIsDoneAgain() {
        val dir = folder.newFolder()
        File(dir, "listens.jsonl").writeText(kotlinx.serialization.json.Json.encodeToString(ListenEntry.serializer(), entry("e1", 1_000)) + "\n")
        // 途中で落ちた DB: 表と一部の行だけがあり、完了印が無い
        val sql = JdbcListenSql.open(File(dir, "listens.db"))
        ListenDb(sql).also { db -> sql.exec("DELETE FROM meta WHERE key='ready'"); db.add(entry("partial", 9)) }
        val db = ListenDb(JdbcListenSql.open(File(dir, "listens.db")), File(dir, "listens.jsonl"), File(dir, "listen_device_id"))
        assertEquals(listOf("e1"), db.ownEntries().map { it.id })
        assertTrue(File(dir, "listens.jsonl.migrated").exists())
    }

    @Test
    fun statsUseOwnAndRemoteListensWithoutDuplicates() {
        val db = ListenDb(JdbcListenSql.open(File(folder.newFolder(), "listens.db")))
        db.add(entry("a", 1_000))
        db.replaceRemote("peer", "2026-01", listOf(entry("a", 1_000, device = "other"), entry("b", 2_000, device = "other")))
        val all = db.entries()
        assertEquals(listOf("a", "b"), all.map { it.id })
        assertEquals("dev", all[0].deviceId) // 同じ ID は自分のものを残す
        // 塊は丸ごと置き換える
        db.replaceRemote("peer", "2026-01", listOf(entry("c", 3_000, device = "other")))
        assertEquals(listOf("a", "c"), db.entries().map { it.id })
        assertEquals(1, db.ownCount())
    }

    @Test
    fun syncStateAndChangedMonthsRoundTrip() {
        val db = ListenDb(JdbcListenSql.open(File(folder.newFolder(), "listens.db")))
        db.add(entry("a", 1_767_225_600_000)) // 2026-01
        db.add(entry("b", 1_769_904_000_000)) // 2026-02
        assertEquals(setOf("2026-01", "2026-02"), db.takeChangedMonths().toSet())
        assertTrue(db.takeChangedMonths().isEmpty())
        assertEquals(listOf("2026-01", "2026-02"), db.ownMonths())
        assertEquals(listOf("a"), db.ownEntries("2026-01").map { it.id })
        db.setSync(SyncRow("me", "2026-01", 3, "h", "store", null))
        db.setSync(SyncRow("me", "2026-01", 4, "h2", "store", "m"))
        assertEquals(listOf(SyncRow("me", "2026-01", 4, "h2", "store", "m")), db.syncRows())
        db.forgetSync()
        assertTrue(db.syncRows().isEmpty())
        // 中継から復元した記録は、変更の印を付けない
        assertEquals(1, db.mergeOwn(listOf(entry("a", 1_767_225_600_000), entry("c", 1_767_225_601_000))))
        assertTrue(db.takeChangedMonths().isEmpty())
        // 全消去は、書いてあった月を「変わった」にする（空の塊で書き直すため）。ほかの端末の記録は残る
        db.replaceRemote("peer", "2026-01", listOf(entry("r", 5, device = "other")))
        db.clear()
        assertEquals(setOf("2026-01", "2026-02"), db.takeChangedMonths().toSet())
        assertEquals(0, db.ownCount())
        assertEquals(listOf("r"), db.entries().map { it.id })
    }

    @Test
    fun spotifyExtendedHistoryReplacesTheExportCopyNearby() {
        val db = ListenDb(JdbcListenSql.open(File(folder.newFolder(), "listens.db")))
        val export = ListenEntry("x1", "spotify:export", "spotify:s|a", "s", "a", null, null, 10_000, 200, ListenStats.SOURCE_SPOTIFY_IMPORT)
        val extended = ListenEntry("x2", "spotify:iOS", "spotify:s|a", "s", "a", null, null, 40_000, 200, ListenStats.SOURCE_SPOTIFY_IMPORT)
        assertEquals(1, db.importSpotify(listOf(export)))
        assertEquals(1, db.importSpotify(listOf(extended)))
        assertEquals(listOf("x2"), db.ownEntries().map { it.id })
        assertEquals(0, db.importSpotify(listOf(export)))
    }
}
