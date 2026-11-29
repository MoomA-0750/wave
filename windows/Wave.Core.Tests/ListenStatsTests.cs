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
}
