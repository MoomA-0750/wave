using System.Text.Json;
using System.Text.Json.Serialization;

namespace Wave.Core.Transfer;

public enum TransferKind { Track, Album, Artist }

/// <summary>移す作業の段階（画面はこれで出し分ける。途中で閉じても、保存したところから続ける）。</summary>
public enum TransferStage { Loaded, Matching, Review, Writing, Finished }

/// <summary>書き込みの1件の結果。Written は wave が書いたもの、Already は前から YouTube Music にあったもの（書いていない）。</summary>
public enum WriteOutcome { Written, Already, Failed }

/// <summary>突き合わせ結果の出どころ（書き込む区分）。強い順に Manual・Claude・Auto・AutoLow・Review・Imported。None は移す先が無い。
/// Auto は自動で一致したうち確信度が高いもの（点が <see cref="TransferOrigins.HighConfidence"/> 以上）、AutoLow は一致だが確信度が低いもの。</summary>
public enum TransferOrigin { Manual, Claude, Auto, AutoLow, Review, Imported, None }

public static class TransferOrigins
{
    /// <summary>
    /// 自動で一致したもののうち「確信度が高い」と見る点の下限（選んだ候補の点がこれ以上）。
    /// 根拠: 実データ 7933 件の自動一致（7573 件）の点の分布は、曲は 0.70〜0.85 未満が 321 件（4.7%）で 0.85 以上に 6514 件、
    /// アルバム・アーティストは 0.85 未満が 19 件、それ以上に 698 件。0.85 以上は曲名・アーティスト・長さがそろう塊、
    /// 0.72〜0.85 は長さが無い・別版（Live・Remix 等）・読みの揺れなど、どれかが弱いまま通った一致が中心。
    /// </summary>
    public const double HighConfidence = 0.85;

    /// <summary>新しい作業の既定で書く区分（本人の指示 2026-11-30: 自動の確信度が高いものと手で選んだもの。Claude・確信度の低い一致・要確認・読み込みは既定で書かず、本人が区分ごとに足す）。</summary>
    public static readonly IReadOnlySet<TransferOrigin> Default = new HashSet<TransferOrigin> { TransferOrigin.Auto, TransferOrigin.Manual };

    /// <summary>書ける区分の全部（None は移す先が無いので含めない）。</summary>
    public static readonly IReadOnlySet<TransferOrigin> All = new HashSet<TransferOrigin> { TransferOrigin.Auto, TransferOrigin.AutoLow, TransferOrigin.Claude, TransferOrigin.Manual, TransferOrigin.Review, TransferOrigin.Imported };

    /// <summary>書き出し・記録に使う名前（小文字）。</summary>
    public static string Name(TransferOrigin o) => o.ToString().ToLowerInvariant();

    public static TransferOrigin? Parse(string? name) =>
        Enum.TryParse<TransferOrigin>(name, true, out var o) && Enum.IsDefined(o) ? o : null;

    /// <summary>1つの項目の出どころ（外したかどうかは見ない。外したものは別に Excluded）。</summary>
    public static TransferOrigin Of(TransferItem item)
    {
        if (item.Chosen is null) return TransferOrigin.None;
        if (item.Imported) return TransferOrigin.Imported;
        if (item.Manual) return TransferOrigin.Manual;
        if (item.AiPicked && item.Status == MatchStatus.Matched) return TransferOrigin.Claude;
        return item.Status == MatchStatus.Matched ? (item.Chosen!.Score >= HighConfidence ? TransferOrigin.Auto : TransferOrigin.AutoLow) : item.Status == MatchStatus.Review ? TransferOrigin.Review : TransferOrigin.None;
    }
}

/// <summary>書き込みの1件の記録（結果の記録。続きから行うための進み具合は Done）。Origin は書いた時点の出どころ。</summary>
public sealed record WriteEntry(WriteOutcome Outcome, string Origin, long AtMs);

