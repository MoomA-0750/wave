using System.Text.Json.Nodes;
using Wave.Core.Transfer;

namespace Wave.Core.Tests;

/// <summary>Spotify から移す: 書き込む出どころ（区分）の選び方・区分ごとの結果の記録・交換形式（wave-transfer-matches）。</summary>
public partial class SpotifyTransferTests
{
    private static MatchCandidate Cand(string id, double score = 0.95) => new(id, id, "緑黄色社会", null, score);

    private static TransferItem Item(string title, Action<TransferItem> setup)
    {
        var i = new TransferItem { Key = "t:" + title, Kind = TransferKind.Track, Title = title, Artists = ["a"] };
        setup(i);
        return i;
    }

    [Fact]
    public void OriginIsDerivedFromHowTheItemWasChosen()
    {
        Assert.Equal(TransferOrigin.Auto, TransferOrigins.Of(Item("a", i => i.SetCandidates([Cand("v1")]))));
        Assert.Equal(TransferOrigin.Review, TransferOrigins.Of(Item("b", i => i.SetCandidates([Cand("v2", 0.5)]))));
        Assert.Equal(TransferOrigin.Manual, TransferOrigins.Of(Item("c", i => i.Choose(Cand("v3")))));
        Assert.Equal(TransferOrigin.Claude, TransferOrigins.Of(Item("d", i => { i.SetCandidates([Cand("v4")]); i.AiPicked = true; })));
        // Claude も迷ったもの（要確認のまま）は要確認
        Assert.Equal(TransferOrigin.Review, TransferOrigins.Of(Item("e", i => { i.SetCandidates([Cand("v5", 0.5)]); i.AiPicked = true; })));
        Assert.Equal(TransferOrigin.Imported, TransferOrigins.Of(Item("f", i => { i.SetCandidates([Cand("v6")]); i.Imported = true; })));
        Assert.Equal(TransferOrigin.None, TransferOrigins.Of(Item("g", i => i.SetCandidates([]))));
    }

    private static TransferSession TwoItemSession(out TransferItem auto, out TransferItem review)
    {
        auto = Item("auto", i => i.SetCandidates([Cand("v-auto")]));
        review = Item("review", i => i.SetCandidates([Cand("v-review", 0.5)]));
        var s = new TransferSession { Stage = TransferStage.Review, Items = [auto, review], LikedKeys = [auto.Key, review.Key] };
        s.Playlists.Add(new TransferPlaylist { Name = "p", TrackKeys = [auto.Key, review.Key] });
        s.IncludeAlbums = s.IncludeArtists = false;
        return s;
    }

    [Fact]
    public void DefaultPlanLeavesOutItemsToCheckAndOtherOriginsCanBeAdded()
    {
        var s = TwoItemSession(out _, out _);
        var plan = TransferPlan.Of(s);
        Assert.Equal(["v-auto"], plan.Likes);
        Assert.Equal(["v-auto"], plan.Playlists.Single().VideoIds);
        var all = TransferPlan.Of(s, TransferOrigins.All);
        Assert.Equal(2, all.Likes.Count);
        Assert.Equal(1, all.Breakdown()[(TransferOrigin.Review, "like")]);
        Assert.Equal(1, all.Breakdown()[(TransferOrigin.Auto, "playlist")]);
    }

    [Fact]
    public void ExcludedItemsAreNeverWrittenEvenWhenTheirOriginIsChecked()
    {
        var s = TwoItemSession(out var auto, out _);
        auto.Excluded = true;
        s.SetWriteOrigins(TransferOrigins.All);
        Assert.Equal(["v-review"], TransferPlan.Of(s).Likes);
    }

    [Fact]
    public async Task AddingAnOriginAfterWritingAddsOnlyTheNewSongsToTheSamePlaylist()
    {
        var s = TwoItemSession(out _, out _);
        var w = new FakeWriter();
        Assert.Equal(TransferStop.None, await Runner(w).WriteAsync(s, default));
        Assert.Equal(["v-auto"], w.Playlists["PL0"]);
        Assert.True(TransferPlan.Of(s).IsEmpty);
        // 要確認の区分を入れると、書き済みのプレイリストに足りない曲だけが載る
        s.SetWriteOrigins(TransferOrigins.All);
        var plan = TransferPlan.Of(s);
        Assert.Equal(["v-review"], plan.Playlists.Single().VideoIds);
        Assert.Equal(["v-review"], plan.Likes);
        Assert.Equal(TransferStop.None, await Runner(w).WriteAsync(s, plan, default));
        Assert.Equal(["v-auto", "v-review"], w.Playlists["PL0"]);
        Assert.Equal(1, w.Calls.Count(c => c.StartsWith("create:")));
        Assert.True(TransferPlan.Of(s).IsEmpty);
    }

