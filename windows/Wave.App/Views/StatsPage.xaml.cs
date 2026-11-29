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

    private const string TakeoutUrl = "https://takeout.google.com/";
    private const string SpotifyPrivacyUrl = "https://www.spotify.com/account/privacy/";

    /// <summary>履歴の取り込みの案内。Google（Takeout）と Spotify の書き出し方、ドラッグして置く場所、エクスプローラーから選ぶボタン。</summary>
    private async void OnImportTakeout(object sender, RoutedEventArgs e)
    {
        if (XamlRoot is null) return;
        var result = new TextBlock { TextWrapping = TextWrapping.Wrap, Style = (Style)Application.Current.Resources["SubtleTextStyle"] };
        var hint = new TextBlock { Text = L.T("ここに ZIP・JSON・フォルダをドラッグして置く", "Drag a ZIP, JSON or folder here"), HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
        var zone = new Border
        {
            AllowDrop = true,
            MinHeight = 110,
            CornerRadius = new CornerRadius(8),
            BorderThickness = new Thickness(2),
            BorderBrush = (Microsoft.UI.Xaml.Media.Brush)Application.Current.Resources["ControlStrongStrokeColorDefaultBrush"],
            Background = (Microsoft.UI.Xaml.Media.Brush)Application.Current.Resources["ControlFillColorSecondaryBrush"],
            Child = hint,
        };
        zone.DragOver += (_, args) =>
        {
            args.AcceptedOperation = Windows.ApplicationModel.DataTransfer.DataPackageOperation.Copy;
            args.DragUIOverride.Caption = L.T("取り込む", "Import");
        };
        zone.Drop += async (_, args) =>
        {
            if (!args.DataView.Contains(Windows.ApplicationModel.DataTransfer.StandardDataFormats.StorageItems)) return;
            var items = await args.DataView.GetStorageItemsAsync();
            result.Text = await ImportPathsAsync(items.Select(item => item.Path).Where(path => !string.IsNullOrEmpty(path)).ToList());
        };
        var pick = new Button { Content = L.T("エクスプローラーから選ぶ…", "Choose from Explorer…") };
        pick.Click += async (_, _) =>
        {
            if (App.Window is null) return;
            var picker = new Microsoft.Windows.Storage.Pickers.FileOpenPicker(App.Window.AppWindow.Id);
            picker.FileTypeFilter.Add(".zip");
            picker.FileTypeFilter.Add(".json");
            var files = await picker.PickMultipleFilesAsync();
            if (files is { Count: > 0 }) result.Text = await ImportPathsAsync(files.Select(f => f.Path).Where(path => !string.IsNullOrEmpty(path)).ToList());
        };
        var panel = new StackPanel { Spacing = 10, MinWidth = 460 };
        panel.Children.Add(Guide(L.T("Google（YouTube Music の履歴）", "Google (YouTube Music history)"),
            L.T("Google のデータのダウンロード（Takeout）で「YouTube と YouTube Music」の「履歴」だけを選び、形式を「JSON」にして書き出します。届いた ZIP をそのまま置けます。", "In Google Takeout, pick only the “History” of “YouTube and YouTube Music”, set the format to JSON and export. Drop the ZIP as is."),
            "takeout.google.com", TakeoutUrl));
        panel.Children.Add(Guide(L.T("Spotify の履歴", "Spotify history"),
            L.T("Spotify のアカウントのプライバシー設定の「データのダウンロード」で「Extended streaming history（拡張版）」を依頼すると、全期間が入ります（数日かかります）。通常のアカウントデータの ZIP は直近 1 年です。", "In Spotify's privacy settings, request “Extended streaming history” for all years (takes a few days). The regular account data ZIP covers about a year."),
            "spotify.com/account/privacy", SpotifyPrivacyUrl));
        panel.Children.Add(zone);
        panel.Children.Add(pick);
        panel.Children.Add(result);
        await new ContentDialog
        {
            Title = L.T("履歴を取り込む", "Import listening history"),
            Content = new ScrollViewer { Content = panel, MaxHeight = 560 },
            CloseButtonText = L.T("閉じる", "Close"),
            XamlRoot = XamlRoot,
        }.ShowAsync();
        Render();
    }

    private static StackPanel Guide(string title, string text, string linkText, string url)
    {
        var guide = new StackPanel { Spacing = 2 };
        guide.Children.Add(new TextBlock { Text = title, Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"] });
        guide.Children.Add(new TextBlock { Text = text, TextWrapping = TextWrapping.Wrap, Style = (Style)Application.Current.Resources["SubtleTextStyle"] });
        guide.Children.Add(new HyperlinkButton { Content = linkText, NavigateUri = new Uri(url), Padding = new Thickness(0, 2, 0, 2) });
        return guide;
    }

    /// <summary>置かれた・選ばれたファイルやフォルダから、Google の視聴履歴と Spotify の再生履歴を探して取り込む。</summary>
    internal static async Task<string> ImportPathsAsync(IReadOnlyList<string> paths)
    {
        try
        {
            var google = 0;
            var spotify = 0;
            var found = 0;
            await Task.Run(() =>
            {
                foreach (var (name, read) in Candidates(paths))
                {
                    var text = read();
                    if (name.EndsWith("watch-history.json", StringComparison.OrdinalIgnoreCase))
                    {
                        found++;
                        google += AppServices.Listens.Import(TakeoutImport.Parse(text).Entries);
                    }
                    else if (SpotifyHistoryImport.IsHistoryFile(name))
                    {
                        found++;
                        spotify += AppServices.Listens.ImportSpotify(SpotifyHistoryImport.Parse(text).Entries);
                    }
                }
            });
            if (found == 0) return L.T("履歴のファイルが見つかりません（watch-history.json、Streaming_History_Audio_*.json、StreamingHistory_music_*.json）。Google は JSON 形式で書き出してください", "No history files found (watch-history.json, Streaming_History_Audio_*.json, StreamingHistory_music_*.json). Export Google data in JSON format");
            return L.T($"取り込みました: Google {google} 件、Spotify {spotify} 件（すでにある分・30 秒に満たない分などは飛ばしました）", $"Imported: Google {google}, Spotify {spotify} (duplicates and plays under 30 s skipped)");
        }
        catch (Exception ex) when (ex is IOException or System.Text.Json.JsonException or InvalidDataException or UnauthorizedAccessException)
        {
            AppPaths.Log($"stats import failed {ex.GetType().Name} {ex.Message}");
            return L.T("読み込めませんでした", "Couldn't read the files");
        }
    }

    /// <summary>ZIP・フォルダ・JSON から、履歴らしい JSON の (名前, 中身を読む関数) を挙げる。</summary>
    private static IEnumerable<(string Name, Func<string> Read)> Candidates(IReadOnlyList<string> paths)
    {
        foreach (var path in paths)
        {
            if (Directory.Exists(path))
            {
                foreach (var file in Directory.EnumerateFiles(path, "*.json", SearchOption.AllDirectories).ToList())
                    if (IsHistoryName(file)) yield return (file, () => File.ReadAllText(file));
            }
            else if (path.EndsWith(".zip", StringComparison.OrdinalIgnoreCase))
            {
                using var zip = System.IO.Compression.ZipFile.OpenRead(path);
                foreach (var entry in zip.Entries.Where(en => IsHistoryName(en.FullName)).ToList())
                {
                    using var reader = new StreamReader(entry.Open());
                    var text = reader.ReadToEnd();
                    yield return (entry.FullName, () => text);
                }
            }
            else if (IsHistoryName(path) || path.EndsWith(".json", StringComparison.OrdinalIgnoreCase)) yield return (path, () => File.ReadAllText(path));
        }
    }

    private static bool IsHistoryName(string name) => name.EndsWith("watch-history.json", StringComparison.OrdinalIgnoreCase) || SpotifyHistoryImport.IsHistoryFile(name);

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

    private static string DeviceName(string id) => id.StartsWith(SpotifyHistoryImport.DevicePrefix, StringComparison.Ordinal) ? "Spotify（" + id[SpotifyHistoryImport.DevicePrefix.Length..] + "）" : id == TakeoutImport.DeviceId ? L.T("Google のデータ（Takeout）", "Google data (Takeout)") : id == HistoryImport.DeviceId ? L.T("YouTube Music の履歴（全端末）", "YouTube Music history (all devices)") : id == AppServices.Listens.DeviceId ? L.T("この端末", "This device") : L.T("端末 ", "Device ") + id[..Math.Min(6, id.Length)];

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
