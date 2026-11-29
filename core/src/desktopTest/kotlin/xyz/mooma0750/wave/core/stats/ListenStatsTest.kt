package xyz.mooma0750.wave.core.stats

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import xyz.mooma0750.wave.core.music.AlbumRef
import xyz.mooma0750.wave.core.music.ArtistRef
import xyz.mooma0750.wave.core.music.HistorySection
import xyz.mooma0750.wave.core.music.Song

/** Windows の ListenStatsTests と同じ内容（集計・連続日数・端末別・取り込みの解析）。 */
class ListenStatsTest {
    // 2026-11-29 12:00 UTC（日曜日）
    private val today = Day.of(2026, 11, 29)
    private val now = today.epochDay * Zone.DAY_MS + 12 * 3_600_000L

    private fun e(
        id: String,
        video: String,
        artist: String,
        daysAgo: Int,
        seconds: Int = 200,
        device: String = "d1",
    ) = ListenEntry(id, device, video, "曲$video", artist, null, 200, now - daysAgo * Zone.DAY_MS, seconds, ListenStats.SOURCE_YOUTUBE_MUSIC)

    @Test
    fun countsPlaysTimeAndRanksByPlays() {
        val all = listOf(e("1", "a", "X", 0), e("2", "a", "X", 1), e("3", "b", "Y", 1, 100), e("4", "c", "Y", 40))
        val week = ListenStats.summarize(all, StatsPeriod.Week, now, Zone.UTC)
        assertEquals(3, week.plays)
        assertEquals(500L, week.seconds)
        assertEquals(2, week.distinctSongs)
        assertEquals("曲a", week.topSongs[0].name)
        assertEquals("X", week.topArtists[0].name)
        assertEquals(4, ListenStats.summarize(all, StatsPeriod.All, now, Zone.UTC).plays)
    }

    @Test
    fun customRangeIncludesBothEndDaysAndSwapsWhenReversed() {
        val all = listOf(e("1", "a", "X", 0), e("2", "b", "X", 2), e("3", "c", "X", 3), e("4", "d", "X", 5))
        val from = today.plusDays(-3)
        val to = today.plusDays(-2)
        assertEquals(2, ListenStats.summarize(all, from, to, now, Zone.UTC).plays)
        assertEquals(2, ListenStats.summarize(all, to, from, now, Zone.UTC).plays)
    }

    @Test
    fun streakCountsBackFromTodayOrYesterday() {
        val all = listOf(e("1", "a", "X", 0), e("2", "a", "X", 1), e("3", "a", "X", 2), e("4", "a", "X", 5), e("5", "a", "X", 6), e("6", "a", "X", 7), e("7", "a", "X", 8))
        val s0 = ListenStats.streaks(all, now, Zone.UTC)
        assertEquals(3 to 4, s0.current to s0.longest)
        val s1 = ListenStats.streaks(all.drop(1), now, Zone.UTC)
        assertEquals(2 to 4, s1.current to s1.longest)
        assertEquals(s1.longest.toLong(), s1.longestEnd!!.epochDay - s1.longestStart!!.epochDay + 1)
        val s2 = ListenStats.streaks(emptyList(), now, Zone.UTC)
        assertEquals(0 to 0, s2.current to s2.longest)
    }

    @Test
    fun splitsByDeviceAndSource() {
        val all = listOf(e("1", "a", "X", 0, device = "d1"), e("2", "a", "X", 0, device = "d2"), e("3", "a", "X", 0, device = "d2"))
        val s = ListenStats.summarize(all, StatsPeriod.Week, now, Zone.UTC)
        assertEquals("d2" to 2, s.byDevice[0].name to s.byDevice[0].plays)
        assertEquals(ListenStats.SOURCE_RSS, ListenStats.sourceOf("ext:https://x"))
    }

    @Test
    fun streakFollowsTheZone() {
        // 日本時間（+9h）だと UTC 20:00 は翌日
        val jst = Zone { 9 * 3_600_000L }
        val at = Day.of(2026, 11, 28).epochDay * Zone.DAY_MS + 20 * 3_600_000L
        assertEquals(Day.of(2026, 11, 29), jst.dayOf(at))
        assertEquals(Day.of(2026, 11, 28), Zone.UTC.dayOf(at))
        assertEquals(Day.of(2026, 11, 28).epochDay * Zone.DAY_MS - 9 * 3_600_000L, jst.startOfDayMs(Day.of(2026, 11, 28)))
    }