/// <summary>突き合わせる1件（同じ曲がいくつものプレイリストにあっても1件にまとめ、検索は1回だけ）。</summary>
public sealed class TransferItem
{
    public string Key { get; set; } = "";
    public TransferKind Kind { get; set; }
    public string Title { get; set; } = "";
    public List<string> Artists { get; set; } = [];
    public string? Album { get; set; }
    public int? DurationMs { get; set; }
    public string? Isrc { get; set; }
    public MatchStatus Status { get; set; }
    public List<MatchCandidate> Candidates { get; set; } = [];
    /// <summary>選んだ候補の ID（自動では一番点の高いもの。見つからなければ null）。</summary>
    public string? ChosenId { get; set; }
    /// <summary>本人が「外す」にした（移さない）。</summary>
    public bool Excluded { get; set; }
    /// <summary>本人が選び直した（自動の選び直しで上書きしない）。</summary>
    public bool Manual { get; set; }
    /// <summary>「Claude で探す」を行った。</summary>
    public bool AiTried { get; set; }
    /// <summary>選んでいる候補は Claude が選んだもの。</summary>
    public bool AiPicked { get; set; }
    /// <summary>Claude の選んだ理由・見つからないと考えた理由。</summary>
    public string? AiNote { get; set; }
    /// <summary>候補を入れた・選んだ日時（Unix ミリ秒）。</summary>
    public long? MatchedAtMs { get; set; }
    /// <summary>ほかの出力からインポートした結果（wave が確かめていない。見直しで選び直すまで、既定では書かない）。</summary>
    public bool Imported { get; set; }
    /// <summary>インポート元の出どころ（auto・claude・manual…。記録のためだけ。Manual・AiPicked は立てない）。</summary>
    public string? ImportedOrigin { get; set; }

    [JsonIgnore] public MatchCandidate? Chosen => ChosenId is null ? null : Candidates.FirstOrDefault(c => c.Id == ChosenId);

    /// <summary>移す先が決まっている（外していない・候補を選んでいる）。</summary>
    [JsonIgnore] public string? Target => Excluded ? null : Chosen?.Id;

    [JsonIgnore] public string ArtistsText => string.Join(", ", Artists);

    public SpotifyTrack AsTrack() => new(Title, Artists, Album, DurationMs, Isrc);
    public SpotifyAlbum AsAlbum() => new(Title, Artists);
    public SpotifyArtist AsArtist() => new(Title);

    /// <summary>候補を入れ、一番上を選ぶ（本人が選び直したものは選びを残す）。</summary>
    public void SetCandidates(List<MatchCandidate> candidates)
    {
        var keep = Manual ? Chosen : null;
        Imported = false;
        MatchedAtMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        Status = TransferMatcher.StatusOf(candidates);
        Candidates = candidates;
        if (keep is not null && !Candidates.Any(c => c.Id == keep.Id)) Candidates.Insert(0, keep);
        ChosenId = keep?.Id ?? candidates.FirstOrDefault()?.Id;
        if (keep is null) AiPicked = false;
    }

    /// <summary>本人が候補を選んだ（手で検索して選んだものは候補の先頭に足す）。</summary>
    public void Choose(MatchCandidate candidate)
    {
        if (!Candidates.Any(c => c.Id == candidate.Id)) Candidates.Insert(0, candidate);
        ChosenId = candidate.Id;
        Excluded = false;
        Imported = false;
        MatchedAtMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        Manual = true;
        AiPicked = false;
    }
}

public sealed class TransferPlaylist
{
    public string Name { get; set; } = "";
    public List<string> TrackKeys { get; set; } = [];
    /// <summary>中身を読めた（Web API で他人のプレイリストは false。名前だけ出す）。</summary>
    public bool Readable { get; set; } = true;
    /// <summary>本人が移すことにしている。</summary>
    public bool Include { get; set; } = true;
    /// <summary>YouTube Music に作ったプレイリスト（途中で止めても、続きはここへ足す。同じ名前でもう1つ作らない）。</summary>
    public string? CreatedPlaylistId { get; set; }
    /// <summary>入らなかった曲の数（最後に読み直したとき）。</summary>
    public int Missing { get; set; }
}

