namespace Wave.Core.Stats;

/// <summary>聴取ログの1件（ADR-0018 の 4）。聴いたと数える規則は ListenCounter（30秒か曲長の半分、シークは除く）。</summary>
public sealed record ListenEntry(
    string Id,
    string DeviceId,
    string VideoId,
    string Title,
    string Artist,
    string? Album,
    int? DurationSeconds,
    long PlayedAtMs,
    int ListenedSeconds,
    string Source);

public enum StatsPeriod
{
    Week,
    Month,
    Year,
    All,
}

public sealed record Ranked(string Name, string? Sub, int Plays, long Seconds, string Key = "");

public sealed record StatsSummary(
    int Plays,
    long Seconds,
    int DistinctSongs,
    int CurrentStreak,
    int LongestStreak,
    DateOnly? LongestStart,
    DateOnly? LongestEnd,
    IReadOnlyList<Ranked> TopSongs,
    IReadOnlyList<Ranked> TopArtists,
    IReadOnlyList<Ranked> ByDevice,
    IReadOnlyList<Ranked> BySource);

/// <summary>統計の集計（画面に依らない。Android・Mac・Linux も同じ規則で作る）。</summary>
public static class ListenStats
{
    public const string SourceYouTubeMusic = "ytm";
    public const string SourceRss = "rss";
    public const string SourceSpotifyImport = "spotify-import";

    public static string SourceOf(string videoId) => videoId.StartsWith("ext:", StringComparison.Ordinal) ? SourceRss : SourceYouTubeMusic;

    public static StatsSummary Summarize(IReadOnlyList<ListenEntry> all, StatsPeriod period, DateTimeOffset now, TimeZoneInfo zone, int top = 10)
    {
        var since = period switch
        {
            StatsPeriod.Week => now.AddDays(-7).ToUnixTimeMilliseconds(),
            StatsPeriod.Month => now.AddDays(-30).ToUnixTimeMilliseconds(),
            StatsPeriod.Year => now.AddDays(-365).ToUnixTimeMilliseconds(),
            _ => long.MinValue,
        };
        return Summarize(all, since, now.ToUnixTimeMilliseconds(), now, zone, top);
    }

    /// <summary>from の日の始まりから to の日の終わりまで（どちらも端末の時間帯の日付。両端を含む）。</summary>
    public static StatsSummary Summarize(IReadOnlyList<ListenEntry> all, DateOnly from, DateOnly to, DateTimeOffset now, TimeZoneInfo zone, int top = 10)
    {
        var (since, until) = RangeMs(from, to, zone);
        return Summarize(all, since, until, now, zone, top);
    }

    public static (long SinceMs, long UntilMs) RangeMs(DateOnly from, DateOnly to, TimeZoneInfo zone)
    {
        if (to < from) (from, to) = (to, from);
        long At(DateOnly d) => new DateTimeOffset(d.ToDateTime(TimeOnly.MinValue), zone.GetUtcOffset(d.ToDateTime(TimeOnly.MinValue))).ToUnixTimeMilliseconds();
        return (At(from), At(to.AddDays(1)) - 1);
    }

    private static StatsSummary Summarize(IReadOnlyList<ListenEntry> all, long since, long until, DateTimeOffset now, TimeZoneInfo zone, int top)
    {
        var inRange = all.Where(e => e.PlayedAtMs >= since && e.PlayedAtMs <= until).ToList();
        var (current, longest, longestStart, longestEnd) = Streaks(all, now, zone);
        return new StatsSummary(
            inRange.Count,
            inRange.Sum(e => (long)e.ListenedSeconds),
            inRange.Select(e => e.VideoId).Distinct().Count(),
            current,
            longest,
            longestStart,
            longestEnd,
            Rank(inRange, e => e.VideoId, e => e.Title, e => e.Artist, top),
            Rank(inRange, e => e.Artist, e => e.Artist, _ => null, top),
            Rank(inRange, e => e.DeviceId, e => e.DeviceId, _ => null, top),
            Rank(inRange, e => e.Source, e => e.Source, _ => null, top));
    }

    private static List<Ranked> Rank(List<ListenEntry> entries, Func<ListenEntry, string> key, Func<ListenEntry, string> name, Func<ListenEntry, string?> sub, int top) =>
        entries.GroupBy(key)
            .Select(g => new Ranked(name(g.First()), sub(g.First()), g.Count(), g.Sum(e => (long)e.ListenedSeconds), g.Key))
            .OrderByDescending(r => r.Plays).ThenByDescending(r => r.Seconds).ThenBy(r => r.Name, StringComparer.Ordinal)
            .Take(top).ToList();

    /// <summary>連続して聴いた日数。今の連続は、今日（まだ聴いていなければ昨日）から遡って数える。</summary>
    public static (int Current, int Longest, DateOnly? LongestStart, DateOnly? LongestEnd) Streaks(IReadOnlyList<ListenEntry> all, DateTimeOffset now, TimeZoneInfo zone)
    {
        var days = all.Select(e => DateOnly.FromDateTime(TimeZoneInfo.ConvertTime(DateTimeOffset.FromUnixTimeMilliseconds(e.PlayedAtMs), zone).Date)).Distinct().OrderBy(d => d).ToList();
        if (days.Count == 0) return (0, 0, null, null);
        var longest = 1;
        var run = 1;
        var runStart = days[0];
        var bestStart = days[0];
        var bestEnd = days[0];
        for (var i = 1; i < days.Count; i++)
        {
            if (days[i].DayNumber - days[i - 1].DayNumber == 1) run++;
            else { run = 1; runStart = days[i]; }
            if (run > longest) { longest = run; bestStart = runStart; bestEnd = days[i]; }
        }
        var today = DateOnly.FromDateTime(TimeZoneInfo.ConvertTime(now, zone).Date);
        var set = days.ToHashSet();
        var cursor = set.Contains(today) ? today : today.AddDays(-1);
        var current = 0;
        while (set.Contains(cursor))
        {
            current++;
            cursor = cursor.AddDays(-1);
        }
        return (current, longest, bestStart, bestEnd);
    }
}