    @Test
    fun dayArithmeticRoundTrips() {
        assertEquals("2026-11-29", today.toString())
        assertEquals(0, today.dayOfWeek)
        assertEquals(29, Day.daysInMonth(2024, 2))
        assertEquals(Day.of(2024, 3, 1), Day.of(2024, 2, 29).plusDays(1))
        assertEquals("20261129", today.key)
    }

    @Test
    fun historyDaysAreResolvedFromSectionTitles() {
        assertEquals(today, HistoryImport.dayOf("今日", today))
        assertEquals(today.plusDays(-1), HistoryImport.dayOf("昨日", today))
        assertEquals(Day.of(2026, 11, 27), HistoryImport.dayOf("金曜日", today))
        assertEquals(Day.of(2026, 11, 22), HistoryImport.dayOf("日曜日", today))
        assertEquals(Day.of(2026, 10, 15), HistoryImport.dayOf("10月", today))
        assertEquals(Day.of(2025, 12, 15), HistoryImport.dayOf("12月", today))
        assertNull(HistoryImport.dayOf("おすすめ", today))
    }

    @Test
    fun historyImportSkipsWhatThisDeviceAlreadyRecordedTheSameDay() {
        fun song(id: String) = Song(id, "曲$id", listOf(ArtistRef("X", null)), null, 200, null)
        val sections = listOf(HistorySection("今日", listOf(song("a"), song("b"), song("b"))))
        val entries = HistoryImport.toEntries(sections, now, Zone.UTC, listOf(e("1", "a", "X", 0)))
        assertEquals(listOf("yth:b:20261129:1", "yth:b:20261129:2"), entries.map { it.id })
    }

    @Test
    fun takeoutKeepsOnlyYouTubeMusicWatchesWithTheirExactTimes() {
        val json =
            """
            [
              {"header":"YouTube Music","title":"Watched 曲A","titleUrl":"https://music.youtube.com/watch?v=abcdefghijk","subtitles":[{"name":"X - Topic"}],"time":"2025-03-01T10:00:00.000Z"},
              {"header":"YouTube","title":"動画を視聴しました","titleUrl":"https://www.youtube.com/watch?v=zzzzzzzzzzz","time":"2025-03-01T11:00:00.000Z"},
              {"header":"YouTube Music","title":"曲B を視聴しました","titleUrl":"https://music.youtube.com/watch?v=bbbbbbbbbbb","time":"2025-03-02T10:00:00.000Z"}
            ]
            """.trimIndent()
        val r = TakeoutImport.parse(json)
        assertEquals(2, r.entries.size)
        assertEquals(1, r.skipped)
        assertEquals("曲A" to "X", r.entries[0].title to r.entries[0].artist)
        assertEquals("曲B", r.entries[1].title)
        assertEquals(Day.of(2025, 3, 1).epochDay * Zone.DAY_MS + 10 * 3_600_000L, r.entries[0].playedAtMs)
    }

    @Test
    fun spotifyExtendedHistoryKeepsLongEnoughNonPrivateRowsAndNoIp() {
        val json =
            """
            [
              {"ts":"2024-05-01T10:00:00Z","platform":"iOS 17.0 (iPhone14,2)","ms_played":200000,"conn_country":"JP","ip_addr":"1.2.3.4","master_metadata_track_name":"曲A","master_metadata_album_artist_name":"X","master_metadata_album_album_name":"Al","spotify_track_uri":"spotify:track:1","incognito_mode":false},
              {"ts":"2024-05-01T11:00:00Z","platform":"iOS","ms_played":10000,"master_metadata_track_name":"短い","master_metadata_album_artist_name":"X","spotify_track_uri":"spotify:track:2","incognito_mode":false},
              {"ts":"2024-05-01T12:00:00Z","platform":"iOS","ms_played":200000,"master_metadata_track_name":"秘密","master_metadata_album_artist_name":"X","spotify_track_uri":"spotify:track:3","incognito_mode":true},
              {"ts":"2024-05-01T13:00:00Z","platform":"iOS","ms_played":200000,"master_metadata_track_name":null,"master_metadata_album_artist_name":null,"episode_name":"ep","spotify_track_uri":null,"incognito_mode":false}
            ]
            """.trimIndent()
        val r = SpotifyHistoryImport.parse(json)
        val e = r.entries.single()
        assertEquals(3, r.skipped)
        assertEquals(listOf("曲A", "X", "Al", "spotify:iOS", 200), listOf(e.title, e.artist, e.album, e.deviceId, e.listenedSeconds))
        assertFalse(e.toString().contains("1.2.3.4"))
    }

