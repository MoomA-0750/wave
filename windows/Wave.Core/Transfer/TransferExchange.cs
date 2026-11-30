using System.Text.Json;
using System.Text.Json.Nodes;

namespace Wave.Core.Transfer;

/// <summary>
/// 突き合わせ結果の交換形式 wave-transfer-matches（版 1。仕様は docs/transfer-exchange-design.md）。
/// 保存の正本 spotify-transfer.json（TransferSession）とは別に、他のアプリでも読める JSON として書き出し・読み込む。
/// 読み込んだ結果は wave が確かめたものとして扱わない（Imported。既定では書かない）。書き込みの記録・作ったプレイリストの ID は取り込まない。
/// </summary>
public static class TransferExchange
{
    public const string FormatName = "wave-transfer-matches";
    public const int Version = 1;

    private static readonly JsonSerializerOptions Pretty = new() { WriteIndented = false, Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

    private static string Iso(long ms) => DateTimeOffset.FromUnixTimeMilliseconds(ms).UtcDateTime.ToString("yyyy-MM-dd'T'HH:mm:ss'Z'");

    private static long? FromIso(string? text) =>
        DateTimeOffset.TryParse(text, null, System.Globalization.DateTimeStyles.AssumeUniversal, out var t) ? t.ToUnixTimeMilliseconds() : null;

    private static string KindName(TransferKind k) => k.ToString().ToLowerInvariant();

    private static string IdType(TransferKind k) => k == TransferKind.Track ? "videoId" : "browseId";

    private static JsonObject CandidateJson(TransferItem item, MatchCandidate c)
    {
        var o = new JsonObject { ["idType"] = IdType(item.Kind), ["id"] = c.Id, ["title"] = c.Title, ["subtitle"] = c.Subtitle, ["score"] = c.Score, ["sure"] = c.Sure };
        if (c.ThumbnailUrl is { Length: > 0 } t) o["thumbnailUrl"] = t;
        if (c.Kind is { Length: > 0 } k) o["resultKind"] = k;
        if (c.DurationSeconds is { } d) o["durationSeconds"] = d;
        return o;
    }

    /// <summary>書き込みの記録から、その項目（移す先の ID）に当たる行を書き出す。記録が無い古い作業は Done から補う（出どころは unknown）。</summary>
    private static JsonArray WritesOf(TransferSession s, TransferItem item)
    {
        var writes = new JsonArray();
        if (item.Chosen is not { } target) return writes;
        string At(long ms) => Iso(ms);
        void Add(string purpose, string? playlist, WriteEntry e)
        {
            var w = new JsonObject { ["purpose"] = purpose, ["outcome"] = e.Outcome.ToString().ToLowerInvariant(), ["origin"] = e.Origin, ["at"] = At(e.AtMs) };
            if (playlist is not null) w["playlist"] = playlist;
            writes.Add(w);
        }
        var id = target.Id;
        foreach (var (key, entry) in s.WriteLog)
        {
            var parts = key.Split(':', 3);
            if (parts[0] == "plsong" && parts.Length == 3 && parts[2] == id && int.TryParse(parts[1], out var n) && n < s.Playlists.Count && s.Playlists[n].TrackKeys.Contains(item.Key))
                Add("playlist", s.Playlists[n].Name, entry);
            else if (parts.Length == 2 && parts[1] == id && parts[0] is "like" or "album" or "artist")
                Add(parts[0], null, entry);
        }
        if (s.WriteLog.Count == 0)
        {
            foreach (var op in new[] { TransferSession.LikeOp(id), TransferSession.AlbumOp(id), TransferSession.ArtistOp(id) })
                if (s.Done.TryGetValue(op, out var outcome)) Add(op[..op.IndexOf(':')], null, new WriteEntry(outcome, "unknown", 0));
        }
        return writes;
    }

    /// <summary>セッションを交換形式の JSON にする。</summary>
    public static string Export(TransferSession s, long nowMs, string generator = "wave-windows")
    {
        var root = new JsonObject
        {
            ["format"] = FormatName,
            ["version"] = Version,
            ["exportedAt"] = Iso(nowMs),
            ["generator"] = generator,
            ["source"] = new JsonObject { ["service"] = "spotify", ["via"] = s.Source, ["name"] = s.SourceName, ["readAt"] = Iso(s.CreatedAtMs) },
            ["target"] = new JsonObject { ["service"] = "youtube-music" },
        };
        var items = new JsonArray();
        foreach (var i in s.Items)
        {
            var src = new JsonObject { ["title"] = i.Title, ["artists"] = new JsonArray(i.Artists.Select(a => (JsonNode?)JsonValue.Create(a)).ToArray()) };
            if (i.Album is { Length: > 0 } album) src["album"] = album;
            if (i.DurationMs is { } d) src["durationMs"] = d;
            if (i.Isrc is { Length: > 0 } isrc) src["isrc"] = isrc;
            // 読み込んだものは wave が確かめていないので imported と出し、元の出どころは importedOrigin に分ける
            var origin = TransferOrigins.Name(TransferOrigins.Of(i));
            var node = new JsonObject
            {
                ["key"] = i.Key,
                ["kind"] = KindName(i.Kind),
                ["source"] = src,
                ["status"] = i.Status.ToString().ToLowerInvariant(),
                ["origin"] = origin,
                ["excluded"] = i.Excluded,
                ["aiTried"] = i.AiTried,
            };
            if (i.Chosen is { } chosen)
            {
                node["target"] = CandidateJson(i, chosen);
                var evidence = new JsonObject { ["score"] = chosen.Score, ["sure"] = chosen.Sure };
                if (i.AiNote is { Length: > 0 } note) evidence["note"] = note;
                node["evidence"] = evidence;
            }
            else if (i.AiNote is { Length: > 0 } note) node["evidence"] = new JsonObject { ["note"] = note };
            if (i.Imported && i.ImportedOrigin is { Length: > 0 } importedOrigin) node["importedOrigin"] = importedOrigin;
            node["candidates"] = new JsonArray(i.Candidates.Select(c => (JsonNode?)CandidateJson(i, c)).ToArray());
            if (i.MatchedAtMs is { } m) node["matchedAt"] = Iso(m);
            node["writes"] = WritesOf(s, i);
            items.Add(node);
        }
        root["items"] = items;
        root["collections"] = new JsonObject
        {
            ["playlists"] = new JsonArray(s.Playlists.Select(p =>
            {
                var o = new JsonObject { ["name"] = p.Name, ["trackKeys"] = new JsonArray(p.TrackKeys.Select(k => (JsonNode?)JsonValue.Create(k)).ToArray()), ["readable"] = p.Readable, ["include"] = p.Include, ["missing"] = p.Missing };
                if (p.CreatedPlaylistId is { Length: > 0 } id) o["createdPlaylistId"] = id;
                return (JsonNode?)o;
            }).ToArray()),
            ["likedKeys"] = new JsonArray(s.LikedKeys.Select(k => (JsonNode?)JsonValue.Create(k)).ToArray()),
            ["albumKeys"] = new JsonArray(s.AlbumKeys.Select(k => (JsonNode?)JsonValue.Create(k)).ToArray()),
            ["artistKeys"] = new JsonArray(s.ArtistKeys.Select(k => (JsonNode?)JsonValue.Create(k)).ToArray()),
        };
        return root.ToJsonString(Pretty);
    }

    /// <summary>インポートの結果。</summary>
    public sealed record ImportResult(TransferSession? Session, int Applied, int Unmatched, int Skipped, string? Error);

    /// <summary>
    /// 交換形式を読む。existing が無ければ新しいセッションを作る（Stage は Review）。
    /// existing があれば、鍵が同じ項目（鍵が合わなければ source の中身から作り直した鍵）へ突き合わせ結果だけを足す。
    /// 既に突き合わせ済みの項目（一致・要確認・手で選んだ・外した）は上書きしない。足りない（Pending・見つからない）項目だけに入れる。
    /// </summary>
    public static ImportResult Import(string json, TransferSession? existing)
    {
        // 既存の作業は写しに足し、全部読めたときだけ使う（型の違うファイルで途中まで書き換えない）
        var target = existing is null ? null : TransferSession.FromJson(existing.ToJson());
        try
        {
            return ImportCore(json, target);
        }
        catch (Exception e) when (e is InvalidOperationException or FormatException or OverflowException or ArgumentException or JsonException)
        {
            return new ImportResult(null, 0, 0, 0, "json");
        }
    }

    private static ImportResult ImportCore(string json, TransferSession? existing)
    {
        JsonNode? root;
        try
        {
            root = JsonNode.Parse(json);
        }
        catch (JsonException)
        {
            return new ImportResult(null, 0, 0, 0, "json");
        }
        if (root is not JsonObject obj || obj["format"]?.GetValue<string>() != FormatName) return new ImportResult(null, 0, 0, 0, "format");
        if (obj["version"] is not JsonValue v || !v.TryGetValue<int>(out var version) || version < 1) return new ImportResult(null, 0, 0, 0, "version");
        if (version > Version) return new ImportResult(null, 0, 0, 0, "newer-version");

        var session = existing ?? new TransferSession
        {
            Source = obj["source"]?["via"]?.GetValue<string>() ?? "export",
            SourceName = obj["source"]?["name"]?.GetValue<string>(),
            CreatedAtMs = FromIso(obj["source"]?["readAt"]?.GetValue<string>()) ?? DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
            Stage = TransferStage.Review,
        };
        if (existing is null && obj["collections"] is JsonObject col)
        {
            session.Playlists = [.. (col["playlists"] as JsonArray ?? []).OfType<JsonObject>().Select(p => new TransferPlaylist
            {
                Name = p["name"]?.GetValue<string>() ?? "",
                TrackKeys = Strings(p["trackKeys"]),
                Readable = p["readable"]?.GetValue<bool>() ?? true,
                Include = p["include"]?.GetValue<bool>() ?? true,
                Missing = 0,
            })];
            session.LikedKeys = Strings(col["likedKeys"]);
            session.AlbumKeys = Strings(col["albumKeys"]);
            session.ArtistKeys = Strings(col["artistKeys"]);
            session.IncludePlaylists = session.Playlists.Any(p => p.Include);
            session.IncludeLiked = session.LikedKeys.Count > 0;
            session.IncludeAlbums = session.AlbumKeys.Count > 0;
            session.IncludeArtists = session.ArtistKeys.Count > 0;
        }

        // 既存の項目は、鍵と、source の中身から作り直した鍵の両方で引く
        var byKey = session.Items.ToDictionary(i => i.Key);
        int applied = 0, unmatched = 0, skipped = 0;
        foreach (var node in (obj["items"] as JsonArray ?? []).OfType<JsonObject>())
        {
            if (!Enum.TryParse<TransferKind>(node["kind"]?.GetValue<string>(), true, out var kind) || !Enum.IsDefined(kind) || node["key"]?.GetValue<string>() is not { Length: > 0 } key)
            {
                skipped++;
                continue;
            }
            var src = node["source"] as JsonObject;
            var title = src?["title"]?.GetValue<string>() ?? "";
            var artists = Strings(src?["artists"]);
            var album = src?["album"]?.GetValue<string>();
            var rebuilt = kind switch
            {
                TransferKind.Track => TransferSession.TrackKey(new SpotifyTrack(title, artists, album, null, null)),
                TransferKind.Album => TransferSession.AlbumKey(new SpotifyAlbum(title, artists)),
                _ => TransferSession.ArtistKey(new SpotifyArtist(title)),
            };
            TransferItem? item = null;
            if (existing is not null)
            {
                if (!byKey.TryGetValue(key, out item) && !byKey.TryGetValue(rebuilt, out item))
                {
                    unmatched++;
                    continue;
                }
            }
            else
            {
                if (byKey.ContainsKey(key))
                {
                    skipped++;
                    continue;
                }
                item = new TransferItem
                {
                    Key = key,
                    Kind = kind,
                    Title = title,
                    Artists = artists,
                    Album = album,
                    DurationMs = src?["durationMs"]?.GetValue<int>(),
                    Isrc = src?["isrc"]?.GetValue<string>(),
                };
                session.Items.Add(item);
                byKey[key] = item;
            }
            // 取り込めるのは、まだ突き合わせていない（Pending・見つからない）項目だけ
            var settled = item.Status is MatchStatus.Matched or MatchStatus.Review || item.Manual || item.Excluded;
            if (existing is not null && settled)
            {
                skipped++;
                continue;
            }
            var candidates = (node["candidates"] as JsonArray ?? []).OfType<JsonObject>().Select(c => CandidateOf(c)).OfType<MatchCandidate>().ToList();
            if (CandidateOf(node["target"] as JsonObject) is { } target && !candidates.Any(c => c.Id == target.Id)) candidates.Insert(0, target);
            if (candidates.Count == 0)
            {
                skipped++;
                continue;
            }
            item.Candidates = candidates;
            item.Status = Enum.TryParse<MatchStatus>(node["status"]?.GetValue<string>(), true, out var status) && Enum.IsDefined(status) && status != MatchStatus.Pending ? status : MatchStatus.Review;
            // target が無い（見つからない・外した）ものは、候補があっても何も選ばない
            item.ChosenId = CandidateOf(node["target"] as JsonObject)?.Id;
            if (item.ChosenId is null) item.Status = MatchStatus.NotFound;
            item.Excluded = existing is null && (node["excluded"]?.GetValue<bool>() ?? false);
            item.Manual = false;
            item.AiPicked = false;
            item.AiTried = node["aiTried"]?.GetValue<bool>() ?? false;
            item.AiNote = node["evidence"]?["note"]?.GetValue<string>();
            item.MatchedAtMs = FromIso(node["matchedAt"]?.GetValue<string>());
            item.Imported = true;
            item.ImportedOrigin = node["origin"]?.GetValue<string>();
            applied++;
        }
        return new ImportResult(session, applied, unmatched, skipped, null);
    }

    private static List<string> Strings(JsonNode? node) => [.. (node as JsonArray ?? []).Select(n => n?.GetValue<string>()).OfType<string>()];

    private static MatchCandidate? CandidateOf(JsonObject? c)
    {
        if (c is null || c["id"]?.GetValue<string>() is not { Length: > 0 } id) return null;
        return new MatchCandidate(id, c["title"]?.GetValue<string>() ?? "", c["subtitle"]?.GetValue<string>() ?? "", c["thumbnailUrl"]?.GetValue<string>(),
            c["score"]?.GetValue<double>() ?? 0, c["resultKind"]?.GetValue<string>(), c["durationSeconds"]?.GetValue<int>(), c["sure"]?.GetValue<bool>() ?? true);
    }
}