    [Fact]
    public async Task ResultsAreRecordedPerOriginWithTheOriginAtWriteTime()
    {
        var s = TwoItemSession(out _, out var review);
        review.Choose(Cand("already-liked"));
        var w = new FakeWriter();
        await Runner(w).WriteAsync(s, default);
        var by = TransferRunner.SummarizeByOrigin(s);
        Assert.Equal((1, 0, 0), by["auto"]["like"]);
        Assert.Equal((1, 0, 0), by["auto"]["playlist"]);
        // 前から高く評価していた曲は重複でスキップ（Already）
        Assert.Equal((0, 1, 0), by["manual"]["like"]);
        // あとで出どころが変わっても、記録は書いた時点のまま
        review.Excluded = true;
        Assert.Equal("manual", s.WriteLog[TransferSession.LikeOp("already-liked")].Origin);
    }

    [Fact]
    public async Task OnlyTheApprovedPlanIsWritten()
    {
        var s = TwoItemSession(out _, out _);
        var approved = TransferPlan.Of(s);
        // 承認したあとで区分が変わっても、承認した計画だけを書く
        s.SetWriteOrigins(TransferOrigins.All);
        var w = new FakeWriter();
        await Runner(w).WriteAsync(s, approved, default);
        Assert.DoesNotContain("like:v-review", w.Calls);
        Assert.Contains("like:v-auto", w.Calls);
    }

    [Fact]
    public void AutoMatchesBelowTheHighConfidenceScoreAreTheirOwnOrigin()
    {
        Assert.Equal(TransferOrigin.Auto, TransferOrigins.Of(Item("h", i => i.SetCandidates([Cand("v7", TransferOrigins.HighConfidence)]))));
        Assert.Equal(TransferOrigin.AutoLow, TransferOrigins.Of(Item("i", i => i.SetCandidates([Cand("v8", 0.84)]))));
        // 既定で書くのは確信度の高い自動と手で選んだものだけ（Claude・確信度の低い一致・要確認・読み込みは本人が足す）
        Assert.Equal([TransferOrigin.Manual, TransferOrigin.Auto], TransferOrigins.Default.Order());
    }

    [Fact]
    public void SessionsWithoutWriteOriginsKeepTheOldBehaviourOnceWritingStarted()
    {
        var s = TwoItemSession(out _, out _);
        Assert.Null(s.WriteOrigins);
        Assert.Equal(TransferOrigins.Default.ToHashSet(), s.EffectiveOrigins().ToHashSet());
        s.Done[TransferSession.LikeOp("x")] = WriteOutcome.Written;
        Assert.Contains(TransferOrigin.Review, s.EffectiveOrigins());
        Assert.DoesNotContain(TransferOrigin.Imported, s.EffectiveOrigins());
        // 保存して読み直しても選びは同じ
        var again = TransferSession.FromJson(s.ToJson())!;
        Assert.Null(again.WriteOrigins);
    }

    [Fact]
    public async Task ExchangeRoundTripKeepsMatchesAndMarksThemImported()
    {
        var s = TwoItemSession(out var auto, out _);
        auto.AiNote = "memo";
        auto.AiTried = true;
        s.Items[0].Candidates[0] = new MatchCandidate("v-auto", "T", "S", "http://x/y.jpg", 0.95, "song", 200, true);
        var w = new FakeWriter();
        await Runner(w).WriteAsync(s, default);
        var json = TransferExchange.Export(s, 1_700_000_000_000);
        var root = JsonNode.Parse(json)!;
        Assert.Equal("wave-transfer-matches", root["format"]!.GetValue<string>());
        Assert.Equal(1, root["version"]!.GetValue<int>());
        var first = root["items"]![0]!;
        Assert.Equal("auto", first["origin"]!.GetValue<string>());
        Assert.Equal("videoId", first["target"]!["idType"]!.GetValue<string>());
        Assert.Equal("http://x/y.jpg", first["target"]!["thumbnailUrl"]!.GetValue<string>());
        Assert.Equal("written", first["writes"]![0]!["outcome"]!.GetValue<string>());

        var result = TransferExchange.Import(json, null);
        Assert.Null(result.Error);
        var imported = result.Session!;
        Assert.Equal(TransferStage.Review, imported.Stage);
        Assert.Equal(2, imported.Items.Count);
        var item = imported.Items.Single(i => i.Title == "auto");
        Assert.True(item.Imported);
        Assert.False(item.Manual);
        Assert.Equal("v-auto", item.ChosenId);
        Assert.Equal("http://x/y.jpg", item.Chosen!.ThumbnailUrl);
        Assert.Equal("memo", item.AiNote);
        // 書き込みの記録・作ったプレイリストは取り込まない。取り込んだものは既定では書かない
        Assert.Empty(imported.WriteLog);
        Assert.Empty(imported.Done);
        Assert.All(imported.Playlists, p => Assert.Null(p.CreatedPlaylistId));
        Assert.True(TransferPlan.Of(imported).IsEmpty);
        Assert.Equal(["v-auto", "v-review"], TransferPlan.Of(imported, TransferOrigins.All).Likes.Order());
        // 見直しで選び直せば、取り込みの印は外れる
        item.Choose(Cand("v-auto"));
        Assert.False(item.Imported);
    }

