using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Data;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Wave.App.Controls;
using Wave.App.Services;
using Wave.Core.Music;
using Wave.Core.Stats;

namespace Wave.App.Views;

/// <summary>再生履歴の区切り（「今日」など）。</summary>
public sealed class HistoryGroup(string title, IEnumerable<TrackRow> rows) : System.Collections.ObjectModel.ObservableCollection<TrackRow>(rows)
{
    public string Title { get; } = title;
}

/// <summary>
/// 統計と再生履歴の画面。期間（7日・30日・1年・すべて・日付の範囲）で、回数・時間・連続日数・よく聴く曲とアーティスト・端末別を出し、
/// 下に同じ期間の聴いた順の履歴を並べる。曲の行は、アルバムなどの曲の一覧と同じ行（文字の大きさ・アートワーク）。
/// </summary>
public sealed partial class StatsPage : Page
{
    private enum Mode { Week, Month, Year, All, Custom }

    private const int HistoryStep = 100;
    private Mode mode = Mode.Month;
    private DateOnly customFrom = DateOnly.FromDateTime(DateTime.Today.AddDays(-30));
    private DateOnly customTo = DateOnly.FromDateTime(DateTime.Today);
    private List<ListenEntry> recent = [];
    private int historyShown;
    private System.Collections.ObjectModel.ObservableCollection<HistoryGroup> historyGroups = [];
    private DateOnly? lastDay;
    private bool loadingMore;
    private int renderVersion;
    private bool settingPickers;

    public StatsPage()
    {
        InitializeComponent();
        settingPickers = true;
        FromPicker.Date = new DateTimeOffset(customFrom.ToDateTime(TimeOnly.MinValue));
        ToPicker.Date = new DateTimeOffset(customTo.ToDateTime(TimeOnly.MinValue));
        settingPickers = false;
        Render();
        Unloaded += (_, _) =>
        {
            AppServices.Player.PropertyChanged -= OnPlayerChanged;
            AppServices.Connect.StatsRemoteChanged -= OnRemoteStats;
        };
        Loaded += async (_, _) =>
        {
            AppServices.Player.PropertyChanged -= OnPlayerChanged;
            AppServices.Player.PropertyChanged += OnPlayerChanged;
            AppServices.Connect.StatsRemoteChanged -= OnRemoteStats;
            AppServices.Connect.StatsRemoteChanged += OnRemoteStats;
            HookScroll();
            await ImportHistoryAsync();
        };
    }

    /// <summary>ほかの端末の聴取ログが届いた: 開いたままの統計を読み直す（1 秒にまとめる。届くたびに作り直さない）。</summary>
    private void OnRemoteStats()
    {
        if (Interlocked.Exchange(ref remoteRender, 1) == 1) return;
        _ = Task.Delay(1_000).ContinueWith(_ => DispatcherQueue.TryEnqueue(() =>
        {
            Interlocked.Exchange(ref remoteRender, 0);
            Render();
        }));
    }

    private int remoteRender;

