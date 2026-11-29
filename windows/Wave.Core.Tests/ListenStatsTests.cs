using Wave.Core.Stats;
using Xunit;

namespace Wave.Core.Tests;

public class ListenStatsTests
{
    private static readonly DateTimeOffset Now = new(2026, 11, 29, 12, 0, 0, TimeSpan.Zero);

    private static ListenEntry E(string id, string video, string artist, int daysAgo, int seconds = 200, string device = "d1") =>
        new(id, device, video, "曲" + video, artist, null, 200, Now.AddDays(-daysAgo).ToUnixTimeMilliseconds(), seconds, ListenStats.SourceYouTubeMusic);

    [Fact]
    public void CountsPlaysTimeAndRanksByPlays()
    {
        var all = new[] { E("1", "a", "X", 0), E("2", "a", "X", 1), E("3", "b", "Y", 1, 100), E("4", "c", "Y", 40) };
        var week = ListenStats.Summarize(all, StatsPeriod.Week, Now, TimeZoneInfo.Utc);
        Assert.Equal(3, week.Plays);
        Assert.Equal(500, week.Seconds);
        Assert.Equal(2, week.DistinctSongs);
        Assert.Equal("曲a", week.TopSongs[0].Name);
        Assert.Equal("X", week.TopArtists[0].Name);
        Assert.Equal(4, ListenStats.Summarize(all, StatsPeriod.All, Now, TimeZoneInfo.Utc).Plays);
    }

    [Fact]
    public void CustomRangeIncludesBothEndDays()
    {
        var all = new[] { E("1", "a", "X", 0), E("2", "b", "X", 2), E("3", "c", "X", 3), E("4", "d", "X", 5) };
        var from = DateOnly.FromDateTime(Now.AddDays(-3).UtcDateTime);
        var to = DateOnly.FromDateTime(Now.AddDays(-2).UtcDateTime);
        var range = ListenStats.Summarize(all, from, to, Now, TimeZoneInfo.Utc);
        Assert.Equal(2, range.Plays);
        Assert.Equal(range.Plays, ListenStats.Summarize(all, to, from, Now, TimeZoneInfo.Utc).Plays);
    }

    [Fact]
    public void StreakCountsBackFromTodayOrYesterday()
    {
        var all = new[] { E("1", "a", "X", 0), E("2", "a", "X", 1), E("3", "a", "X", 2), E("4", "a", "X", 5), E("5", "a", "X", 6), E("6", "a", "X", 7), E("7", "a", "X", 8) };
        var (c0, l0, _, _) = ListenStats.Streaks(all, Now, TimeZoneInfo.Utc);
        Assert.Equal((3, 4), (c0, l0));
        var (c1, l1, ls1, le1) = ListenStats.Streaks(all.Skip(1).ToArray(), Now, TimeZoneInfo.Utc);
        Assert.Equal((2, 4), (c1, l1));
        Assert.Equal(l1, le1!.Value.DayNumber - ls1!.Value.DayNumber + 1);
        var (c2, l2, _, _) = ListenStats.Streaks([], Now, TimeZoneInfo.Utc);
        Assert.Equal((0, 0), (c2, l2));
    }

    [Fact]
    public void SplitsByDeviceAndSource()
    {
        var all = new[] { E("1", "a", "X", 0, device: "d1"), E("2", "a", "X", 0, device: "d2"), E("3", "a", "X", 0, device: "d2") };
        var s = ListenStats.Summarize(all, StatsPeriod.Week, Now, TimeZoneInfo.Utc);
        Assert.Equal(("d2", 2), (s.ByDevice[0].Name, s.ByDevice[0].Plays));
        Assert.Equal(ListenStats.SourceRss, ListenStats.SourceOf("ext:https://x"));
    }

    [Fact]
    public void HistoryDaysAreResolvedFromSectionTitles()
    {
        var today = new DateOnly(2026, 11, 29); // 日曜日
        Assert.Equal(today, HistoryImport.DayOf("今日", today));
        Assert.Equal(today.AddDays(-1), HistoryImport.DayOf("昨日", today));
        Assert.Equal(new DateOnly(2026, 11, 27), HistoryImport.DayOf("金曜日", today));
        Assert.Equal(new DateOnly(2026, 11, 22), HistoryImport.DayOf("日曜日", today));
        Assert.Equal(new DateOnly(2026, 10, 15), HistoryImport.DayOf("10月", today));
        Assert.Equal(new DateOnly(2025, 12, 15), HistoryImport.DayOf("12月", today));
        Assert.Null(HistoryImport.DayOf("おすすめ", today));
    }

