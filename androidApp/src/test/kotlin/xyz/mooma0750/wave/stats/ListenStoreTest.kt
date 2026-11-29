package xyz.mooma0750.wave.stats

import java.io.File
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import xyz.mooma0750.wave.core.music.ArtistRef
import xyz.mooma0750.wave.core.music.Song
import xyz.mooma0750.wave.core.stats.ListenEntry
import xyz.mooma0750.wave.core.stats.ListenStats

class ListenStoreTest {
    @get:Rule val folder = TemporaryFolder()

    private val song = Song("abc", "曲", listOf(ArtistRef("X", null)), null, 200, null)

    @Test
    fun recordingAppendsOneLinePerListenAndSurvivesReopening() =
        runBlocking {
            val dir = folder.newFolder()
            val store = ListenStore(dir)
            store.record(song, 31, 1_000)
            store.record(song, 40, 2_000)
            // 再生のたびに全体を書き直さず、1 行ずつ足している
            assertEquals(2, File(dir, "listens.jsonl").readLines().size)
            val reopened = ListenStore(dir)
            assertEquals(listOf(31, 40), reopened.entries().map { it.listenedSeconds })
            assertEquals(store.deviceId(), reopened.deviceId())
            assertEquals(ListenStats.SOURCE_YOUTUBE_MUSIC, reopened.entries()[0].source)
        }

    @Test
    fun importSkipsKnownIdsAndSpotifyDeviceNamesAreNormalizedOnLoad() =
        runBlocking {
            val dir = folder.newFolder()
            val store = ListenStore(dir)
            val e = ListenEntry("t1", "google-takeout", "v", "曲", "X", null, null, 5_000, 180, ListenStats.SOURCE_YOUTUBE_MUSIC)
            assertEquals(1, store.import(listOf(e)))
            assertEquals(0, store.import(listOf(e)))
            val old = ListenEntry("s1", "spotify:ios", "spotify:a|b", "b", "a", null, null, 6_000, 200, ListenStats.SOURCE_SPOTIFY_IMPORT)
            File(dir, "listens.jsonl").appendText(kotlinx.serialization.json.Json.encodeToString(ListenEntry.serializer(), old) + "\n")
            val reopened = ListenStore(dir)
            assertTrue(reopened.entries().any { it.id == "s1" && it.deviceId == "spotify:iOS" })
            assertEquals(1, reopened.removeWhere { it.id == "s1" })
            assertEquals(1, ListenStore(dir).entries().size)
        }
}
