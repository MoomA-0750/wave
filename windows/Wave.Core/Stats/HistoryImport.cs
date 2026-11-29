using System.Text.RegularExpressions;
using Wave.Core.Music;

namespace Wave.Core.Stats;

/// <summary>
/// YouTube Music の再生履歴（全端末ぶん）を聴取ログに取り込む。履歴の区切りは「今日」「昨日」「今週」のように大まかなので、
/// 日付は区切りから決める（今日・昨日・曜日は正確、今週・先週・月・年は区切りの真ん中あたり）。聴いた秒数は曲の長さ（分からなければ 180 秒）。
/// この端末が自分で記録した同じ曲の同じ日は、二重に数えないよう取り込まない。
/// </summary>
public static partial class HistoryImport
{
    public const string DeviceId = "youtube-history";
    private const int UnknownSeconds = 180;

    private static readonly string[] Weekdays = ["日曜日", "月曜日", "火曜日", "水曜日", "木曜日", "金曜日", "土曜日"];
    private static readonly string[] WeekdaysEn = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

    /// <summary>区切りの題から日付を決める。決められなければ null。</summary>
    public static DateOnly? DayOf(string? title, DateOnly today)
    {
        if (string.IsNullOrWhiteSpace(title)) return null;
        var t = title.Trim();
        if (t is "今日" or "Today") return today;
        if (t is "昨日" or "Yesterday") return today.AddDays(-1);
        for (var i = 0; i < 7; i++)
            if (t == Weekdays[i] || t.Equals(WeekdaysEn[i], StringComparison.OrdinalIgnoreCase))
            {
                var back = ((int)today.DayOfWeek - i + 7) % 7;
                return today.AddDays(-(back == 0 ? 7 : back));
            }
        if (t is "今週" or "This week") return today.AddDays(-3);
        if (t is "先週" or "Last week") return today.AddDays(-10);
        if (t is "今月" or "This month") return today.AddDays(-14);
        if (t is "先月" or "Last month") return today.AddDays(-45);
        var m = MonthDay().Match(t);
        if (m.Success) return Nearest(today, int.Parse(m.Groups[1].Value), int.Parse(m.Groups[2].Value));
        m = MonthOnly().Match(t);
        if (m.Success) return Nearest(today, int.Parse(m.Groups[1].Value), 15);
        m = YearOnly().Match(t);
        if (m.Success && int.Parse(m.Groups[1].Value) is var y and >= 2005 and <= 2100) return new DateOnly(Math.Min(y, today.Year), y == today.Year ? Math.Min(today.Month, 6) : 6, 15);
        return null;
    }

    private static DateOnly? Nearest(DateOnly today, int month, int day)
    {
        if (month is < 1 or > 12 || day < 1 || day > DateTime.DaysInMonth(2024, month)) return null;
        var year = today.Year;
        var d = new DateOnly(year, month, Math.Min(day, DateTime.DaysInMonth(year, month)));
        return d > today ? new DateOnly(year - 1, month, Math.Min(day, DateTime.DaysInMonth(year - 1, month))) : d;
    }

    public static IReadOnlyList<ListenEntry> ToEntries(IReadOnlyList<HistorySection> sections, DateTimeOffset now, TimeZoneInfo zone, IReadOnlyList<ListenEntry> existing)
    {
        var today = DateOnly.FromDateTime(TimeZoneInfo.ConvertTime(now, zone).Date);
        var own = existing.Where(e => e.DeviceId != DeviceId).Select(e => (e.VideoId, Day: DayKey(e.PlayedAtMs, zone))).ToHashSet();
        var result = new List<ListenEntry>();
        var seen = new Dictionary<string, int>();
        foreach (var section in sections)
        {
            if (DayOf(section.Title, today) is not { } day) continue;
            var key = day.ToString("yyyyMMdd");
            foreach (var song in section.Songs)
            {
                if (Wave.Core.Music.Feed.IsExternal(song.VideoId) || song.IsLive) continue;
                if (own.Contains((song.VideoId, key))) continue;
                var n = seen[$"{song.VideoId}:{key}"] = seen.GetValueOrDefault($"{song.VideoId}:{key}") + 1;
                var at = new DateTimeOffset(day.ToDateTime(new TimeOnly(12, 0)), zone.GetUtcOffset(day.ToDateTime(new TimeOnly(12, 0)))).ToUnixTimeMilliseconds();
                result.Add(new ListenEntry($"yth:{song.VideoId}:{key}:{n}", DeviceId, song.VideoId, song.Title, song.ArtistsText, song.Album?.Title,
                    song.DurationSeconds, at, song.DurationSeconds ?? UnknownSeconds, ListenStats.SourceYouTubeMusic));
            }
        }
        return result;
    }

    private static string DayKey(long ms, TimeZoneInfo zone) => TimeZoneInfo.ConvertTime(DateTimeOffset.FromUnixTimeMilliseconds(ms), zone).ToString("yyyyMMdd");

    [GeneratedRegex(@"^(\d{1,2})月(\d{1,2})日$")]
    private static partial Regex MonthDay();

    [GeneratedRegex(@"^(\d{1,2})月$")]
    private static partial Regex MonthOnly();

    [GeneratedRegex(@"^(\d{4})年?$")]
    private static partial Regex YearOnly();
}