    /// <summary>今鳴っている曲の印（行の左の再生中マークと題名の色）を、曲が替わるたびに付け直す。</summary>
    private void OnPlayerChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName != nameof(PlayerService.Current)) return;
        var id = AppServices.Player.Current?.VideoId;
        DispatcherQueue.TryEnqueue(() =>
        {
            TrackRow.MarkCurrent(topRows, id);
            foreach (var group in historyGroups) TrackRow.MarkCurrent(group, id);
        });
    }

    /// <summary>一番下の近くまで来たら、続きを自動で足す（「もっと見る」は予備）。</summary>
    private void HookScroll()
    {
        if (FindScrollViewer(HistoryList) is not { } scroll) return;
        scroll.ViewChanged += (_, _) =>
        {
            if (MoreButton.Visibility == Visibility.Visible && !loadingMore && scroll.ScrollableHeight > 0 && scroll.VerticalOffset >= scroll.ScrollableHeight - 600)
                OnMore(this, new RoutedEventArgs());
        };
    }

    private static ScrollViewer? FindScrollViewer(DependencyObject root)
    {
        for (var i = 0; i < Microsoft.UI.Xaml.Media.VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = Microsoft.UI.Xaml.Media.VisualTreeHelper.GetChild(root, i);
            if (child is ScrollViewer sv) return sv;
            if (FindScrollViewer(child) is { } found) return found;
        }
        return null;
    }

    /// <summary>開いたときにも履歴を取り込む（裏でも定期的に取り込んでいる。ListenHistorySync）。</summary>
    private async Task ImportHistoryAsync()
    {
        if (await ListenHistorySync.RunAsync() > 0) Render();
    }

    /// <summary>
    /// どの日も選べる。開始日を終了日より後にしたら終了日を同じ日に、終了日を開始日より前にしたら開始日を同じ日に、もう一方を合わせる。
    /// 描き直しは、日付の窓が閉じ終わってから行う。
    /// </summary>
    private void OnRangeChanged(CalendarDatePicker sender, CalendarDatePickerDateChangedEventArgs args)
    {
        if (settingPickers) return;
        if (FromPicker.Date is not { } from || ToPicker.Date is not { } to) return;
        settingPickers = true;
        try
        {
            if (ReferenceEquals(sender, FromPicker) && from > to) ToPicker.Date = to = from;
            else if (ReferenceEquals(sender, ToPicker) && to < from) FromPicker.Date = from = to;
        }
        finally
        {
            settingPickers = false;
        }
        customFrom = DateOnly.FromDateTime(from.DateTime);
        customTo = DateOnly.FromDateTime(to.DateTime);
        if (mode == Mode.Custom) DispatcherQueue.TryEnqueue(Render);
    }

    /// <summary>履歴を続けて出す。今の並びの下に足すだけで、上へ戻らない。</summary>
    internal void DebugScrollEnd()
    {
        var sv = FindScrollViewer(HistoryList);
        AppPaths.Log($"stats scroll found={sv is not null} extent={sv?.ScrollableHeight}");
        sv?.ChangeView(null, sv.ScrollableHeight, null, true);
    }

    internal void DebugMore() => OnMore(this, new RoutedEventArgs());

    private async void OnMore(object sender, RoutedEventArgs e)
    {
        if (loadingMore) return;
        loadingMore = true;
        try
        {
            await AppendHistoryAsync(renderVersion);
        }
        catch (Exception ex) when (ex is not OutOfMemoryException)
        {
            AppPaths.Log($"stats more failed {ex.GetType().Name} {ex.Message}");
        }
        finally
        {
            loadingMore = false;
        }
    }

    private int pendingArt;
    private System.Collections.ObjectModel.ObservableCollection<TrackRow> topRows = [];
    private readonly System.Runtime.CompilerServices.ConditionalWeakTable<TrackRow, ListenEntry> rowEntry = [];

    private TrackRow MakeRow(int number, Song song, string note, ListenEntry e)
    {
        var row = new TrackRow(number, song) { Note = note, Menu = r => RowMenu(r, e) };
        row.IsCurrent = song.VideoId == AppServices.Player.Current?.VideoId;
        rowEntry.Add(row, e);
        return row;
    }

    private static bool Unmatched(Song song) => song.VideoId.StartsWith("spotify:", StringComparison.Ordinal);

    /// <summary>
    /// 行のメニュー。見つからなかった曲（Spotify の取り込みで対応が無いもの）は対応づけとリンクのコピーだけ。
    /// それ以外は曲の通常のメニューの末尾に足す（再生できない曲・違う曲に当たってしまった曲を、別の曲へ直せるように）。
    /// </summary>
    private MenuFlyout RowMenu(TrackRow row, ListenEntry e)
    {
        var menu = Unmatched(row.Song) ? new MenuFlyout() : SongMenu.Build(row.Song);
        if (menu.Items.Count > 0) menu.Items.Add(new MenuFlyoutSeparator());
        var match = new MenuFlyoutItem { Text = L.T("別の YouTube Music の曲に対応づける…", "Match to another YouTube Music song…"), Icon = new FontIcon { Glyph = "\uE721" } };
        if (Unmatched(row.Song)) match.Text = L.T("YouTube Music の曲に対応づける…", "Match to a YouTube Music song…");
        match.Click += async (_, _) => await MatchDialogAsync(e);
        menu.Items.Add(match);
        if (e.Source == ListenStats.SourceSpotifyImport)
        {
            var copy = new MenuFlyoutItem { Text = L.T("Spotify のリンクをコピー", "Copy Spotify link"), Icon = new FontIcon { Glyph = "\uE8C8" } };
            copy.Click += (_, _) =>
            {
                var data = new Windows.ApplicationModel.DataTransfer.DataPackage();
                data.SetText(SpotifyLink(e));
                Windows.ApplicationModel.DataTransfer.Clipboard.SetContent(data);
            };
            menu.Items.Add(copy);
        }
        return menu;
    }

    /// <summary>Spotify の曲のリンク。記録に曲の URI があればその曲、無ければ（通常版の書き出し）曲名とアーティストでの検索のリンク。</summary>
    internal static string SpotifyLink(ListenEntry e)
    {
        const string Marker = "spotify:track:";
        var i = e.VideoId.IndexOf(Marker, StringComparison.Ordinal);
        if (i >= 0 && e.VideoId[(i + Marker.Length)..] is { Length: > 0 } id) return "https://open.spotify.com/track/" + id;
        return "https://open.spotify.com/search/" + Uri.EscapeDataString($"{e.Title} {e.Artist}");
    }

    /// <summary>YouTube Music で曲を探して選び、この曲名・アーティストの対応として覚える。</summary>
    private async Task MatchDialogAsync(ListenEntry e)
    {
        if (XamlRoot is null) return;
        var box = new TextBox { Text = $"{e.Title} {e.Artist}", HorizontalAlignment = HorizontalAlignment.Stretch };
        var search = new Button { Content = L.T("探す", "Search") };
        var list = new ListView { Height = 320, SelectionMode = ListViewSelectionMode.Single };
        var note = new TextBlock { Style = (Style)Application.Current.Resources["SubtleTextStyle"], TextWrapping = TextWrapping.Wrap };
        var found = new List<Song>();
        var dialog = new ContentDialog
        {
            Title = L.T("YouTube Music の曲に対応づける", "Match to a YouTube Music song"),
            PrimaryButtonText = L.T("対応づける", "Match"),
            CloseButtonText = L.T("閉じる", "Close"),
            IsPrimaryButtonEnabled = false,
            XamlRoot = XamlRoot,
        };
        async Task Search()
        {
            note.Text = L.T("探しています…", "Searching…");
            var result = await AppServices.Music.SearchSongsAsync(box.Text.Trim());
            found = result.IsOk ? result.Value!.Songs.ToList() : [];
            list.Items.Clear();
            foreach (var song in found)
            {
                var row = new Grid { ColumnSpacing = 12, Height = 48 };
                row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
                row.Children.Add(new Border { Width = 40, Height = 40, CornerRadius = new CornerRadius(4), Background = (Brush)Application.Current.Resources["ControlFillColorSecondaryBrush"], Child = new Image { Source = Ui.Small(song.ThumbnailUrl), Stretch = Stretch.UniformToFill } });
                var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
                text.Children.Add(new TextBlock { Text = song.Title, TextTrimming = TextTrimming.CharacterEllipsis });
                text.Children.Add(new TextBlock { Text = song.Subtitle, Style = (Style)Application.Current.Resources["SubtleTextStyle"], TextTrimming = TextTrimming.CharacterEllipsis });
                Grid.SetColumn(text, 1);
                row.Children.Add(text);
                list.Items.Add(row);
            }
            note.Text = result.IsOk ? (found.Count == 0 ? L.T("見つかりませんでした。言葉を変えて探してください", "Nothing found. Try different words") : "") : L.T("検索できませんでした", "Search failed");
        }
        search.Click += async (_, _) => await Search();
        box.KeyDown += async (_, args) =>
        {
            if (args.Key == Windows.System.VirtualKey.Enter) await Search();
        };
        list.SelectionChanged += (_, _) => dialog.IsPrimaryButtonEnabled = list.SelectedIndex >= 0;
        var panel = new StackPanel { Spacing = 10, Width = 460 };
        panel.Children.Add(new TextBlock { Text = $"{e.Title} • {e.Artist}", Style = (Style)Application.Current.Resources["SubtleTextStyle"], TextWrapping = TextWrapping.Wrap });
        var bar = new Grid { ColumnSpacing = 8 };
        bar.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        bar.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        bar.Children.Add(box);
        Grid.SetColumn(search, 1);
        bar.Children.Add(search);
        panel.Children.Add(bar);
        panel.Children.Add(list);
        panel.Children.Add(note);
        dialog.Content = panel;
        _ = Search();
        if (await dialog.ShowAsync() != ContentDialogResult.Primary || list.SelectedIndex < 0 || list.SelectedIndex >= found.Count) return;
        ListenArtwork.SetMatch(e, found[list.SelectedIndex]);
        RefreshMatched(e);
    }

    /// <summary>対応づけた曲と同じ曲名・アーティストの行を、新しい曲に差し替える（スクロールはそのまま）。</summary>
    private void RefreshMatched(ListenEntry changed)
    {
        void Swap(IList<TrackRow> list)
        {
            for (var i = 0; i < list.Count; i++)
            {
                if (!rowEntry.TryGetValue(list[i], out var entry) || entry.Title != changed.Title || entry.Artist != changed.Artist) continue;
                list[i] = MakeRow(list[i].Number, ListenArtwork.Quick(entry).Song, list[i].Note, entry);
            }
        }
        Swap(topRows);
        foreach (var group in historyGroups) Swap(group);
    }

    /// <summary>行は覚えてある分だけでまず出し、探していない曲は裏で探して、見つかった行から差し替える（待たせない）。</summary>
    private void Upgrade(IList<TrackRow> list, TrackRow row, ListenEntry e, int version)
    {
        pendingArt++;
        LoadingRing.IsActive = true;
        _ = Task.Run(async () =>
        {
            Song? found = null;
            try
            {
                found = await ListenArtwork.SongAsync(e);
            }
            catch (Exception ex) when (ex is not OutOfMemoryException)
            {
                AppPaths.Log($"stats artwork failed {ex.GetType().Name}");
            }
            DispatcherQueue.TryEnqueue(() =>
            {
                if (version == renderVersion && found is not null && found != row.Song)
                {
                    var i = list.IndexOf(row);
                    if (i >= 0 && rowEntry.TryGetValue(row, out var entry)) list[i] = MakeRow(row.Number, found, row.Note, entry);
                }
                if (--pendingArt <= 0)
                {
                    pendingArt = 0;
                    LoadingRing.IsActive = false;
                    ListenArtwork.Save();
                }
            });
        });
    }

    private Task AppendHistoryAsync(int version)
    {
        var chunk = recent.Skip(historyShown).Take(HistoryStep).ToList();
        var local = TimeZoneInfo.Local;
        var n = historyShown + 1;
        var asked = new HashSet<string>();
        foreach (var e in chunk)
        {
            var at = TimeZoneInfo.ConvertTime(DateTimeOffset.FromUnixTimeMilliseconds(e.PlayedAtMs), local);
            var day = DateOnly.FromDateTime(at.Date);
            var (song, known) = ListenArtwork.Quick(e);
            var row = MakeRow(n++, song, at.ToString("HH:mm"), e);
            if (lastDay != day || historyGroups.Count == 0)
            {
                historyGroups.Add(new HistoryGroup(DayTitle(day), []));
                lastDay = day;
            }
            var group = historyGroups[^1];
            group.Add(row);
            if (!known) Upgrade(group, row, e, version);
        }
        historyShown += chunk.Count;
        AppPaths.Log($"stats history shown={historyShown} of={recent.Count} groups={historyGroups.Count} items={historyGroups.Sum(g => g.Count)}");
        HistoryTitle.Visibility = Ui.Show(historyShown > 0);
        MoreButton.Visibility = Ui.Show(historyShown < recent.Count);
        return Task.CompletedTask;
    }

    /// <summary>履歴の行を押したら、その行から下へ、画面に出ている順でキューに入れて再生する。</summary>
    private void OnItemClick(object sender, ItemClickEventArgs e)
    {
        if (e.ClickedItem is TrackRow row) PlayFrom(historyGroups.SelectMany(g => g).ToList(), row);
    }

    /// <summary>
    /// 一覧に出ている順のまま、押した行から流す（一覧の上の曲も、キューの前に残る）。
    /// Spotify の取り込みで YouTube Music に見つからなかった曲は再生できないので、キューに入れない。
    /// </summary>
    private static void PlayFrom(IReadOnlyList<TrackRow> rows, TrackRow clicked)
    {
        var playable = rows.Where(r => !Unmatched(r.Song)).ToList();
        var index = playable.IndexOf(clicked);
        if (index < 0) return;
        AppServices.Player.PlayList(playable.Select(r => r.Song).ToList(), index);
    }

    /// <summary>よく聴く曲の行（ItemsControl）。行の「その他」ボタンを押したときは再生しない。</summary>
    private void OnTopSongTapped(object sender, TappedRoutedEventArgs e)
    {
        for (var d = e.OriginalSource as DependencyObject; d is not null; d = Microsoft.UI.Xaml.Media.VisualTreeHelper.GetParent(d))
            if (d is Button) return;
        if ((e.OriginalSource as FrameworkElement)?.DataContext is TrackRow row) PlayFrom(topRows.ToList(), row);
    }

    private const string TakeoutUrl = "https://takeout.google.com/";

    /// <summary>履歴の取り込みの案内。Google（Takeout）と Spotify の書き出し方、ドラッグして置く場所、エクスプローラーから選ぶボタン。</summary>
    private async void OnImportTakeout(object sender, RoutedEventArgs e)
    {
        if (XamlRoot is null) return;
        var result = new TextBlock { TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.None, MaxLines = 0, Style = (Style)Application.Current.Resources["SubtleTextStyle"] };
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
        var panel = new StackPanel { Spacing = 10, Width = 460 };
        panel.Children.Add(Guide(L.T("Google（YouTube Music の履歴）", "Google (YouTube Music history)"),
            L.T("Google のデータのダウンロード（Takeout）で「YouTube と YouTube Music」の「履歴」だけを選び、形式を「JSON」にして書き出します。届いた ZIP をそのまま置けます。", "In Google Takeout, pick only the “History” of “YouTube and YouTube Music”, set the format to JSON and export. Drop the ZIP as is."),
            "takeout.google.com", TakeoutUrl));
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
        guide.Children.Add(new TextBlock { Text = text, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.None, MaxLines = 0, Style = (Style)Application.Current.Resources["SubtleTextStyle"] });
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

    private (long Since, long Until) Range(DateTimeOffset now)
    {
        var until = now.ToUnixTimeMilliseconds();
        return mode switch
        {
            Mode.Week => (now.AddDays(-7).ToUnixTimeMilliseconds(), until),
            Mode.Month => (now.AddDays(-30).ToUnixTimeMilliseconds(), until),
            Mode.Year => (now.AddDays(-365).ToUnixTimeMilliseconds(), until),
            Mode.Custom => ListenStats.RangeMs(customFrom, customTo, TimeZoneInfo.Local),
            _ => (long.MinValue, until),
        };
    }

    private async void Render()
    {
        var version = ++renderVersion;
        PeriodBar.Children.Clear();
        foreach (var (value, title) in new[]
                 {
                     (Mode.Week, L.T("7日", "7 days")), (Mode.Month, L.T("30日", "30 days")), (Mode.Year, L.T("1年", "1 year")),
                     (Mode.All, L.T("すべて", "All time")), (Mode.Custom, L.T("期間を指定", "Custom range")),
                 })
        {
            var chip = new ToggleButton { Content = title, IsChecked = mode == value, CornerRadius = new CornerRadius(14), Padding = new Thickness(10, 4, 10, 5) };
            chip.Click += (_, _) =>
            {
                mode = value;
                Render();
            };
            PeriodBar.Children.Add(chip);
        }
        RangeBar.Visibility = Ui.Show(mode == Mode.Custom);
        Body.Children.Clear();
        HistoryList.ItemsSource = null;
        recent = [];
        historyShown = 0;
        lastDay = null;
        historyGroups = [];
        HistoryTitle.Visibility = Visibility.Collapsed;
        MoreButton.Visibility = Visibility.Collapsed;
        var entries = AppServices.Listens.Entries;
        EmptyText.Visibility = Ui.Show(entries.Count == 0);
        EmptyText.Text = AppServices.Settings.RecordListens
            ? L.T("まだ記録がありません。曲を30秒（短い曲は半分）聴くと、ここに数えられます。", "Nothing recorded yet. A song counts once you've listened to 30 seconds (half for short ones).")
            : L.T("聴いた記録は切ってあります（設定）。", "Listening history is turned off (Settings).");
        if (entries.Count == 0) return;

        var now = DateTimeOffset.UtcNow;
        var s = mode == Mode.Custom
            ? ListenStats.Summarize(entries, customFrom, customTo, now, TimeZoneInfo.Local)
            : ListenStats.Summarize(entries, mode switch { Mode.Week => StatsPeriod.Week, Mode.Month => StatsPeriod.Month, Mode.Year => StatsPeriod.Year, _ => StatsPeriod.All }, now, TimeZoneInfo.Local);
        var tiles = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 32 };
        tiles.Children.Add(Tile(s.Plays.ToString(), L.T("回聴いた", "plays")));
        tiles.Children.Add(Tile(Duration(s.Seconds), L.T("聴いた時間", "listening time")));
        tiles.Children.Add(Tile(s.DistinctSongs.ToString(), L.T("曲", "songs")));
        tiles.Children.Add(Tile($"{s.CurrentStreak} / {s.LongestStreak}", L.T("連続日数（今 / 最長）", "streak days (now / best)")));
        Body.Children.Add(tiles);
        if (s.LongestStart is { } from && s.LongestEnd is { } to)
            Body.Children.Add(new TextBlock { Text = L.T($"最長の連続は {from:yyyy-MM-dd} 〜 {to:yyyy-MM-dd}（期間にかかわらず全記録から数えた日数。この間は毎日 1 曲以上）", $"Longest streak: {from:yyyy-MM-dd} to {to:yyyy-MM-dd} (counted over all records, regardless of the period above)"), TextWrapping = TextWrapping.Wrap, Style = (Style)Application.Current.Resources["SubtleTextStyle"] });

        var (since, until) = Range(now);
        recent = entries.Where(e => e.PlayedAtMs >= since && e.PlayedAtMs <= until).OrderByDescending(e => e.PlayedAtMs).ToList();

        // 覚えてある分でまず全部出し、アートワークの無い行は裏で探して差し替える
        try
        {
            var firstOf = entries.GroupBy(e => e.VideoId).ToDictionary(g => g.Key, g => g.First());
            var n = 1;
            topRows = [];
            var topEntries = new List<ListenEntry>();
            foreach (var r in s.TopSongs)
            {
                var entry = firstOf[r.Key];
                topEntries.Add(entry);
                topRows.Add(MakeRow(n++, ListenArtwork.Quick(entry).Song, L.T($"{r.Plays} 回", $"{r.Plays} plays"), entry));
            }
            Body.Children.Add(SongSection(L.T("よく聴く曲", "Top songs"), topRows));
            for (var i = 0; i < topRows.Count; i++)
                if (!ListenArtwork.Quick(topEntries[i]).Known) Upgrade(topRows, topRows[i], topEntries[i], version);
            var artistRep = s.TopArtists.ToDictionary(r => r.Key, r => entries.First(e => e.Artist == r.Key));
            Body.Children.Add(ArtistSection(L.T("よく聴くアーティスト", "Top artists"), s.TopArtists, artistRep, version));
            if (s.ByDevice.Count > 0)
                Body.Children.Add(DeviceSection(L.T("端末別", "By device"), s.ByDevice));

            HistoryList.ItemsSource = new CollectionViewSource { Source = historyGroups, IsSourceGrouped = true }.View;
            await AppendHistoryAsync(version);
        }
        catch (Exception ex) when (ex is not OutOfMemoryException)
        {
            AppPaths.Log($"stats render failed {ex.GetType().Name} {ex.Message}");
        }
    }

    private static string DayTitle(DateOnly day)
    {
        var today = DateOnly.FromDateTime(DateTime.Today);
        return day == today ? L.T("今日", "Today") : day == today.AddDays(-1) ? L.T("昨日", "Yesterday") : day.ToString(L.T("yyyy年M月d日", "MMM d, yyyy"));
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

    private static TextBlock SectionTitle(string title) =>
        new() { Text = title, Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"], FontSize = 18, Margin = new Thickness(0, 0, 0, 4) };

    /// <summary>曲の行は、アルバムなどの曲の一覧と同じ行の見た目（TrackRowTemplate）で並べる。</summary>
    private StackPanel SongSection(string title, System.Collections.ObjectModel.ObservableCollection<TrackRow> rows)
    {
        var section = new StackPanel { Spacing = 4 };
        section.Children.Add(SectionTitle(title));
        var list = new ItemsControl { ItemTemplate = (DataTemplate)Application.Current.Resources["TrackRowTemplate"], ItemsSource = rows };
        list.Tapped += OnTopSongTapped;
        section.Children.Add(list);
        return section;
    }

    private readonly Dictionary<string, string> artistIds = [];

    /// <summary>名前から YouTube Music のアーティストを探す（同じ名前を優先し、無ければ最初の候補）。見つけた ID は覚える。</summary>
    private async Task<string?> ArtistIdAsync(string name)
    {
        if (artistIds.TryGetValue(name, out var known)) return known;
        var result = await AppServices.Music.SearchArtistsAsync(name);
        if (!result.IsOk) return null;
        var items = result.Value!.Items;
        var hit = items.FirstOrDefault(a => string.Equals(a.Name.Trim(), name.Trim(), StringComparison.OrdinalIgnoreCase)) ?? items.FirstOrDefault();
        if (hit is null) return null;
        artistIds[name] = hit.BrowseId;
        return hit.BrowseId;
    }

    /// <summary>そのアーティストの曲を流す（アーティストのページの再生と同じ: 人気の曲から、続けて「すべての曲」）。</summary>
    private async Task PlayArtistByNameAsync(string name, bool? shuffle = null)
    {
        if (await ArtistIdAsync(name) is not { } id) return;
        var result = await AppServices.Music.ArtistAsync(id);
        if (!result.IsOk || result.Value!.TopSongs.Count == 0) return;
        var artist = result.Value;
        var all = artist.AllSongsPlaylistId is { } allId ? AppServices.Music.FullPlaylistAsync(allId) : null;
        await ArtistPage.PlayArtistAsync(AppServices.Player, id, artist.TopSongs, 0, shuffle, all);
    }

    private MenuFlyout ArtistMenu(string name)
    {
        var menu = new MenuFlyout();
        var play = new MenuFlyoutItem { Text = L.T("再生", "Play"), Icon = new FontIcon { Glyph = "\uE768" } };
        play.Click += (_, _) => _ = PlayArtistByNameAsync(name);
        var shuffle = new MenuFlyoutItem { Text = L.T("シャッフル再生", "Shuffle play"), Icon = new FontIcon { Glyph = "\uE8B1" } };
        shuffle.Click += (_, _) => _ = PlayArtistByNameAsync(name, true);
        var open = new MenuFlyoutItem { Text = L.T("アーティストのページを開く", "Open artist page"), Icon = new FontIcon { Glyph = "\uE8A7" } };
        open.Click += async (_, _) =>
        {
            if (await ArtistIdAsync(name) is { } id) Nav.Artist(id);
        };
        menu.Items.Add(play);
        menu.Items.Add(shuffle);
        menu.Items.Add(open);
        return menu;
    }

    private StackPanel ArtistSection(string title, IReadOnlyList<Ranked> rows, Dictionary<string, ListenEntry> reps, int version)
    {
        var section = new StackPanel { Spacing = 0 };
        section.Children.Add(SectionTitle(title));
        var rank = 1;
        foreach (var r in rows)
        {
            var entry = reps[r.Key];
            var (song, known) = ListenArtwork.Quick(entry);
            var name = r.Name;
            var row = Row((rank++).ToString(), Ui.Small(song.ThumbnailUrl), true, r.Name, L.T($"{r.Plays} 回 • {Duration(r.Seconds)}", $"{r.Plays} plays • {Duration(r.Seconds)}"), null,
                () => _ = PlayArtistByNameAsync(name), () => ArtistMenu(name));
            section.Children.Add(row);
            if (known) continue;
            pendingArt++;
            LoadingRing.IsActive = true;
            _ = Task.Run(async () =>
            {
                Song? found = null;
                try { found = await ListenArtwork.SongAsync(entry); }
                catch (Exception ex) when (ex is not OutOfMemoryException) { AppPaths.Log($"stats artwork failed {ex.GetType().Name}"); }
                DispatcherQueue.TryEnqueue(() =>
                {
                    if (version == renderVersion && found?.ThumbnailUrl is { } url && row.Children.OfType<Border>().FirstOrDefault() is { } art)
                        art.Child = new Image { Source = Ui.Small(url), Stretch = Stretch.UniformToFill };
                    if (--pendingArt <= 0)
                    {
                        pendingArt = 0;
                        LoadingRing.IsActive = false;
                        ListenArtwork.Save();
                    }
                });
            });
        }
        return section;
    }

    private static StackPanel DeviceSection(string title, IReadOnlyList<Ranked> rows)
    {
        var section = new StackPanel { Spacing = 0 };
        section.Children.Add(SectionTitle(title));
        var rank = 1;
        foreach (var r in rows)
            section.Children.Add(Row((rank++).ToString(), null, false, DeviceName(r.Name), L.T($"{r.Plays} 回 • {Duration(r.Seconds)}", $"{r.Plays} plays • {Duration(r.Seconds)}"), "\uE770"));
        return section;
    }

    /// <summary>曲の行と同じ寸法（高さ 56・順位 32・画像 40）の行。画像が無いものはアイコン。</summary>
    private static Grid Row(string number, ImageSource? image, bool round, string name, string detail, string? glyph, Action? play = null, Func<MenuFlyout>? menu = null)
    {
        var grid = new Grid { Height = 56, ColumnSpacing = 12, Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(32) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(36) });
        grid.Children.Add(new TextBlock { Text = number, HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Center, Foreground = (Brush)Application.Current.Resources["TextFillColorSecondaryBrush"] });
        var art = new Border { Width = 40, Height = 40, CornerRadius = new CornerRadius(round ? 20 : 4), Background = (Brush)Application.Current.Resources["ControlFillColorSecondaryBrush"] };
        if (image is not null) art.Child = new Image { Source = image, Stretch = Stretch.UniformToFill };
        else if (glyph is not null) art.Child = new FontIcon { Glyph = glyph, FontSize = 18 };
        Grid.SetColumn(art, 1);
        grid.Children.Add(art);
        var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
        text.Children.Add(new TextBlock { Text = name, TextTrimming = TextTrimming.CharacterEllipsis });
        text.Children.Add(new TextBlock { Text = detail, Style = (Style)Application.Current.Resources["SubtleTextStyle"] });
        Grid.SetColumn(text, 2);
        grid.Children.Add(text);
        if (menu is not null)
        {
            var more = new Button { Style = (Style)Application.Current.Resources["IconButtonStyle"], Content = new FontIcon { Glyph = "\uE712", FontSize = 14 } };
            more.Click += (_, _) => menu().ShowAt(more);
            Grid.SetColumn(more, 3);
            grid.Children.Add(more);
        }
        if (play is not null)
            grid.Tapped += (_, e) =>
            {
                for (var d = e.OriginalSource as DependencyObject; d is not null; d = Microsoft.UI.Xaml.Media.VisualTreeHelper.GetParent(d))
                    if (d is Button) return;
                play();
            };
        return grid;
    }
}
