import XCTest
@testable import WaveCore

/// 統計の集計と取り込み（Windows の ListenStatsTests と同じ内容）。
final class ListenStatsTests: XCTestCase {
    private let utc = TimeZone(identifier: "UTC")!
    // 2026-11-29 12:00:00 UTC（日曜日）
    private let now = Date(timeIntervalSince1970: 1_795_953_600)

    private func e(_ id: String, _ video: String, _ artist: String, _ daysAgo: Int, seconds: Int = 200, device: String = "d1") -> ListenEntry {
        ListenEntry(id: id, deviceId: device, videoId: video, title: "曲" + video, artist: artist, album: nil, durationSeconds: 200,
                    playedAtMs: Int64(now.timeIntervalSince1970 * 1000) - Int64(daysAgo) * 86_400_000, listenedSeconds: seconds, source: ListenStats.sourceYouTubeMusic)
    }

    func testNowIsTheExpectedDay() {
        XCTAssertEqual(LocalDay(year: 2026, month: 11, day: 29), LocalDay(date: now, zone: utc))
        XCTAssertEqual(0, LocalDay(year: 2026, month: 11, day: 29).weekday)
        XCTAssertEqual(LocalDay(year: 2026, month: 12, day: 1), LocalDay(year: 2026, month: 11, day: 29).adding(days: 2))
    }

    func testCountsPlaysTimeAndRanksByPlays() {
        let all = [e("1", "a", "X", 0), e("2", "a", "X", 1), e("3", "b", "Y", 1, seconds: 100), e("4", "c", "Y", 40)]
        let week = ListenStats.summarize(all, period: .week, now: now, zone: utc)
        XCTAssertEqual(3, week.plays)
        XCTAssertEqual(500, week.seconds)
        XCTAssertEqual(2, week.distinctSongs)
        XCTAssertEqual("曲a", week.topSongs[0].name)
        XCTAssertEqual("X", week.topArtists[0].name)
        XCTAssertEqual(4, ListenStats.summarize(all, period: .all, now: now, zone: utc).plays)
    }

    func testCustomRangeIncludesBothEndDays() {
        let all = [e("1", "a", "X", 0), e("2", "b", "X", 2), e("3", "c", "X", 3), e("4", "d", "X", 5)]
        let from = LocalDay(date: now.addingTimeInterval(-3 * 86_400), zone: utc)
        let to = LocalDay(date: now.addingTimeInterval(-2 * 86_400), zone: utc)
        let range = ListenStats.summarize(all, from: from, to: to, now: now, zone: utc)
        XCTAssertEqual(2, range.plays)
        XCTAssertEqual(range.plays, ListenStats.summarize(all, from: to, to: from, now: now, zone: utc).plays)
    }

    func testStreakCountsBackFromTodayOrYesterday() {
        let all = [e("1", "a", "X", 0), e("2", "a", "X", 1), e("3", "a", "X", 2), e("4", "a", "X", 5), e("5", "a", "X", 6), e("6", "a", "X", 7), e("7", "a", "X", 8)]
        let s0 = ListenStats.streaks(all, now: now, zone: utc)
        XCTAssertEqual(3, s0.current)
        XCTAssertEqual(4, s0.longest)
        let s1 = ListenStats.streaks(Array(all.dropFirst()), now: now, zone: utc)
        XCTAssertEqual(2, s1.current)
        XCTAssertEqual(4, s1.longest)
        XCTAssertEqual(s1.longest, s1.longestEnd!.dayNumber - s1.longestStart!.dayNumber + 1)
        let s2 = ListenStats.streaks([], now: now, zone: utc)
        XCTAssertEqual(0, s2.current)
        XCTAssertEqual(0, s2.longest)
    }

