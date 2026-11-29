using System.Globalization;
using System.Text.Json;

namespace Wave.Core.Stats;

/// <summary>
/// Spotify のデータのダウンロードの再生履歴を聴取ログへ取り込む（ADR-0018 の 5）。
/// 拡張版（Streaming_History_Audio_*.json。ts・ms_played・master_metadata_*・platform・incognito_mode）と、
/// 通常のアカウントデータ（StreamingHistory_music_*.json。endTime・artistName・trackName・msPlayed）の両方を読む。
/// 聴いたと数えるのは 30 秒以上。ポッドキャストのエピソードと、シークレットモードの行は取り込まない。
/// ip_addr・conn_country・offline_timestamp は読まず、保存もしない。
/// </summary>
public static class SpotifyHistoryImport
{
    public const string DevicePrefix = "spotify:";
    private const int MinMs = 30_000;

    public sealed record Result(IReadOnlyList<ListenEntry> Entries, int Skipped);

    /// <summary>ファイル名が Spotify の再生履歴（音楽）か。</summary>
    public static bool IsHistoryFile(string name)
    {
        var n = Path.GetFileName(name);
        return (n.StartsWith("Streaming_History_Audio_", StringComparison.OrdinalIgnoreCase) || n.StartsWith("StreamingHistory_music_", StringComparison.OrdinalIgnoreCase))
               && n.EndsWith(".json", StringComparison.OrdinalIgnoreCase);
    }

    public static Result Parse(string json)
    {
        var entries = new List<ListenEntry>();
        var skipped = 0;
        var seen = new Dictionary<string, int>();
        using var doc = JsonDocument.Parse(json);
        if (doc.RootElement.ValueKind != JsonValueKind.Array) return new Result([], 0);
        foreach (var row in doc.RootElement.EnumerateArray())
        {
            var extended = row.TryGetProperty("ts", out _);
            var title = Str(row, extended ? "master_metadata_track_name" : "trackName");
            var artist = Str(row, extended ? "master_metadata_album_artist_name" : "artistName");
            var ms = Num(row, extended ? "ms_played" : "msPlayed");
            var when = Str(row, extended ? "ts" : "endTime");
            if (title is null || artist is null || ms < MinMs || !TryTime(when, out var at) || (extended && Bool(row, "incognito_mode")))
            {
                skipped++;
                continue;
            }
            var uri = Str(row, "spotify_track_uri");
            var key = uri ?? $"{artist}|{title}";
            var stamp = at.ToUnixTimeMilliseconds();
            // 通常版（分まで）と拡張版（秒まで）が重なる期間でも二重にならないよう、ID は曲の名前と「分」で作る
            var idKey = $"{stamp / 60_000}:{artist}|{title}";
            var n = seen[idKey] = seen.GetValueOrDefault(idKey) + 1;
            var platform = extended ? Str(row, "platform") : null;
            entries.Add(new ListenEntry($"spotify:{idKey}:{n}", DevicePrefix + (platform is { Length: > 0 } ? Short(platform) : "export"), "spotify:" + key, title, artist,
                Str(row, "master_metadata_album_album_name"), null, stamp, (int)(ms / 1000), ListenStats.SourceSpotifyImport));
        }
        return new Result(entries, skipped);
    }

    /// <summary>"iOS 17.0 (iPhone14,2)" のような長い名前を、OS の名前だけにする。</summary>
    private static string Short(string platform)
    {
        var p = platform.Trim();
        var cut = p.IndexOfAny([' ', '(', '/']);
        return cut > 0 ? p[..cut] : p;
    }

    private static bool TryTime(string? text, out DateTimeOffset at) =>
        DateTimeOffset.TryParse(text, CultureInfo.InvariantCulture, DateTimeStyles.AssumeUniversal | DateTimeStyles.AdjustToUniversal, out at);

    private static string? Str(JsonElement e, string name) => e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.String && v.GetString() is { Length: > 0 } s ? s : null;

    private static long Num(JsonElement e, string name) => e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.Number ? v.GetInt64() : 0;

    private static bool Bool(JsonElement e, string name) => e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.True;
}
