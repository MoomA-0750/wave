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
    public void StreakCountsBackFromTodayOrYesterday()
    {
        var all = new[] { E("1", "a", "X", 0), E("2", "a", "X", 1), E("3", "a", "X", 2), E("4", "a", "X", 5), E("5", "a", "X", 6), E("6", "a", "X", 7), E("7", "a", "X", 8) };
        Assert.Equal((3, 4), ListenStats.Streaks(all, Now, TimeZoneInfo.Utc));
        Assert.Equal((2, 4), ListenStats.Streaks(all.Skip(1).ToArray(), Now, TimeZoneInfo.Utc));
        Assert.Equal((0, 0), ListenStats.Streaks([], Now, TimeZoneInfo.Utc));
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
}
