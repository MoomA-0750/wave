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

    /// <summary>"iOS 17.0 (iPhone14,2)"・"OS X 10.15.7 [x86 8]"・"ios" のような名前を、OS の表示名にそろえる。</summary>
    private static string Short(string platform)
    {
        var p = platform.Trim();
        var lower = p.ToLowerInvariant();
        if (lower.StartsWith("os x", StringComparison.Ordinal) || lower.StartsWith("osx", StringComparison.Ordinal) || lower.StartsWith("macos", StringComparison.Ordinal) || lower.StartsWith("mac os", StringComparison.Ordinal)) return "macOS";
        if (lower.StartsWith("ios", StringComparison.Ordinal)) return "iOS";
        if (lower.StartsWith("windows", StringComparison.Ordinal)) return "Windows";
        if (lower.StartsWith("android", StringComparison.Ordinal)) return "Android";
        if (lower.StartsWith("linux", StringComparison.Ordinal)) return "Linux";
        if (lower.StartsWith("cast", StringComparison.Ordinal)) return "Cast";
        var cut = p.IndexOfAny([' ', '(', '/']);
        var name = cut > 0 ? p[..cut] : p;
        return name.Length > 0 ? char.ToUpperInvariant(name[0]) + name[1..] : name;
    }

    /// <summary>取り込み済みの端末名（"spotify:OS"・"spotify:ios" など）を今の呼び名にそろえる。そろえ直し不要なら同じ値を返す。</summary>
    public static string NormalizeDevice(string deviceId)
    {
        if (!deviceId.StartsWith(DevicePrefix, StringComparison.Ordinal)) return deviceId;
        var rest = deviceId[DevicePrefix.Length..];
        if (rest == "export") return deviceId;
        var name = rest == "OS" ? "macOS" : Short(rest);
        return DevicePrefix + name;
    }

    private static bool TryTime(string? text, out DateTimeOffset at) =>
        DateTimeOffset.TryParse(text, CultureInfo.InvariantCulture, DateTimeStyles.AssumeUniversal | DateTimeStyles.AdjustToUniversal, out at);

    private static string? Str(JsonElement e, string name) => e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.String && v.GetString() is { Length: > 0 } s ? s : null;

    private static long Num(JsonElement e, string name) => e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.Number ? v.GetInt64() : 0;

    private static bool Bool(JsonElement e, string name) => e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.True;
}
