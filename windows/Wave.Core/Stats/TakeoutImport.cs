using System.Text.Json;
using System.Text.RegularExpressions;

namespace Wave.Core.Stats;

/// <summary>
/// Google の「データのダウンロード」（Takeout）の YouTube の視聴履歴（watch-history.json）を聴取ログへ取り込む。
/// 時刻は正確（ISO 8601）。YouTube Music の再生（header が YouTube Music、または music.youtube.com の URL）だけを取り、
/// 聴いた秒数は分からないので 180 秒とみなす。広告・コミュニティ投稿など動画でない項目は飛ばす。
/// </summary>
public static partial class TakeoutImport
{
    public const string DeviceId = "google-takeout";
    private const int UnknownSeconds = 180;

    public sealed record Result(IReadOnlyList<ListenEntry> Entries, int Skipped);

    public static Result Parse(string json)
    {
        var entries = new List<ListenEntry>();
        var skipped = 0;
        var seen = new Dictionary<string, int>();
        using var doc = JsonDocument.Parse(json);
        if (doc.RootElement.ValueKind != JsonValueKind.Array) return new Result([], 0);
        foreach (var item in doc.RootElement.EnumerateArray())
        {
            var header = Str(item, "header");
            var url = Str(item, "titleUrl");
            var time = Str(item, "time");
            var title = Str(item, "title");
            var video = url is null ? null : VideoId().Match(url) is { Success: true } m ? m.Groups[1].Value : null;
            var music = header == "YouTube Music" || url?.Contains("music.youtube.com", StringComparison.Ordinal) == true;
            if (!music || video is null || title is null || !DateTimeOffset.TryParse(time, out var at))
            {
                skipped++;
                continue;
            }
            title = TitleSuffix().Replace(title, "").Trim();
            var artist = item.TryGetProperty("subtitles", out var subs) && subs.ValueKind == JsonValueKind.Array && subs.GetArrayLength() > 0
                ? Str(subs[0], "name") ?? "" : "";
            artist = artist.EndsWith(" - Topic", StringComparison.Ordinal) ? artist[..^8] : artist;
            var ms = at.ToUnixTimeMilliseconds();
            var key = $"{video}:{ms}";
            var n = seen[key] = seen.GetValueOrDefault(key) + 1;
            entries.Add(new ListenEntry($"tko:{video}:{ms}:{n}", DeviceId, video, title, artist, null, null, ms, UnknownSeconds, ListenStats.SourceYouTubeMusic));
        }
        return new Result(entries, skipped);
    }

    private static string? Str(JsonElement e, string name) => e.ValueKind == JsonValueKind.Object && e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString() : null;

    [GeneratedRegex(@"[?&]v=([\w-]{11})")]
    private static partial Regex VideoId();

    // 「〜 を視聴しました」「Watched 〜」
    [GeneratedRegex(@"(\s*を視聴しました$|^Watched\s+)")]
    private static partial Regex TitleSuffix();
}