/// <summary>
/// Spotify から移す作業の全部（読んだもの・突き合わせ・本人の選び・書き込みの進み具合）。JSON にして保存し、途中から続ける。
/// 書き込みの進み具合は Done（操作の鍵 → 結果）で持ち、Written・Already の操作はもう一度行わない。
/// </summary>
public sealed class TransferSession
{
    public int Version { get; set; } = 1;
    /// <summary>"export"（データのダウンロード）か "api"（Web API）。</summary>
    public string Source { get; set; } = "export";
    public string? SourceName { get; set; }
    public long CreatedAtMs { get; set; }
    public TransferStage Stage { get; set; }
    public List<TransferItem> Items { get; set; } = [];
    public List<TransferPlaylist> Playlists { get; set; } = [];
    public List<string> LikedKeys { get; set; } = [];
    public List<string> AlbumKeys { get; set; } = [];
    public List<string> ArtistKeys { get; set; } = [];
    public bool IncludePlaylists { get; set; } = true;
    public bool IncludeLiked { get; set; } = true;
    public bool IncludeAlbums { get; set; } = true;
    public bool IncludeArtists { get; set; } = true;
    public List<ImportProblem> Problems { get; set; } = [];
    public Dictionary<string, WriteOutcome> Done { get; set; } = [];
    /// <summary>書き込む出どころ（区分）。無い（古い作業）ときは、書き込みを始めていれば今までの動き（全部）、まだなら既定。</summary>
    public List<string>? WriteOrigins { get; set; }
    /// <summary>書き込みの結果の記録。鍵は like:・album:・artist:＋ID と plsong:＜プレイリスト番号＞:＜videoId＞。</summary>
    public Dictionary<string, WriteEntry> WriteLog { get; set; } = [];

    /// <summary>今、書き込む区分。</summary>
    public IReadOnlySet<TransferOrigin> EffectiveOrigins()
    {
        if (WriteOrigins is not null) return WriteOrigins.Select(TransferOrigins.Parse).OfType<TransferOrigin>().ToHashSet();
        return Stage is TransferStage.Writing or TransferStage.Finished || Done.Count > 0 ? TransferOrigins.All.Where(o => o != TransferOrigin.Imported).ToHashSet() : TransferOrigins.Default;
    }

    public void SetWriteOrigins(IEnumerable<TransferOrigin> origins) => WriteOrigins = origins.Where(o => o != TransferOrigin.None).Select(TransferOrigins.Name).Distinct().ToList();

    private Dictionary<string, TransferItem>? index;

    public TransferItem? Item(string key)
    {
        if (index is null || index.Count != Items.Count) index = Items.ToDictionary(i => i.Key);
        return index.GetValueOrDefault(key);
    }

    // 同じものの鍵は、Spotify の URI ではなく折りたたんだ名前で作る（データのダウンロードでは URI の無い項目があり、同じ曲が別の URI で入っていることもある）
    public static string TrackKey(SpotifyTrack t) =>
        "t:" + TransferMatcher.Fold(t.Title) + "|" + TransferMatcher.Fold(t.Artists.FirstOrDefault() ?? "") + "|" + TransferMatcher.Fold(t.Album ?? "");

    public static string AlbumKey(SpotifyAlbum a) => "a:" + TransferMatcher.Fold(a.Title) + "|" + TransferMatcher.Fold(a.Artists.FirstOrDefault() ?? "");

    public static string ArtistKey(SpotifyArtist a) => "r:" + TransferMatcher.Fold(a.Name);