    [Fact]
    public void HistoryImportSkipsWhatThisDeviceAlreadyRecordedTheSameDay()
    {
        var song = (string id) => new Wave.Core.Music.Song(id, "曲" + id, [new Wave.Core.Music.ArtistRef("X", null)], null, 200, null);
        var sections = new[] { new Wave.Core.Music.HistorySection("今日", [song("a"), song("b"), song("b")]) };
        var existing = new[] { E("1", "a", "X", 0) };
        var entries = HistoryImport.ToEntries(sections, Now, TimeZoneInfo.Utc, existing);
        Assert.Equal(["yth:b:20261129:1", "yth:b:20261129:2"], entries.Select(e => e.Id).ToArray());
    }

    [Fact]
    public void TakeoutKeepsOnlyYouTubeMusicWatchesWithTheirExactTimes()
    {
        const string json = """
            [
              {"header":"YouTube Music","title":"Watched 曲A","titleUrl":"https://music.youtube.com/watch?v=abcdefghijk","subtitles":[{"name":"X - Topic"}],"time":"2025-03-01T10:00:00.000Z"},
              {"header":"YouTube","title":"動画を視聴しました","titleUrl":"https://www.youtube.com/watch?v=zzzzzzzzzzz","time":"2025-03-01T11:00:00.000Z"},
              {"header":"YouTube Music","title":"曲B を視聴しました","titleUrl":"https://music.youtube.com/watch?v=bbbbbbbbbbb","time":"2025-03-02T10:00:00.000Z"}
            ]
            """;
        var r = TakeoutImport.Parse(json);
        Assert.Equal(2, r.Entries.Count);
        Assert.Equal(1, r.Skipped);
        Assert.Equal(("曲A", "X"), (r.Entries[0].Title, r.Entries[0].Artist));
        Assert.Equal("曲B", r.Entries[1].Title);
        Assert.Equal(DateTimeOffset.Parse("2025-03-01T10:00:00Z").ToUnixTimeMilliseconds(), r.Entries[0].PlayedAtMs);
    }

    [Fact]
    public void SpotifyExtendedHistoryKeepsLongEnoughNonPrivateRowsAndNoIp()
    {
        const string json = """
            [
              {"ts":"2024-05-01T10:00:00Z","platform":"iOS 17.0 (iPhone14,2)","ms_played":200000,"conn_country":"JP","ip_addr":"1.2.3.4","master_metadata_track_name":"曲A","master_metadata_album_artist_name":"X","master_metadata_album_album_name":"Al","spotify_track_uri":"spotify:track:1","incognito_mode":false},
              {"ts":"2024-05-01T11:00:00Z","platform":"iOS","ms_played":10000,"master_metadata_track_name":"短い","master_metadata_album_artist_name":"X","spotify_track_uri":"spotify:track:2","incognito_mode":false},
              {"ts":"2024-05-01T12:00:00Z","platform":"iOS","ms_played":200000,"master_metadata_track_name":"秘密","master_metadata_album_artist_name":"X","spotify_track_uri":"spotify:track:3","incognito_mode":true},
              {"ts":"2024-05-01T13:00:00Z","platform":"iOS","ms_played":200000,"master_metadata_track_name":null,"master_metadata_album_artist_name":null,"episode_name":"ep","spotify_track_uri":null,"incognito_mode":false}
            ]
            """;
        var r = SpotifyHistoryImport.Parse(json);
        var e = Assert.Single(r.Entries);
        Assert.Equal(3, r.Skipped);
        Assert.Equal(("曲A", "X", "Al", "spotify:iOS", 200), (e.Title, e.Artist, e.Album, e.DeviceId, e.ListenedSeconds));
        Assert.DoesNotContain("1.2.3.4", System.Text.Json.JsonSerializer.Serialize(r.Entries));
    }

    [Fact]
    public void SpotifyAccountDataHistoryIsReadToo()
    {
        const string json = """[{"endTime":"2025-11-23 08:12","artistName":"Y","trackName":"曲B","msPlayed":180000},{"endTime":"2025-11-23 08:20","artistName":"Y","trackName":"飛ばした","msPlayed":3000}]""";
        var r = SpotifyHistoryImport.Parse(json);
        Assert.Single(r.Entries);
        Assert.Equal(("spotify:export", ListenStats.SourceSpotifyImport), (r.Entries[0].DeviceId, r.Entries[0].Source));
        Assert.True(SpotifyHistoryImport.IsHistoryFile("Spotify Account Data/StreamingHistory_music_0.json"));
        Assert.False(SpotifyHistoryImport.IsHistoryFile("YourLibrary.json"));
    }
}