    @Test
    fun spotifyAccountDataHistoryIsReadToo() {
        val json = """[{"endTime":"2025-11-23 08:12","artistName":"Y","trackName":"曲B","msPlayed":180000},{"endTime":"2025-11-23 08:20","artistName":"Y","trackName":"飛ばした","msPlayed":3000}]"""
        val r = SpotifyHistoryImport.parse(json)
        assertEquals(1, r.entries.size)
        assertEquals("spotify:export" to ListenStats.SOURCE_SPOTIFY_IMPORT, r.entries[0].deviceId to r.entries[0].source)
        assertTrue(SpotifyHistoryImport.isHistoryFile("Spotify Account Data/StreamingHistory_music_0.json"))
        assertFalse(SpotifyHistoryImport.isHistoryFile("YourLibrary.json"))
        assertEquals("spotify:macOS", SpotifyHistoryImport.normalizeDevice("spotify:OS"))
        assertEquals("spotify:iOS", SpotifyHistoryImport.normalizeDevice("spotify:ios"))
    }

    @Test
    fun spotifyOverlapKeepsTheExtendedRowAndTheLogIsCapped() {
        val a = SpotifyHistoryImport.parse("""[{"endTime":"2025-11-23 08:12","artistName":"Y","trackName":"曲B","msPlayed":180000}]""").entries
        val b = SpotifyHistoryImport.parse("""[{"ts":"2025-11-23T08:13:40Z","platform":"ios","ms_played":180000,"master_metadata_track_name":"曲B","master_metadata_album_artist_name":"Y","spotify_track_uri":"spotify:track:9","incognito_mode":false}]""").entries
        val (first, n1) = ListenLog.mergeSpotify(emptyList(), a)
        assertEquals(1, n1)
        val (second, n2) = ListenLog.mergeSpotify(first, b)
        assertEquals(1, n2)
        assertEquals(listOf("spotify:iOS"), second.map { it.deviceId })
        assertEquals(second, ListenLog.mergeSpotify(second, a).first) // 通常版を後から入れても足されない
        val many = (0 until ListenLog.LIMIT + 5).map { e("m$it", "a", "X", 0).copy(playedAtMs = it.toLong()) }
        assertEquals(ListenLog.LIMIT, ListenLog.merge(emptyList(), many).first.size)
        assertEquals(0, ListenLog.merge(many, many.take(3)).second)
    }

    @Test
    fun historyFilesAreToldApartByName() {
        assertTrue(HistoryFiles.isHistoryName("Takeout/YouTube and YouTube Music/history/watch-history.json"))
        assertTrue(HistoryFiles.isHistoryName("my_spotify_data/Streaming_History_Audio_2019-2021_0.json"))
        assertFalse(HistoryFiles.isHistoryName("Takeout/archive_browser.html"))
        val (spotify, entries) = HistoryFiles.parse("StreamingHistory_music_0.json", """[{"endTime":"2025-11-23 08:12","artistName":"Y","trackName":"曲B","msPlayed":180000}]""")!!
        assertTrue(spotify)
        assertEquals(1, entries.size)
        assertNull(HistoryFiles.parse("other.json", "[]"))
    }

    @Test
    fun spotifyLinkUsesTheTrackUriOrFallsBackToASearch() {
        assertEquals("https://open.spotify.com/track/abc123", SpotifyHistoryImport.linkOf("spotify:spotify:track:abc123", "曲", "X"))
        assertEquals("https://open.spotify.com/search/a%20b%20X", SpotifyHistoryImport.linkOf("spotify:X|a b", "a b", "X"))
        assertEquals("https://open.spotify.com/search/%E6%9B%B2%20Y", SpotifyHistoryImport.linkOf("spotify:Y|曲", "曲", "Y"))
    }
}