    public static TransferSession From(SpotifyLibrary library, string source, string? sourceName, long nowMs)
    {
        var s = new TransferSession { Source = source, SourceName = sourceName, CreatedAtMs = nowMs, Problems = [.. library.Problems] };
        var items = new Dictionary<string, TransferItem>();
        string AddTrack(SpotifyTrack t)
        {
            var key = TrackKey(t);
            if (items.TryGetValue(key, out var known))
            {
                // 長さ・ISRC はどちらかにあれば使う
                known.DurationMs ??= t.DurationMs;
                known.Isrc ??= t.Isrc;
            }
            else items[key] = new TransferItem { Key = key, Kind = TransferKind.Track, Title = t.Title, Artists = [.. t.Artists], Album = t.Album, DurationMs = t.DurationMs, Isrc = t.Isrc };
            return key;
        }
        foreach (var p in library.Playlists)
            s.Playlists.Add(new TransferPlaylist { Name = p.Name, Readable = p.Readable, Include = p.Readable && p.Tracks.Count > 0, TrackKeys = p.Tracks.Select(AddTrack).ToList() });
        s.LikedKeys = library.LikedTracks.Select(AddTrack).Distinct().ToList();
        foreach (var a in library.Albums)
        {
            var key = AlbumKey(a);
            if (items.TryAdd(key, new TransferItem { Key = key, Kind = TransferKind.Album, Title = a.Title, Artists = [.. a.Artists] })) s.AlbumKeys.Add(key);
        }
        foreach (var a in library.Artists)
        {
            var key = ArtistKey(a);
            if (items.TryAdd(key, new TransferItem { Key = key, Kind = TransferKind.Artist, Title = a.Name })) s.ArtistKeys.Add(key);
        }
        s.Items = [.. items.Values];
        s.IncludePlaylists = s.Playlists.Any(p => p.Include);
        s.IncludeLiked = s.LikedKeys.Count > 0;
        s.IncludeAlbums = s.AlbumKeys.Count > 0;
        s.IncludeArtists = s.ArtistKeys.Count > 0;
        return s;
    }

    /// <summary>移すことにした種類・プレイリストに入っているもの（突き合わせる・見直す対象）。</summary>
    public List<TransferItem> ItemsInScope()
    {
        var keys = new HashSet<string>();
        if (IncludePlaylists)
            foreach (var p in Playlists.Where(p => p.Include && p.Readable)) keys.UnionWith(p.TrackKeys);
        if (IncludeLiked) keys.UnionWith(LikedKeys);
        if (IncludeAlbums) keys.UnionWith(AlbumKeys);
        if (IncludeArtists) keys.UnionWith(ArtistKeys);
        return Items.Where(i => keys.Contains(i.Key)).ToList();
    }

    /// <summary>その操作が済んでいる（書いた・前からあった）。失敗したものはもう一度行う。</summary>
    public bool IsDone(string opKey) => Done.TryGetValue(opKey, out var o) && o != WriteOutcome.Failed;

    public static string PlaylistOp(int index) => "playlist:" + index;
    public static string PlaylistSongOp(int index, string videoId) => "plsong:" + index + ":" + videoId;
    public static string LikeOp(string videoId) => "like:" + videoId;
    public static string AlbumOp(string browseId) => "album:" + browseId;
    public static string ArtistOp(string browseId) => "artist:" + browseId;

    // --- 保存 ---

    private static readonly JsonSerializerOptions Options = new() { Converters = { new JsonStringEnumConverter() } };

    public string ToJson() => JsonSerializer.Serialize(this, Options);

    public static TransferSession? FromJson(string json)
    {
        try
        {
            return JsonSerializer.Deserialize<TransferSession>(json, Options);
        }
        catch (JsonException)
        {
            return null;
        }
    }

    /// <summary>一時ファイルに書いてから置き換える（書いている途中で落ちても前のものが残る）。</summary>
    public void Save(string path)
    {
        var tmp = path + ".tmp";
        File.WriteAllText(tmp, ToJson());
        File.Move(tmp, path, overwrite: true);
    }

    public static TransferSession? Load(string path)
    {
        try
        {
            return File.Exists(path) ? FromJson(File.ReadAllText(path)) : null;
        }
        catch (IOException)
        {
            return null;
        }
    }
}

/// <summary>これから書くもの（書く前の確認と、書き込みの順）。</summary>
public sealed record PlannedPlaylist(int Index, string Name, IReadOnlyList<string> VideoIds, string? ExistingPlaylistId);