    [Fact]
    public void ImportIntoAnExistingSessionOnlyFillsWhatIsNotMatchedYet()
    {
        var exported = TwoItemSession(out _, out _);
        var json = TransferExchange.Export(exported, 0);
        var mine = TwoItemSession(out var auto, out var review);
        auto.SetCandidates([]);
        auto.Status = MatchStatus.NotFound;
        review.Choose(Cand("mine"));
        var result = TransferExchange.Import(json, mine);
        Assert.Equal(1, result.Applied);
        Assert.Equal(1, result.Skipped);
        var merged = result.Session!;
        var mergedAuto = merged.Items.Single(i => i.Key == auto.Key);
        var mergedReview = merged.Items.Single(i => i.Key == review.Key);
        Assert.Equal("v-auto", mergedAuto.ChosenId);
        Assert.True(mergedAuto.Imported);
        Assert.Equal("mine", mergedReview.ChosenId);
        Assert.False(mergedReview.Imported);
        // 元の作業は書き換えない（保存・差し替えは呼び出し側が全部読めたときだけ）
        Assert.Null(auto.ChosenId);
    }

    [Fact]
    public void ImportKeepsExcludedAndNeverChoosesACandidateForNotFound()
    {
        var s = TwoItemSession(out var auto, out var review);
        auto.Excluded = true;
        review.SetCandidates([Cand("other", 0.4)]);
        review.ChosenId = null;
        review.Status = MatchStatus.NotFound;
        var imported = TransferExchange.Import(TransferExchange.Export(s, 0), null).Session!;
        var a = imported.Items.Single(i => i.Key == auto.Key);
        var r = imported.Items.Single(i => i.Key == review.Key);
        Assert.True(a.Excluded);
        Assert.Null(r.ChosenId);
        Assert.Equal(MatchStatus.NotFound, r.Status);
        Assert.Empty(TransferPlan.Of(imported, TransferOrigins.All).Likes);
    }

    [Fact]
    public void ImportOfMalformedJsonReturnsAnErrorAndLeavesTheSessionAlone()
    {
        var s = TwoItemSession(out _, out _);
        var good = JsonNode.Parse(TransferExchange.Export(s, 0))!;
        good["items"]![0]!["source"]!["title"] = 1;
        Assert.Equal("json", TransferExchange.Import(good.ToJsonString(), null).Error);
        var dup = JsonNode.Parse(TransferExchange.Export(s, 0))!;
        dup["items"]!.AsArray().Add(JsonNode.Parse(dup["items"]![0]!.ToJsonString()));
        Assert.Equal(2, TransferExchange.Import(dup.ToJsonString(), null).Session!.Items.Count);
    }

    [Fact]
    public async Task SongsAddedBeforeAStopAreNotRecordedAsAlreadyThereOnResume()
    {
        var s = TwoItemSession(out _, out _);
        s.SetWriteOrigins(TransferOrigins.All);
        var w = new FakeWriter();
        using var cancel = new CancellationTokenSource();
        // 作ったあと、足す前に止める
        w.Cancel = cancel;
        w.CancelAfterAdds = 0;
        s.Playlists[0].CreatedPlaylistId = (await w.CreatePlaylistAsync("p", ["v-auto"], default)).Value;
        await Runner(w).WriteAsync(s, cancel.Token);
        w.Cancel = null;
        await Runner(w).WriteAsync(s, default);
        var by = TransferRunner.SummarizeByOrigin(s);
        // v-review は足したのは 2 回目の実行。前からあった扱いにはならない
        Assert.Equal(0, by["review"]["playlist"].Already);
    }
    [Fact]
    public void ImportRejectsOtherFormatsAndNewerVersions()
    {
        Assert.Equal("format", TransferExchange.Import("{\"format\":\"x\",\"version\":1}", null).Error);
        Assert.Equal("newer-version", TransferExchange.Import("{\"format\":\"wave-transfer-matches\",\"version\":99}", null).Error);
        Assert.Equal("json", TransferExchange.Import("not json", null).Error);
    }
}