    func testSplitsByDeviceAndSource() {
        let all = [e("1", "a", "X", 0, device: "d1"), e("2", "a", "X", 0, device: "d2"), e("3", "a", "X", 0, device: "d2")]
        let s = ListenStats.summarize(all, period: .week, now: now, zone: utc)
        XCTAssertEqual("d2", s.byDevice[0].name)
        XCTAssertEqual(2, s.byDevice[0].plays)
        XCTAssertEqual(ListenStats.sourceRss, ListenStats.sourceOf("ext:https://x"))
    }

    func testHistoryDaysAreResolvedFromSectionTitles() {
        let today = LocalDay(year: 2026, month: 11, day: 29) // 日曜日
        XCTAssertEqual(today, HistoryImport.dayOf("今日", today: today))
        XCTAssertEqual(today.adding(days: -1), HistoryImport.dayOf("昨日", today: today))
        XCTAssertEqual(LocalDay(year: 2026, month: 11, day: 27), HistoryImport.dayOf("金曜日", today: today))
        XCTAssertEqual(LocalDay(year: 2026, month: 11, day: 22), HistoryImport.dayOf("日曜日", today: today))
        XCTAssertEqual(LocalDay(year: 2026, month: 10, day: 15), HistoryImport.dayOf("10月", today: today))
        XCTAssertEqual(LocalDay(year: 2025, month: 12, day: 15), HistoryImport.dayOf("12月", today: today))
        XCTAssertNil(HistoryImport.dayOf("おすすめ", today: today))
    }

    func testHistoryImportSkipsWhatThisDeviceAlreadyRecordedTheSameDay() {
        func song(_ id: String) -> Song { Song(videoId: id, title: "曲" + id, artists: [ArtistRef(name: "X", browseId: nil)], album: nil, durationSeconds: 200, thumbnailUrl: nil) }
        let sections = [HistorySection(title: "今日", songs: [song("a"), song("b"), song("b")])]
        let entries = HistoryImport.toEntries(sections, now: now, zone: utc, existing: [e("1", "a", "X", 0)])
        XCTAssertEqual(["yth:b:20261129:1", "yth:b:20261129:2"], entries.map(\.id))
    }

    func testTakeoutKeepsOnlyYouTubeMusicWatchesWithTheirExactTimes() {
        let json = """
            [
              {"header":"YouTube Music","title":"Watched 曲A","titleUrl":"https://music.youtube.com/watch?v=abcdefghijk","subtitles":[{"name":"X - Topic"}],"time":"2025-03-01T10:00:00.000Z"},
              {"header":"YouTube","title":"動画を視聴しました","titleUrl":"https://www.youtube.com/watch?v=zzzzzzzzzzz","time":"2025-03-01T11:00:00.000Z"},
              {"header":"YouTube Music","title":"曲B を視聴しました","titleUrl":"https://music.youtube.com/watch?v=bbbbbbbbbbb","time":"2025-03-02T10:00:00.000Z"}
            ]
            """
        let r = TakeoutImport.parse(Data(json.utf8))
        XCTAssertEqual(2, r.entries.count)
        XCTAssertEqual(1, r.skipped)
        XCTAssertEqual("曲A", r.entries[0].title)
        XCTAssertEqual("X", r.entries[0].artist)
        XCTAssertEqual("曲B", r.entries[1].title)
        XCTAssertEqual(StatsTime.parseMs("2025-03-01T10:00:00Z"), r.entries[0].playedAtMs)
    }