public sealed record TransferPlan(
    IReadOnlyList<PlannedPlaylist> Playlists,
    IReadOnlyList<string> Likes,
    IReadOnlyList<string> Albums,
    IReadOnlyList<string> Artists,
    IReadOnlyDictionary<string, TransferOrigin>? Origins = null)
{
    public int PlaylistSongs => Playlists.Sum(p => p.VideoIds.Count);
    public bool IsEmpty => Playlists.Count == 0 && Likes.Count == 0 && Albums.Count == 0 && Artists.Count == 0;

    /// <summary>その ID（曲・アルバム・アーティスト）の出どころ。同じ ID を指す項目が複数あるときは強い方。</summary>
    public TransferOrigin OriginOf(string id) => Origins is not null && Origins.TryGetValue(id, out var o) ? o : TransferOrigin.None;

    /// <summary>区分 × 種類（playlist・like・album・artist）の件数。プレイリストは曲の数（プレイリストごとに数える）。</summary>
    public Dictionary<(TransferOrigin Origin, string Purpose), int> Breakdown()
    {
        var d = new Dictionary<(TransferOrigin, string), int>();
        void Add(string purpose, string id) => d[(OriginOf(id), purpose)] = d.GetValueOrDefault((OriginOf(id), purpose)) + 1;
        foreach (var p in Playlists)
            foreach (var v in p.VideoIds) Add("playlist", v);
        foreach (var v in Likes) Add("like", v);
        foreach (var a in Albums) Add("album", a);
        foreach (var a in Artists) Add("artist", a);
        return d;
    }

    /// <summary>
    /// 選んだものから、まだ済んでいない書き込みを並べる（origins が null なら、セッションで選んでいる区分）。
    /// 区分に入っていない項目・外した項目・移す先の無い項目は除く。プレイリストの曲は同じ曲を1つにする。
    /// プレイリストは、計画の曲のうち書き込みの記録（WriteLog）に済みが無いものがあれば載せる（区分をあとから足すと、足した曲が書ける）。
    /// 高く評価する曲は古い順（Spotify の一覧は新しい順なので逆にする。YouTube Music の一覧で新しいものが上に来る）。
    /// </summary>
    public static TransferPlan Of(TransferSession s, IReadOnlySet<TransferOrigin>? origins = null)
    {
        origins ??= s.EffectiveOrigins();
        var originOf = new Dictionary<string, TransferOrigin>();
        string? Target(string key)
        {
            if (s.Item(key) is not { } item || item.Target is not { } id) return null;
            var o = TransferOrigins.Of(item);
            if (!origins.Contains(o)) return null;
            // 同じ ID を指す項目が複数あるときは、強い出どころ（列挙の小さい方）を採る
            if (!originOf.TryGetValue(id, out var known) || o < known) originOf[id] = o;
            return id;
        }
        var playlists = new List<PlannedPlaylist>();
        if (s.IncludePlaylists)
        {
            for (var i = 0; i < s.Playlists.Count; i++)
            {
                var p = s.Playlists[i];
                if (!p.Include || !p.Readable) continue;
                var ids = p.TrackKeys.Select(Target).Where(id => id is not null).Select(id => id!).Distinct().ToList();
                if (ids.Count == 0) continue;
                // 書き込みの記録が無い古い作業は、プレイリスト全体の済みの印（Done）で飛ばす
                var logged = s.WriteLog.Keys.Any(k => k.StartsWith("plsong:" + i + ":", StringComparison.Ordinal));
                if (!logged && s.IsDone(TransferSession.PlaylistOp(i))) continue;
                if (logged)
                {
                    // 書き済みの曲は計画に載せない（件数・要約に数えない）
                    var index = i;
                    ids = ids.Where(v => !(s.WriteLog.TryGetValue(TransferSession.PlaylistSongOp(index, v), out var e) && e.Outcome != WriteOutcome.Failed)).ToList();
                    if (ids.Count == 0) continue;
                }
                playlists.Add(new PlannedPlaylist(i, p.Name, ids, p.CreatedPlaylistId));
            }
        }
        List<string> Targets(bool include, IEnumerable<string> keys, Func<string, string> op) => !include ? [] :
            keys.Select(Target).Where(id => id is not null).Select(id => id!).Distinct().Where(id => !s.IsDone(op(id))).ToList();
        var likes = Targets(s.IncludeLiked, Enumerable.Reverse(s.LikedKeys), TransferSession.LikeOp);
        return new TransferPlan(playlists, likes, Targets(s.IncludeAlbums, s.AlbumKeys, TransferSession.AlbumOp), Targets(s.IncludeArtists, s.ArtistKeys, TransferSession.ArtistOp), originOf);
    }
}
