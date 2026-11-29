using Wave.Core.Stats;

namespace Wave.App.Services;

/// <summary>
/// YouTube Music の再生履歴（全端末ぶん）を聴取ログへ取り込む。履歴の窓口は直近の約 200 曲（今日・昨日ほど。続きのページは無い）しか返さないので、
/// 開いたときだけでなく、起動後と数時間おきに裏で取り込んで、取りこぼしを減らす（ログに残したものは消えない）。
/// 古い期間は Google の「データのダウンロード」（Takeout）から取り込む予定。
/// </summary>
public static class ListenHistorySync
{
    private const int MaxPages = 100;
    private static readonly TimeSpan Every = TimeSpan.FromHours(3);
    private static int running;

    /// <summary>取り込んだ件数。ログイン前・切ってあるとき・別の取り込み中は 0。</summary>
    public static async Task<int> RunAsync()
    {
        if (!AppServices.Settings.RecordListens || !AppServices.Client.IsLoggedIn) return 0;
        if (Interlocked.Exchange(ref running, 1) == 1) return 0;
        try
        {
            // 続きがあれば尽きるまで読む。区切りは同じ題が次のページにも続くので、全部集めてから 1 回で変換する
            var sections = new List<Wave.Core.Music.HistorySection>();
            string? token = null;
            for (var page = 0; page < MaxPages; page++)
            {
                var result = await AppServices.Music.HistoryAsync(token);
                if (!result.IsOk) break;
                sections.AddRange(result.Value!.Sections);
                var next = result.Value.Continuation;
                if (next is null || next == token) break;
                token = next;
            }
            if (sections.Count == 0) return 0;
            var entries = HistoryImport.ToEntries(sections, DateTimeOffset.UtcNow, TimeZoneInfo.Local, AppServices.Listens.Entries);
            var added = AppServices.Listens.Import(entries);
            AppPaths.Log($"stats history sections={sections.Count} songs={sections.Sum(s => s.Songs.Count)} added={added}");
            return added;
        }
        finally
        {
            Volatile.Write(ref running, 0);
        }
    }

    /// <summary>起動後に 1 回、そのあと数時間おきに取り込む。ログインするまでは待つ。</summary>
    public static async Task LoopAsync()
    {
        while (true)
        {
            await Task.Delay(TimeSpan.FromSeconds(20));
            try
            {
                if (AppServices.Client.IsLoggedIn) await RunAsync();
            }
            catch (Exception e) when (e is not OperationCanceledException)
            {
                AppPaths.Log($"stats history sync failed {e.GetType().Name}");
            }
            await Task.Delay(Every);
        }
    }
}