    func testSpotifyExtendedHistoryKeepsLongEnoughNonPrivateRowsAndNoIp() throws {
        let json = """
            [
              {"ts":"2024-05-01T10:00:00Z","platform":"iOS 17.0 (iPhone14,2)","ms_played":200000,"conn_country":"JP","ip_addr":"1.2.3.4","master_metadata_track_name":"曲A","master_metadata_album_artist_name":"X","master_metadata_album_album_name":"Al","spotify_track_uri":"spotify:track:1","incognito_mode":false},
              {"ts":"2024-05-01T11:00:00Z","platform":"iOS","ms_played":10000,"master_metadata_track_name":"短い","master_metadata_album_artist_name":"X","spotify_track_uri":"spotify:track:2","incognito_mode":false},
              {"ts":"2024-05-01T12:00:00Z","platform":"iOS","ms_played":200000,"master_metadata_track_name":"秘密","master_metadata_album_artist_name":"X","spotify_track_uri":"spotify:track:3","incognito_mode":true},
              {"ts":"2024-05-01T13:00:00Z","platform":"iOS","ms_played":200000,"master_metadata_track_name":null,"master_metadata_album_artist_name":null,"episode_name":"ep","spotify_track_uri":null,"incognito_mode":false}
            ]
            """
        let r = SpotifyHistoryImport.parse(Data(json.utf8))
        XCTAssertEqual(1, r.entries.count)
        XCTAssertEqual(3, r.skipped)
        let e = r.entries[0]
        XCTAssertEqual("曲A", e.title)
        XCTAssertEqual("X", e.artist)
        XCTAssertEqual("Al", e.album)
        XCTAssertEqual("spotify:iOS", e.deviceId)
        XCTAssertEqual(200, e.listenedSeconds)
        XCTAssertFalse(String(decoding: try JSONEncoder().encode(r.entries), as: UTF8.self).contains("1.2.3.4"))
    }

    func testSpotifyAccountDataHistoryIsReadToo() {
        let json = #"[{"endTime":"2025-11-23 08:12","artistName":"Y","trackName":"曲B","msPlayed":180000},{"endTime":"2025-11-23 08:20","artistName":"Y","trackName":"飛ばした","msPlayed":3000}]"#
        let r = SpotifyHistoryImport.parse(Data(json.utf8))
        XCTAssertEqual(1, r.entries.count)
        XCTAssertEqual("spotify:export", r.entries[0].deviceId)
        XCTAssertEqual(ListenStats.sourceSpotifyImport, r.entries[0].source)
        XCTAssertTrue(SpotifyHistoryImport.isHistoryFile("Spotify Account Data/StreamingHistory_music_0.json"))
        XCTAssertFalse(SpotifyHistoryImport.isHistoryFile("YourLibrary.json"))
    }

    func testSpotifyDeviceNamesAreNormalized() {
        XCTAssertEqual("spotify:macOS", SpotifyHistoryImport.normalizeDevice("spotify:OS"))
        XCTAssertEqual("spotify:iOS", SpotifyHistoryImport.normalizeDevice("spotify:ios"))
        XCTAssertEqual("spotify:export", SpotifyHistoryImport.normalizeDevice("spotify:export"))
        XCTAssertEqual("d1", SpotifyHistoryImport.normalizeDevice("d1"))
    }
}

/// 聴取ログの保存（追記・取り込み・近傍の重複・再読み込み）。
final class ListenLogTests: XCTestCase {
    private func tempDir() -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("wave-listenlog-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func spotify(_ id: String, _ at: Int64, device: String) -> ListenEntry {
        ListenEntry(id: id, deviceId: device, videoId: "spotify:t", title: "曲", artist: "X", album: nil, durationSeconds: nil, playedAtMs: at, listenedSeconds: 200, source: ListenStats.sourceSpotifyImport)
    }

    func testRecordAppendsAndSurvivesReload() {
        let dir = tempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let song = Song(videoId: "v1", title: "曲", artists: [ArtistRef(name: "X", browseId: nil)], album: AlbumRef(title: "Al", browseId: nil), durationSeconds: 200, thumbnailUrl: nil)
        let log = ListenLog(directory: dir)
        log.record(song: song, listenedSeconds: 31, nowMs: 1_000)
        log.record(song: song, listenedSeconds: 40, nowMs: 2_000)
        log.record(song: song, listenedSeconds: 40, nowMs: 2_000) // 同じ ID は足さない
        XCTAssertEqual(2, log.count)
        let again = ListenLog(directory: dir)
        XCTAssertEqual(2, again.count)
        XCTAssertEqual(log.deviceId, again.deviceId)
        XCTAssertEqual("Al", again.all[0].album)
        XCTAssertEqual(ListenStats.sourceYouTubeMusic, again.all[0].source)
    }

