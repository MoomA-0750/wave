using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Wave.App.Services;
using Wave.Core.Stats;

namespace Wave.App.Views;

/// <summary>統計の画面。期間（7日・30日・1年・すべて）で、回数・時間・連続日数・よく聴く曲とアーティスト・端末別を出す。</summary>
public sealed partial class StatsPage : Page
{
    private StatsPeriod period = StatsPeriod.Month;

    public StatsPage()
    {
        InitializeComponent();
        Render();
        Loaded += async (_, _) => await ImportHistoryAsync();
    }

    /// <summary>開いたときにも履歴を取り込む（裏でも定期的に取り込んでいる。ListenHistorySync）。</summary>
    private async Task ImportHistoryAsync()
    {
        if (await ListenHistorySync.RunAsync() > 0) Render();
    }

    private async void OnImportTakeout(object sender, RoutedEventArgs e)
    {
        if (App.Window is null) return;
        var picker = new Microsoft.Windows.Storage.Pickers.FileOpenPicker(App.Window.AppWindow.Id);
        picker.FileTypeFilter.Add(".zip");
        picker.FileTypeFilter.Add(".json");
        var file = await picker.PickSingleFileAsync();
        if (file?.Path is not { Length: > 0 } path) return;
        try
        {
            var json = await Task.Run(() => ReadWatchHistory(path));
            if (json is null)
            {
                ImportText.Text = L.T("watch-history.json が見つかりません。Takeout の書き出しで形式を「JSON」にしてください", "watch-history.json not found. Export the history in JSON format");
                return;
            }
            var result = await Task.Run(() => TakeoutImport.Parse(json));
            var added = AppServices.Listens.Import(result.Entries);
            ImportText.Text = L.T($"{added} 件を取り込みました（YouTube Music 以外などの {result.Skipped} 件は飛ばしました）", $"Imported {added} plays (skipped {result.Skipped} other items)");
            Render();
        }
        catch (Exception ex) when (ex is IOException or System.Text.Json.JsonException or InvalidDataException)
        {
            ImportText.Text = L.T("読み込めませんでした", "Couldn't read the file");
        }
    }

    private static string? ReadWatchHistory(string path)
    {
        if (!path.EndsWith(".zip", StringComparison.OrdinalIgnoreCase)) return File.ReadAllText(path);
        using var zip = System.IO.Compression.ZipFile.OpenRead(path);
        var entry = zip.Entries.FirstOrDefault(en => en.FullName.EndsWith("watch-history.json", StringComparison.OrdinalIgnoreCase));
        if (entry is null) return null;
        using var reader = new StreamReader(entry.Open());
        return reader.ReadToEnd();
    }

    private void Render()
    {
        PeriodBar.Children.Clear();
        foreach (var (value, title) in new[]
                 {
                     (StatsPeriod.Week, L.T("7日", "7 days")), (StatsPeriod.Month, L.T("30日", "30 days")),
                     (StatsPeriod.Year, L.T("1年", "1 year")), (StatsPeriod.All, L.T("すべて", "All time")),
                 })
        {
            var chip = new ToggleButton { Content = title, IsChecked = period == value, CornerRadius = new CornerRadius(14), Padding = new Thickness(10, 4, 10, 5) };
            chip.Click += (_, _) =>
            {
                period = value;
                Render();
            };
            PeriodBar.Children.Add(chip);
        }
        Body.Children.Clear();
        var entries = AppServices.Listens.Entries;
        EmptyText.Visibility = Ui.Show(entries.Count == 0);
        EmptyText.Text = AppServices.Settings.RecordListens
            ? L.T("まだ記録がありません。曲を30秒（短い曲は半分）聴くと、ここに数えられます。", "Nothing recorded yet. A song counts once you've listened to 30 seconds (half for short ones).")
            : L.T("聴いた記録は切ってあります（設定）。", "Listening history is turned off (Settings).");
        if (entries.Count == 0) return;
        var s = ListenStats.Summarize(entries, period, DateTimeOffset.UtcNow, TimeZoneInfo.Local);
        var tiles = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 32 };
        tiles.Children.Add(Tile(s.Plays.ToString(), L.T("回聴いた", "plays")));
        tiles.Children.Add(Tile(Duration(s.Seconds), L.T("聴いた時間", "listening time")));
        tiles.Children.Add(Tile(s.DistinctSongs.ToString(), L.T("曲", "songs")));
        tiles.Children.Add(Tile($"{s.CurrentStreak} / {s.LongestStreak}", L.T("連続日数（今 / 最長）", "streak days (now / best)")));
        Body.Children.Add(tiles);
        Body.Children.Add(Section(L.T("よく聴く曲", "Top songs"), s.TopSongs, withSub: true));
        Body.Children.Add(Section(L.T("よく聴くアーティスト", "Top artists"), s.TopArtists, withSub: false));
        if (s.ByDevice.Count > 0)
            Body.Children.Add(Section(L.T("端末別", "By device"), s.ByDevice.Select(r => r with { Name = DeviceName(r.Name) }).ToList(), withSub: false));
    }

    private static string DeviceName(string id) => id == HistoryImport.DeviceId ? L.T("YouTube Music の履歴（全端末）", "YouTube Music history (all devices)") : id == AppServices.Listens.DeviceId ? L.T("この端末", "This device") : L.T("端末 ", "Device ") + id[..Math.Min(6, id.Length)];

    private static string Duration(long seconds) => seconds >= 3600 ? L.T($"{seconds / 3600} 時間 {seconds % 3600 / 60} 分", $"{seconds / 3600} h {seconds % 3600 / 60} m") : L.T($"{seconds / 60} 分", $"{seconds / 60} min");

    private static StackPanel Tile(string value, string label)
    {
        var tile = new StackPanel { Spacing = 2 };
        tile.Children.Add(new TextBlock { Text = value, FontSize = 32, FontWeight = Microsoft.UI.Text.FontWeights.Bold });
        tile.Children.Add(new TextBlock { Text = label, Style = (Style)Application.Current.Resources["SubtleTextStyle"], FontSize = 12 });
        return tile;
    }

    private static StackPanel Section(string title, IReadOnlyList<Ranked> rows, bool withSub)
    {
        var section = new StackPanel { Spacing = 4 };
        section.Children.Add(new TextBlock { Text = title, Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"], FontSize = 18, Margin = new Thickness(0, 0, 0, 4) });
        var rank = 1;
        foreach (var r in rows)
        {
            var line = new Grid { ColumnSpacing = 12 };
            line.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(28) });
            line.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            line.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var number = new TextBlock { Text = (rank++).ToString(), Style = (Style)Application.Current.Resources["SubtleTextStyle"] };
            var name = new TextBlock { Text = withSub && r.Sub is { Length: > 0 } ? $"{r.Name} • {r.Sub}" : r.Name, TextTrimming = TextTrimming.CharacterEllipsis };
            var count = new TextBlock { Text = L.T($"{r.Plays} 回", $"{r.Plays} plays"), Style = (Style)Application.Current.Resources["SubtleTextStyle"] };
            Grid.SetColumn(name, 1);
            Grid.SetColumn(count, 2);
            line.Children.Add(number);
            line.Children.Add(name);
            line.Children.Add(count);
            section.Children.Add(line);
        }
        return section;
    }
}