    func testSpotifyImportKeepsOneOfNearbyDuplicatesAndPrefersExtended() {
        let dir = tempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let log = ListenLog(directory: dir)
        XCTAssertEqual(1, log.importSpotify([spotify("a", 1_000_000, device: "spotify:export")]))
        // 2 分以内の拡張版は、通常版と入れ替える
        XCTAssertEqual(1, log.importSpotify([spotify("b", 1_030_000, device: "spotify:iOS")]))
        XCTAssertEqual(["b"], log.all.map(\.id))
        // 拡張版がある所へ通常版は足さない
        XCTAssertEqual(0, log.importSpotify([spotify("c", 1_010_000, device: "spotify:export")]))
        // 2 分より離れていれば別の再生
        XCTAssertEqual(1, log.importSpotify([spotify("d", 1_500_000, device: "spotify:iOS")]))
        XCTAssertEqual(2, ListenLog(directory: dir).count)
    }

    func testImportSortsAndSkipsKnownIds() {
        let dir = tempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let log = ListenLog(directory: dir)
        XCTAssertEqual(2, log.importEntries([spotify("b", 2_000, device: "x"), spotify("a", 1_000, device: "x")]))
        XCTAssertEqual(["a", "b"], log.all.map(\.id))
        XCTAssertEqual(0, log.importEntries([spotify("a", 1_000, device: "x")]))
        XCTAssertEqual(1, log.removeWhere { $0.id == "a" })
        log.clear()
        XCTAssertEqual(0, ListenLog(directory: dir).count)
    }

    func testArtworkCacheRemembersAndBuildsSongs() {
        let dir = tempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("art.json")
        let entry = spotify("a", 1_000, device: "x")
        let cache = ListenArtworkCache(fileURL: url)
        XCTAssertFalse(cache.quick(entry).known)
        XCTAssertNil(cache.quick(entry).song.thumbnailUrl)
        let found = Song(videoId: "yt1", title: "曲", artists: [ArtistRef(name: "X", browseId: nil)], album: AlbumRef(title: "Al", browseId: "MPREb"), durationSeconds: 180, thumbnailUrl: "https://x/t.jpg")
        cache.remember(entry, found: found)
        cache.save()
        let again = ListenArtworkCache(fileURL: url).quick(entry)
        XCTAssertTrue(again.known)
        XCTAssertEqual("yt1", again.song.videoId)
        XCTAssertEqual("https://x/t.jpg", again.song.thumbnailUrl)
        XCTAssertEqual("Al", again.song.album?.title)
    }

    func testZipReaderReadsStoredAndDeflatedEntries() throws {
        // /usr/bin/zip で作った ZIP（Mac での試験）
        let dir = tempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let json = #"[{"endTime":"2025-11-23 08:12","artistName":"Y","trackName":"曲B","msPlayed":180000}]"#
        let folder = dir.appendingPathComponent("Spotify Account Data")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try Data(json.utf8).write(to: folder.appendingPathComponent("StreamingHistory_music_0.json"))
        #if os(macOS)
        let zip = dir.appendingPathComponent("a.zip")
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/zip")
        p.currentDirectoryURL = dir
        p.arguments = ["-q", "-r", zip.path, "Spotify Account Data"]
        try p.run()
        p.waitUntilExit()
        let store = ListenLog(directory: { let d = dir.appendingPathComponent("log"); try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true); return d }())
        let report = HistoryFileImport.importFiles([zip], into: store)
        XCTAssertEqual(1, report.found)
        XCTAssertEqual(1, report.spotify)
        // フォルダでも同じ
        let store2 = ListenLog(directory: { let d = dir.appendingPathComponent("log2"); try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true); return d }())
        XCTAssertEqual(1, HistoryFileImport.importFiles([folder], into: store2).spotify)
        #endif
    }
}
