using System.Collections.Specialized;
using System.ComponentModel;
using Microsoft.UI;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Navigation;
using Wave.App.Controls;
using Wave.App.Services;
using Wave.App.Services.Connect;
using Wave.App.Views;
using Wave.Core.Lyrics;
using Wave.Core.Music;
using Wave.Core.Transfer;

namespace Wave.App;

/// <summary>マイライブラリの1行。</summary>
public sealed class LibraryEntry(string title, string? subtitle, string? thumbnailUrl, HomeItem? item, bool isLiked = false, bool isDownloads = false)
{
    public string Title { get; } = title;
    public string? Subtitle { get; } = subtitle;
    public string? ThumbnailUrl { get; } = thumbnailUrl;
    public HomeItem? Item { get; } = item;
    public bool IsLiked { get; } = isLiked;
    /// <summary>ダウンロード（ADR-0016 の 14。押すとダウンロードの画面）。</summary>
    public bool IsDownloads { get; } = isDownloads;
    /// <summary>画像の代わりに絵文字を出す行（高く評価した曲・ダウンロード）。</summary>
    public bool HasGlyph => IsLiked || IsDownloads;
    public string Glyph => IsDownloads ? "\uE896" : "\uEB52";
    public bool IsArtist => Item is HomeItem.ArtistItem;
    public Brush CoverBackground => IsLiked
        ? Ui.LikedCover()
        : IsDownloads ? Ui.DownloadsCover()
        : (Brush)Application.Current.Resources["ControlFillColorSecondaryBrush"];
}

/// <summary>
/// キューの1行。Section はかたまりの最初の行にだけ付く見出し（「再生中」「キューの次の曲」「次に流れる曲」）。
/// IsFlowHeader は「次に流れる曲」の見出しの行（見出しに「消去」を出す）。
/// </summary>
public sealed class QueueEntry(int index, Song song, bool isCurrent, string? section = null, bool isFlowHeader = false, bool isHistory = false)
{
    /// <summary>もう流れた曲（今の曲より前）。押すとその曲に戻る。並べ替えはできない。</summary>
    public bool IsHistory { get; } = isHistory;
    public bool IsFlowHeader { get; } = isFlowHeader;
    public int Index { get; } = index;
    public Song Song { get; } = song;
    public bool IsCurrent { get; } = isCurrent;
    public string? Section { get; } = section;
    public bool HasSection => Section is not null;
}

/// <summary>検索欄の候補（語・曲・アルバム・アーティスト）。</summary>
public sealed class Suggestion(string title, string? subtitle, string? thumbnailUrl, string? query, HomeItem? item)
{
    public string Title { get; } = title;
    public string? Subtitle { get; } = subtitle;
    public string? ThumbnailUrl { get; } = thumbnailUrl;
    public string? Query { get; } = query;
    public HomeItem? Item { get; } = item;
    public bool IsQuery => Item is null;
    public bool Round => Item is HomeItem.ArtistItem;
    public override string ToString() => Title;
}

public sealed partial class MainWindow : Window
{
    private string? libraryKind;
    private CancellationTokenSource? suggestCancel;
    private static readonly TimeSpan ToastDuration = TimeSpan.FromSeconds(4);
    private Microsoft.UI.Xaml.Media.Animation.Storyboard? toastCountdown;
    private bool rightPaneOpen;
    private readonly ThumbBar thumbBar;

    public PlayerService Player => AppServices.Player;

    public double CoverSize => 306;

    public MainWindow()
    {
        InitializeComponent();
        // 閉じるときに、キューと位置を書いておく（次の起動で戻す）
        Closed += (_, _) =>
        {
            Player.SaveQueue();
            AppServices.StopLocalApi();
        };
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(AppTitleBar);
        AppWindow.TitleBar.PreferredHeightOption = TitleBarHeightOption.Tall;
        // 最大化したときに上に白い線が出ないよう、タイトルバーと窓の枠もアプリの明るさで描かせる
        AppWindow.TitleBar.PreferredTheme = TitleBarTheme.UseDefaultAppMode;
        UseDarkFrame(Application.Current.RequestedTheme == ApplicationTheme.Dark);
        AppWindow.SetIcon(Path.Combine(AppContext.BaseDirectory, "Assets", "wave.ico"));
        Ui.ResizeLogical(this, 1480, 940);
        if (AppWindow.Presenter is OverlappedPresenter presenter)
        {
            presenter.PreferredMinimumWidth = 900;
            presenter.PreferredMinimumHeight = 600;
        }
        Nav.Frame = ContentFrame;
        InitPositionSlider();
        InitConnect();
        InitBackgroundTransfer();
#if DEBUG
        DebugCommands.Start(this);
#endif
        rightPaneOpen = AppServices.Settings.RightPaneOpen;
        Player.PropertyChanged += OnPlayerChanged;
        // タスクバーのプレビューの下の前へ・再生・次へ
        thumbBar = new ThumbBar(this, Player);
        AppServices.Library.Membership.NowPlayingChanged += () => Player.InPlaylist = AppServices.Library.Membership.IsSavedNowPlaying(Player.Current?.VideoId);
        Player.Queue.CollectionChanged += OnQueueChanged;
        AppServices.Account.PropertyChanged += (_, _) => RenderAccount();
        AppServices.Library.Playlists.CollectionChanged += (_, _) => RenderLibrary();
        AppServices.Library.Artists.CollectionChanged += (_, _) => RenderLibrary();
        AppServices.Library.Albums.CollectionChanged += (_, _) => RenderLibrary();
        AppServices.Library.Podcasts.CollectionChanged += (_, _) => RenderLibrary();
        AppServices.Downloads.Changed += RenderLibrary;
        // RSS で登録した番組（ADR-0012）。聴いたところの変化でも呼ばれるので、登録が変わったときだけ描き直す
        var feedSubscriptions = AppServices.FeedLibrary.State.Subscriptions;
        AppServices.FeedLibrary.Changed += state => DispatcherQueue.TryEnqueue(() =>
        {
            if (state.Subscriptions.SequenceEqual(feedSubscriptions)) return;
            feedSubscriptions = state.Subscriptions;
            RenderLibrary();
        });
        AppServices.Library.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName == nameof(LibraryState.IsLoading)) LibraryLoading.Visibility = Ui.Show(AppServices.Library.IsLoading);
            // 起動直後は、プレイリストの一覧が届いてから今の曲を先読みする
            if (e.PropertyName == nameof(LibraryState.IsLoading) && !AppServices.Library.IsLoading) PrefetchMembership();
            if (e.PropertyName is nameof(LibraryState.LikedThumbnail) or nameof(LibraryState.RecentKeys)) RenderLibrary();
        };
        AppServices.Account.Changed += () => _ = AppServices.Library.RefreshAsync();
        SizeChanged += (_, _) => Layout();
        RenderChips();
        RenderAccount();
        RenderLibrary();
        RenderNowPlaying();
        Layout();
        Nav.Home();
        _ = AppServices.Library.RefreshAsync();
    }

    // ---- 画面の広さに合わせた並び ----

    private void Layout()
    {
        var width = AppWindow.Size.Width / (Content.XamlRoot?.RasterizationScale ?? 1);
        // Claude は上のボタンから呼ぶので、少し狭い窓でも右の欄に出す（再生中の画面・キューは広いときだけ）
        var showRight = rightPaneOpen && (width >= 1180 || (AiView.Visibility == Visibility.Visible && width >= 880));
        RightColumn.Width = showRight ? new GridLength(340) : new GridLength(0);
        RightPane.Visibility = Ui.Show(showRight);
        LibraryColumn.Width = new GridLength(width < 1000 ? 240 : 300);
        PaneToggle.IsChecked = showRight && NowPlayingView.Visibility == Visibility.Visible;
        QueueToggle.IsChecked = showRight && QueueView.Visibility == Visibility.Visible;
        AiToggle.IsChecked = showRight && AiView.Visibility == Visibility.Visible;
        SearchBox.Width = width < 1100 ? 300 : 440;
    }

    // 大きさが変わったあと（並べ終えてから）呼ばれるので、ここで位置を測る
    private void OnSearchBarSizeChanged(object sender, SizeChangedEventArgs e) => CenterSearch();

    /// <summary>
    /// 検索の並びを窓の中央に置く。TitleBar の中身は「戻る・進む」と「アカウント＋窓の操作ボタン」の間の欄に
    /// 置かれ、右の方が広いので、欄の中で中央に置くと窓の中央より左へずれる。窓の中央に来る分だけ片側に余白を足す。
    /// 中身の置き場は、ふだんは中身の幅で欄の中央に置かれ（余白を足すと置き場ごと半分戻る）、窓が低いときは左詰めになる。
    /// </summary>
    private void CenterSearch()
    {
        if (Root.ActualWidth <= 0 || SearchBar.ActualWidth <= 0) return;
        if (VisualTreeHelper.GetParent(SearchBar) is not FrameworkElement presenter) return;
        if (VisualTreeHelper.GetParent(presenter) is not FrameworkElement column) return;
        var width = SearchBar.ActualWidth;
        var target = Root.ActualWidth / 2 - width / 2;
        var columnLeft = column.TransformToVisual(Root).TransformPoint(new Windows.Foundation.Point(0, 0)).X;
        double shift;
        if (presenter.HorizontalAlignment == HorizontalAlignment.Left)
        {
            var origin = presenter.TransformToVisual(Root).TransformPoint(new Windows.Foundation.Point(0, 0)).X;
            shift = target - origin;
        }
        else
        {
            // 置き場の左 = 欄の左 + (欄の幅 - 中身 - 余白) / 2、中身の左 = 置き場の左 + 余白
            shift = 2 * (target - columnLeft) - column.ActualWidth + width;
        }
        var room = Math.Max(0, column.ActualWidth - width);
        shift = Math.Clamp(shift, -room, room);
        var next = new Thickness(Math.Max(0, shift), 0, Math.Max(0, -shift), 0);
        if (Math.Abs(next.Left - SearchBar.Margin.Left) < 1 && Math.Abs(next.Right - SearchBar.Margin.Right) < 1) return;
        SearchBar.Margin = next;
    }

#if DEBUG
    /// <summary>開発用: 右の欄を切り替える（nowplaying / queue / history / ai / ai-toggle）。</summary>
    public void DebugPane(string which)
    {
        switch (which)
        {
            case "queue":
                SetRightPane(true, queue: true);
                break;
            case "history":
                SetRightPane(true, queue: true);
                break;
            case "ai":
                OnShowAi(this, new RoutedEventArgs());
                break;
            case "ai-toggle":
                OnAiToggle(this, new RoutedEventArgs());
                break;
            default:
                SetRightPane(true, queue: false);
                break;
        }
        AppPaths.Log($"debug pane {which} right={RightPane.Visibility} ai={AiView.Visibility} queue={QueueView.Visibility} aiToggle={AiToggle.IsChecked}");
    }

    public void DebugFullScreen(bool on) => SetFullScreen(on);

    public void DebugVideo(bool on) => ShowVideo(on);

    public void DebugVideoExpand() => ExpandVideo();

    public void DebugVideoPip(bool on) => SetPip(on);

    public void DebugWindowFullScreen(bool on) => SetWindowFullScreen(on);

    public void DebugVideoOnly(bool on) => SetVideoOnly(on);

    /// <summary>開発用: マイライブラリの絞り込み（playlist・artist・album・podcast、空なら全部）。並んだ項目の数を返す。</summary>
    public int DebugLibraryKind(string kind)
    {
        libraryKind = kind.Length == 0 ? null : kind;
        RenderChips();
        RenderLibrary();
        return (LibraryList.ItemsSource as System.Collections.ICollection)?.Count ?? 0;
    }
#endif

    private void SetRightPane(bool open, bool queue)
    {
        rightPaneOpen = open;
        AppServices.Settings.RightPaneOpen = open;
        AppServices.Settings.Save();
        AiView.Visibility = Visibility.Collapsed;
        NowPlayingView.Visibility = Ui.Hide(queue);
        QueueView.Visibility = Ui.Show(queue);
        if (queue) { queueScrolledIndex = -1; RenderQueue(); }
        Layout();
    }

    // ---- タイトルバー ----

    private void OnBackClick(object sender, RoutedEventArgs e)
    {
        if (ContentFrame.CanGoBack) ContentFrame.GoBack();
    }

    private void OnForward(object sender, RoutedEventArgs e)
    {
        if (ContentFrame.CanGoForward) ContentFrame.GoForward();
    }

    private void OnNavigated(object sender, NavigationEventArgs e)
    {
        // 戻れるときは戻るだけ、進めるときは2つとも出す（進むだけにはしない。戻れなければ戻るは押せなくする）。
        // 出し入れで検索の並びの欄の位置が変わるので、置き直してから中央に寄せ直す
        BackButton.IsEnabled = ContentFrame.CanGoBack;
        var back = Ui.Show(ContentFrame.CanGoBack || ContentFrame.CanGoForward);
        var forward = Ui.Show(ContentFrame.CanGoForward);
        if (BackButton.Visibility != back || ForwardButton.Visibility != forward)
        {
            BackButton.Visibility = back;
            ForwardButton.Visibility = forward;
            Root.UpdateLayout();
            CenterSearch();
        }
        LyricsToggle.IsChecked = e.SourcePageType == typeof(LyricsPage);
    }

    private void OnHome(object sender, RoutedEventArgs e) => Nav.Home();

    private void OnFocusSearch(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    {
        SearchBox.Focus(FocusState.Keyboard);
        args.Handled = true;
    }

    private void OnSearchFocus(object sender, RoutedEventArgs e)
    {
        // 検索欄に入ったら「すべてをブラウズ」を出す（Spotify と同じ）
        if (ContentFrame.Content is not SearchPage && string.IsNullOrEmpty(SearchBox.Text)) Nav.Search();
    }

    private async void OnSearchTextChanged(AutoSuggestBox sender, AutoSuggestBoxTextChangedEventArgs args)
    {
        if (args.Reason != AutoSuggestionBoxTextChangeReason.UserInput) return;
        suggestCancel?.Cancel();
        var cancel = suggestCancel = new CancellationTokenSource();
        var text = sender.Text.Trim();
        if (text.Length == 0)
        {
            sender.ItemsSource = null;
            if (ContentFrame.Content is SearchPage page) page.Search(null);
            return;
        }
        try
        {
            await Task.Delay(150, cancel.Token);
            var result = await AppServices.Music.SuggestionsAsync(text, cancel.Token);
            if (cancel.IsCancellationRequested || !result.IsOk) return;
            var s = result.Value!;
            var list = new List<Suggestion>();
            list.AddRange(s.Queries.Take(5).Select(q => new Suggestion(q, null, null, q, null)));
            list.AddRange(s.Artists.Select(a => new Suggestion(a.Name, L.T("アーティスト", "Artist"), a.ThumbnailUrl, null, new HomeItem.ArtistItem(a))));
            list.AddRange(s.Songs.Select(x => new Suggestion(x.Title, L.T("曲 • ", "Song • ") + x.ArtistsText, x.ThumbnailUrl, null, new HomeItem.SongItem(x))));
            list.AddRange(s.Albums.Select(a => new Suggestion(a.Title, a.Subtitle, a.ThumbnailUrl, null, new HomeItem.AlbumItem(a))));
            sender.ItemsSource = list;
        }
        catch (OperationCanceledException)
        {
        }
    }

    private void OnSearchSubmitted(AutoSuggestBox sender, AutoSuggestBoxQuerySubmittedEventArgs args)
    {
        if (args.ChosenSuggestion is Suggestion { Item: { } item })
        {
            AppServices.Settings.AddSearch(SearchHistoryEntry.Of(item));
            Nav.Open(item);
            return;
        }
        var query = args.ChosenSuggestion is Suggestion { Query: { } q } ? q : args.QueryText;
        SearchFor(query);
    }

    /// <summary>語で検索する（検索のページにいればその場で、いなければ開いて）。</summary>
    public void SearchFor(string query)
    {
        query = query.Trim();
        SearchBox.Text = query;
        SearchBox.ItemsSource = null;
        if (query.Length > 0) AppServices.Settings.AddSearch(SearchHistoryEntry.Query(query));
        if (ContentFrame.Content is SearchPage page) page.Search(query);
        else Nav.Search(query);
    }

    // ---- アカウント ----

    private void RenderAccount()
    {
        var account = AppServices.Account;
        AccountPicture.DisplayName = account.Name ?? "";
        AccountPicture.ProfilePicture = Ui.Small(account.PhotoUrl);
        CreateButton.Visibility = Ui.Show(account.IsLoggedIn);
        LoggedOutPanel.Visibility = Ui.Hide(account.IsLoggedIn);
        LibraryList.Visibility = Ui.Show(account.IsLoggedIn);
    }

    private void OnAccountMenuOpening(object? sender, object e)
    {
        AccountMenu.Items.Clear();
        var account = AppServices.Account;
        if (account.IsLoggedIn)
        {
            AccountMenu.Items.Add(new MenuFlyoutItem { Text = account.Name ?? L.T("ログイン中", "Signed in"), IsEnabled = false });
            AccountMenu.Items.Add(new MenuFlyoutSeparator());
            AccountMenu.Items.Add(MenuItem(L.T("再生履歴", "History"), "", Nav.History));
            if (AppServices.Connect.Configured) AccountMenu.Items.Add(MenuItem(L.T("端末の連携", "Devices"), "\uE772", Nav.Devices));
        }
        else AccountMenu.Items.Add(MenuItem(L.T("ログイン", "Sign in"), "", ShowLogin));
        AccountMenu.Items.Add(MenuItem(L.T("統計", "Stats"), "\uE9D2", Nav.Stats));
        AccountMenu.Items.Add(MenuItem(L.T("設定", "Settings"), "", Nav.Settings));
    }

    private static MenuFlyoutItem MenuItem(string text, string glyph, Action action)
    {
        var item = new MenuFlyoutItem { Text = text, Icon = new FontIcon { Glyph = glyph } };
        item.Click += (_, _) => action();
        return item;
    }

    private LoginWindow? login;

    public void ShowLogin()
    {
        if (login is not null)
        {
            login.Activate();
            return;
        }
        login = new LoginWindow();
        login.Finished += ok =>
        {
            login = null;
            if (ok) ShowToast(L.T("ログインしました", "Signed in"));
        };
        login.Activate();
    }

    private void OnLogin(object sender, RoutedEventArgs e) => ShowLogin();

    // ---- マイライブラリ ----

    private void RenderChips()
    {
        FilterChips.Children.Clear();
        // RSS はポッドキャストだけなので、種類のチップは出さない
        FilterChips.Visibility = Ui.Hide(AppServices.Settings.LibrarySource == "rss");
        foreach (var (kind, title) in new[] { ("playlist", L.T("プレイリスト", "Playlists")), ("artist", L.T("アーティスト", "Artists")), ("album", L.T("アルバム", "Albums")), ("podcast", L.T("ポッドキャスト", "Podcasts")) })
        {
            var chip = new ToggleButton { Content = title, IsChecked = libraryKind == kind, CornerRadius = new CornerRadius(14), Padding = new Thickness(8, 4, 8, 5) };
            chip.Click += (_, _) =>
            {
                libraryKind = libraryKind == kind ? null : kind;
                RenderChips();
                RenderLibrary();
            };
            FilterChips.Children.Add(chip);
        }
    }

    /// <summary>
    /// ライブラリのアルバムの補足。YouTube の補足が種類（Album・Single・EP・アルバム・シングル）で始まるときはそのまま使う
    /// （頭に「Album」を足すと「Album • Album • アーティスト」と二重になり、シングルは「Album • Single」になっていた）。
    /// </summary>
    internal static string AlbumSubtitle(string? subtitle)
    {
        if (string.IsNullOrEmpty(subtitle)) return L.T("アルバム", "Album");
        var first = subtitle.Split('•', 2)[0].Trim();
        return first is "Album" or "Single" or "EP" or "アルバム" or "シングル" ? subtitle : L.T("アルバム", "Album") + " • " + subtitle;
    }

    private void RenderLibrary()
    {
        var lib = AppServices.Library;
        var filter = LibraryFilter.Text.Trim();
        var entries = new List<LibraryEntry>();
        var rss = AppServices.Settings.LibrarySource == "rss";
        SourceButton.Content = rss ? L.T("RSS（ポッドキャスト）", "RSS (podcasts)") : "YouTube Music";
        SourceYtm.IsChecked = !rss;
        SourceRss.IsChecked = rss;
        if (rss) libraryKind = null;
        if (!rss && libraryKind is null or "playlist")
        {
            entries.AddRange(lib.Playlists.Select(p => new LibraryEntry(p.Title, L.T("プレイリスト", "Playlist") + (string.IsNullOrEmpty(p.Subtitle) ? "" : " • " + p.Subtitle), p.ThumbnailUrl, new HomeItem.PlaylistItem(p))));
        }
        if (!rss && libraryKind is null or "artist") entries.AddRange(lib.Artists.Select(a => new LibraryEntry(a.Name, L.T("アーティスト", "Artist"), a.ThumbnailUrl, new HomeItem.ArtistItem(a))));
        if (!rss && libraryKind is null or "album") entries.AddRange(lib.Albums.Select(a => new LibraryEntry(a.Title, AlbumSubtitle(a.Subtitle), a.ThumbnailUrl, new HomeItem.AlbumItem(a))));
        // YouTube で保存した番組の後ろに、RSS で登録した番組（この端末だけ、ADR-0012）を並べる（Android と同じ）
        if (rss || libraryKind is null or "podcast")
            entries.AddRange(lib.Podcasts.Where(c => !rss && !Feed.IsFeedShow(c.BrowseId)).Concat(AppServices.FeedLibrary.State.Subscriptions.Select(f => f.Summary)).DistinctBy(c => c.BrowseId)
                .Select(c => new LibraryEntry(c.Title, L.T("ポッドキャスト", "Podcast") + (string.IsNullOrEmpty(c.Author) ? "" : " • " + c.Author), c.ThumbnailUrl, new HomeItem.PodcastItem(c))));
        if (filter.Length > 0) entries = entries.Where(e => e.Title.Contains(filter, StringComparison.CurrentCultureIgnoreCase)).ToList();
        var sort = AppServices.Settings.LibrarySort;
        if (sort == "alpha") entries = entries.OrderBy(e => e.Title, StringComparer.CurrentCultureIgnoreCase).ToList();
        else if (sort == "recent")
        {
            // 最近再生したものを先に、残りは追加した順のまま（Android と同じ）
            var rank = lib.RecentKeys.Select((key, i) => (key, i)).GroupBy(x => x.key).ToDictionary(g => g.Key, g => g.First().i);
            entries = entries.Select((e, i) => (e, i)).OrderBy(x => x.e.Item is { } item && LibraryState.KeyOf(item) is { } k && rank.TryGetValue(k, out var r) ? r : int.MaxValue)
                .ThenBy(x => x.i).Select(x => x.e).ToList();
        }
        // ダウンロードは高く評価した曲の次（いつも先頭の方。ADR-0016 の 14）
        if (!rss && libraryKind is null or "playlist" && (filter.Length == 0 || L.T("ダウンロード", "Downloads").Contains(filter, StringComparison.CurrentCultureIgnoreCase)))
            entries.Insert(0, new LibraryEntry(L.T("ダウンロード", "Downloads"), L.T("プレイリスト • 自動 • ", "Playlist • Auto • ") + L.Songs(AppServices.Downloads.DownloadedCount), null, null, isDownloads: true));
        // 高く評価した曲はいつも先頭（Spotify の「お気に入りの曲」と同じ）
        if (!rss && libraryKind is null or "playlist" && (filter.Length == 0 || L.T("高く評価した曲", "Liked music").Contains(filter)))
            entries.Insert(0, new LibraryEntry(L.T("高く評価した曲", "Liked music"), L.T("プレイリスト • 自動", "Playlist • Auto"), lib.LikedThumbnail, null, isLiked: true));
        // ポッドキャストで絞ったときは、保存した番組の新しいエピソード（自動のプレイリスト）を先頭に（Android と同じ）
        if (!rss && libraryKind == "podcast" && (filter.Length == 0 || L.T("新しいエピソード", "New episodes").Contains(filter)))
            entries.Insert(0, new LibraryEntry(L.T("新しいエピソード", "New episodes"), L.T("プレイリスト • 自動", "Playlist • Auto"), null,
                new HomeItem.PodcastItem(new PodcastSummary(MusicRepository.NewEpisodesBrowse, L.T("新しいエピソード", "New episodes"), null, null))));
        LibraryList.ItemsSource = entries;
        LibraryGrid.ItemsSource = entries;
        var grid = AppServices.Settings.LibraryGrid;
        LibraryList.Visibility = Ui.Hide(grid);
        LibraryGrid.Visibility = Ui.Show(grid);
        // 押すと切り替わる先の絵（Spotify と同じ）
        ViewToggleIcon.Glyph = grid ? "\uE8FD" : "\uF0E2";
        ToolTipService.SetToolTip(ViewToggle, grid ? L.T("リストで表示", "List view") : L.T("グリッドで表示", "Grid view"));
        SortButton.Content = sort switch
        {
            "alpha" => L.T("アルファベット順", "Alphabetical"),
            "added" => L.T("最近追加した順", "Recently added"),
            _ => L.T("最近", "Recents"),
        };
        SortRecent.IsChecked = sort == "recent";
        SortAdded.IsChecked = sort == "added";
        SortAlpha.IsChecked = sort == "alpha";
    }

    private void OnSource(object sender, RoutedEventArgs e)
    {
        AppServices.Settings.LibrarySource = (sender as FrameworkElement)?.Tag as string == "rss" ? "rss" : "ytm";
        AppServices.Settings.Save();
        RenderChips();
        RenderLibrary();
    }

    private void OnLibraryViewToggle(object sender, RoutedEventArgs e)
    {
        AppServices.Settings.LibraryGrid = !AppServices.Settings.LibraryGrid;
        AppServices.Settings.Save();
        RenderLibrary();
    }

    private void OnLibraryFilterChanged(object sender, TextChangedEventArgs e) => RenderLibrary();

    private void OnSort(object sender, RoutedEventArgs e)
    {
        AppServices.Settings.LibrarySort = (sender as FrameworkElement)?.Tag as string ?? "recent";
        AppServices.Settings.Save();
        RenderLibrary();
    }

    private void OnLibraryClick(object sender, ItemClickEventArgs e)
    {
        if (e.ClickedItem is not LibraryEntry entry) return;
        if (entry.IsLiked) Nav.LikedSongs();
        else if (entry.IsDownloads) Nav.Downloads();
        else if (entry.Item is { } item) Nav.Open(item);
    }

    private void OnLibraryRightTapped(object sender, RightTappedRoutedEventArgs e)
    {
        if (sender is not FrameworkElement { DataContext: LibraryEntry entry } element) return;
        var menu = new MenuFlyout();
        if (entry.Item is { } item) menu.Items.Add(MenuItem(L.T("再生", "Play"), "", () => Nav.Play(item)));
        else if (entry.IsLiked) menu.Items.Add(MenuItem(L.T("再生", "Play"), "", () => Nav.Play(new HomeItem.PlaylistItem(new PlaylistSummary(MusicRepository.LikedSongs, entry.Title, null, null)))));
        menu.ShowAt(element, e.GetPosition(element));
    }

    private void OnCreatePlaylist(object sender, RoutedEventArgs e) => _ = Dialogs.CreatePlaylistAsync();

    // ---- 再生中の曲・キュー ----

    private CancellationTokenSource? membershipPrefetch;

    /// <summary>再生が始まった曲がどのプレイリストに入っているかを先に調べておく（追加の画面をすぐ出し、評価のボタンに✓を付ける。Android と同じ）。</summary>
    private void PrefetchMembership()
    {
        membershipPrefetch?.Cancel();
        var membership = AppServices.Library.Membership;
        Player.InPlaylist = membership.IsSavedNowPlaying(Player.Current?.VideoId);
        // RSS のエピソードは YouTube のプレイリストに入らない（ADR-0012）
        if (Player.Current is not { } song || !AppServices.Client.IsLoggedIn || Feed.IsExternal(song.VideoId)) return;
        var token = (membershipPrefetch = new CancellationTokenSource()).Token;
        var ids = AppServices.Library.Editable.Select(p => p.PlaylistId).ToList();
        _ = PrefetchAsync();

        async Task PrefetchAsync()
        {
            try
            {
                await membership.PrefetchAsync(ids, song.VideoId, token);
            }
            catch (OperationCanceledException)
            {
            }
        }
    }

    private void OnPlayerChanged(object? sender, PropertyChangedEventArgs e)
    {
        switch (e.PropertyName)
        {
            case nameof(PlayerService.Current):
                // 「動画」の選びは曲が変わっても維持する。前の曲の映像は一度外し、次の曲の MV が分かったら UpdateVideoSwitch が出し直す
                loadedVideo = null;
                ApplyVideo(false);
                UpdateVideoSwitch();
                RenderNowPlaying();
                RenderFullView();
                if (QueueView.Visibility == Visibility.Visible) RenderQueue();
                // 答えの中の歌詞の時刻は、話している曲が鳴っているときだけ押せる
                if (aiWired) RenderAi();
                Title = Player.Current is { } current ? $"{current.Title} • {current.ArtistsText}" : "wave";
                PrefetchMembership();
                break;
            case nameof(PlayerService.IsRemote):
                // ライブの映像を出す再生器が替わる（手元の再生器 ⇔ ほかの端末のライブを映す音の無い再生器）ので、曲の表示に戻す
                if (Player.IsLive && VideoTab.IsChecked == true) ShowVideo(false);
                UpdateVideoSwitch();
                RenderFullView();
                break;
            case nameof(PlayerService.Video):
            case nameof(PlayerService.HasVideo):
                UpdateVideoSwitch();
                RenderFullView();
                break;
            case nameof(PlayerService.Index):
                RenderNowPlaying();
                if (QueueView.Visibility == Visibility.Visible) RenderQueue();
                // 答えの中の歌詞の時刻は、話している曲が鳴っているときだけ押せる
                if (aiWired) RenderAi();
                Title = Player.Current is { } song ? $"{song.Title} • {song.ArtistsText}" : "wave";
                break;
            case nameof(PlayerService.Lyrics):
            case nameof(PlayerService.Position):
                RenderLyricsPreview();
                break;
            case nameof(PlayerService.Message):
                if (Player.Message is { } message)
                {
                    ShowToast(message);
                    Player.Message = null;
                }
                break;
        }
    }

    private void OnQueueChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        RenderNowPlaying();
        if (QueueView.Visibility == Visibility.Visible) RenderQueue();
    }

    private void RenderNowPlaying()
    {
        var next = Player.Index + 1 < Player.Queue.Count ? Player.Queue[Player.Index + 1] : null;
        NextSongPanel.Visibility = Ui.Show(next is not null);
        if (next is not null)
        {
            NextImage.Source = Ui.Small(next.ThumbnailUrl);
            NextTitle.Text = next.Title;
            NextArtist.Text = next.ArtistsText;
        }
        RenderLyricsPreview();
    }

    private LyricsFollower? lyricsPreview;
    private LyricsFollower? fullLyrics;

    /// <summary>
    /// 右の欄の歌詞と、全画面の歌詞。歌詞が無い・探している間は箱ごと出さない。
    /// </summary>
    private void RenderLyricsPreview()
    {
        var lyrics = (Player.Lyrics as LyricsService.Result.Found)?.Lyrics;
        LyricsCard.Visibility = Ui.Show(lyrics is not null && Player.Current is not null);
        var position = (long)(Player.Position * 1000);
        (lyricsPreview ??= new LyricsFollower(LyricsScroller, LyricsPreview, 16)).Update(lyrics, position);
        if (FullView.Visibility == Visibility.Visible)
        {
            FullLyricsScroller.Visibility = Ui.Show(lyrics is not null);
            (fullLyrics ??= new LyricsFollower(FullLyricsScroller, FullLyrics, 30, plainLines: 200, scrollable: true)).Update(lyrics, position);
        }
    }

    // --- 全画面の再生中の画面（Spotify のデスクトップの全画面表示。下の操作の帯は出したまま） ---

    private void OnFullScreenToggle(object sender, RoutedEventArgs e) => SetFullScreen(FullView.Visibility != Visibility.Visible);

    private void SetFullScreen(bool on)
    {
        if (!on && VideoOnlyView.Visibility == Visibility.Visible) SetVideoOnly(false);
        ShowFullView(on);
        // 窓も全画面にする
        SetWindowFullScreen(on);
    }

    /// <summary>全画面の再生中の画面を出す・隠す（窓の大きさは変えない）。</summary>
    private void ShowFullView(bool on)
    {
        if (!on) videoOnlyFromExpand = false;
        FullView.Visibility = Ui.Show(on);
        FullScreenToggle.IsChecked = on;
        // 映像は1つの枠にしか映せないので、出す枠を移す
        if (Player.HasVideo && VideoTab.IsChecked == true) (on ? FullVideo : PaneVideo).SetMediaPlayer(Player.LiveVideoPlayer ?? videoPlayer.Player);
        RenderFullView();
        RenderLyricsPreview();
    }

    /// <summary>窓を全画面にする・やめる（中の表示は変えない）。</summary>
    private void SetWindowFullScreen(bool on)
    {
        AppWindow.SetPresenter(on ? AppWindowPresenterKind.FullScreen : AppWindowPresenterKind.Overlapped);
        VideoOnlyFullScreenIcon.Glyph = on ? "\uE73F" : "\uE740";
    }

    private bool WindowFullScreen => AppWindow.Presenter.Kind == AppWindowPresenterKind.FullScreen;

    /// <summary>映像だけの表示を、右の欄の「拡大」から直に開いたか（やめると元の画面に戻す）。</summary>
    private bool videoOnlyFromExpand;

    /// <summary>映像を大きく見る（右の欄の映像の「拡大」）。窓は全画面にせず、窓の中で映像だけをいっぱいに出す。</summary>
    private void OnVideoExpand(object sender, RoutedEventArgs e) => ExpandVideo();

    private void ExpandVideo()
    {
        if (VideoTab.IsChecked != true) return;
        ShowFullView(true);
        SetVideoOnly(true);
        videoOnlyFromExpand = true;
    }

    private void OnVideoOnly(object sender, RoutedEventArgs e) => SetVideoOnly(VideoOnlyView.Visibility != Visibility.Visible);

    private void OnVideoOnlyClose(object sender, RoutedEventArgs e)
    {
        SetVideoOnly(false);
    }

    private void OnVideoOnlyFullScreen(object sender, RoutedEventArgs e) => SetWindowFullScreen(!WindowFullScreen);

    private void OnVideoOnlyDoubleTapped(object sender, Microsoft.UI.Xaml.Input.DoubleTappedRoutedEventArgs e)
    {
        SetWindowFullScreen(!WindowFullScreen);
    }

    /// <summary>映像だけを窓いっぱいに出す・やめる（映像は1つの枠にしか映せないので、出す枠を移す）。「拡大」から開いたときは、やめると元の画面に戻す。</summary>
    private void SetVideoOnly(bool on)
    {
        var source = Player.LiveVideoPlayer ?? (Player.Video is not null ? videoPlayer.Player : null);
        if (on && (source is null || VideoTab.IsChecked != true)) return;
        if (on && FullView.Visibility != Visibility.Visible) ShowFullView(true);
        VideoOnlyView.Visibility = Ui.Show(on);
        PlayerBarRow.Visibility = Ui.Hide(on);
        if (source is not null) (on ? OnlyVideo : FullVideo).SetMediaPlayer(source);
        if (!on && videoOnlyFromExpand) SetFullScreen(false);
    }

    // --- 映像の小窓（PiP）。元の窓とは別の、最前面でリサイズできる窓に映像だけを出す。元の窓には「PinP に出しています」と出す ---

    private bool pip;
    private PipWindow? pipWindow;

    private void OnVideoPip(object sender, RoutedEventArgs e) => SetPip(!pip);

    private void SetPip(bool on)
    {
        if (on == pip) return;
        if (on)
        {
            if (VideoTab.IsChecked != true || !Player.HasVideo) return;
            var source = Player.LiveVideoPlayer ?? (Player.Video is not null ? videoPlayer.Player : null);
            if (source is null) return;
            pip = true;
            pipWindow = new PipWindow(source, () => OnLike(this, new RoutedEventArgs()));
            pipWindow.BackRequested += () => DispatcherQueue.TryEnqueue(() => SetPip(false));
            pipWindow.Activate();
        }
        else
        {
            pip = false;
            var window = pipWindow;
            pipWindow = null;
            // 閉じる側からの呼び出し（×）では二重に閉じない
            try { window?.Close(); } catch { }
            // 映像を元の枠へ戻す
            var source = Player.LiveVideoPlayer ?? (Player.Video is not null ? videoPlayer.Player : null);
            if (source is not null && VideoTab.IsChecked == true)
                (FullView.Visibility == Visibility.Visible ? FullVideo : PaneVideo).SetMediaPlayer(source);
        }
        PaneVideoPipNote.Visibility = Ui.Show(on);
        FullVideoPipNote.Visibility = Ui.Show(on && FullView.Visibility == Visibility.Visible);
        AppPaths.Log($"video pip={on}");
    }

    private void RenderFullView()
    {
        if (FullView.Visibility != Visibility.Visible) return;
        var song = Player.Current;
        FullCover.Source = Ui.Large(song?.ThumbnailUrl);
        FullBackdrop.Source = Ui.Large(song?.ThumbnailUrl);
        FullTitle.Text = song?.Title ?? "";
        FullArtist.Text = song?.ArtistsText ?? "";
        var video = VideoTab.IsChecked == true && Player.HasVideo;
        FullCover.Visibility = Ui.Hide(video);
        FullVideo.Visibility = Ui.Show(video && (Player.LiveVideoPlayer is not null || videoPlayer.Showing));
        FullVideoOnlyButton.Visibility = FullVideo.Visibility;
        if (!video && VideoOnlyView.Visibility == Visibility.Visible) SetVideoOnly(false);
        if (!video && pip) SetPip(false);
        FullVideoPipNote.Visibility = Ui.Show(pip && FullView.Visibility == Visibility.Visible);
        FullVideoSwitch.Visibility = VideoSwitch.Visibility;
        FullSongTab.IsChecked = !video;
        FullVideoTab.IsChecked = video;
    }

    // --- 曲に重ねる映像（右の欄） ---

    private readonly MusicVideoPlayer videoPlayer = new();
    private DispatcherQueueTimer? videoTimer;

    /// <summary>MV のある曲で「曲｜動画」を出す（ほかの端末を映している間は、その再生の位置の見積もりに合わせる）。</summary>
    private void UpdateVideoSwitch()
    {
        var available = Player.HasVideo;
        VideoSwitch.Visibility = Ui.Show(available);
        // 「望む状態」（wantVideo）と「出せるか」（MV があるか）を分ける。出せないときは曲の表示にするが、望みは残す
        var show = wantVideo && available;
        if (show != (VideoTab.IsChecked == true) || (show && !ReferenceEquals(loadedVideo, Player.Video))) ApplyVideo(show);
    }

    /// <summary>本人が「動画」を選んでいる（曲が変わっても維持する）。MV が無い曲では出せないだけで、望みは残る。</summary>
    private bool wantVideo;

    /// <summary>今の画面に出している（出そうとしている）映像。同じ映像を読み直さないための印。</summary>
    private object? loadedVideo;

    private void OnSongTab(object sender, RoutedEventArgs e) => ShowVideo(false);

    private void OnVideoRetry(object sender, RoutedEventArgs e) => ShowVideo(true);

    private void OnVideoTab(object sender, RoutedEventArgs e) => ShowVideo(true);

    /// <summary>本人の操作（タブ・開発用の命令）で「動画」を選ぶ・やめる。</summary>
    private void ShowVideo(bool show)
    {
        wantVideo = show;
        Player.KeepVideo = show;
        ApplyVideo(show);
    }

    private async void ApplyVideo(bool show)
    {
        loadedVideo = show ? Player.Video : null;
        SongTab.IsChecked = !show;
        VideoTab.IsChecked = show;
        // ライブは「動画」にしている間だけ、映像を見るための画質で流す
        Player.SetLiveVideo(show);
        RenderFullView();
        if (show && Player.LiveVideoPlayer is { } live)
        {
            // ライブは鳴らしている再生器の映像をそのまま出す
            videoTimer?.Stop();
            videoPlayer.Stop();
            CoverBox.Background = new SolidColorBrush(Colors.Black);
            CoverImage.Visibility = Visibility.Collapsed;
            VideoNotePanel.Visibility = Visibility.Collapsed;
            (FullView.Visibility == Visibility.Visible ? FullVideo : PaneVideo).SetMediaPlayer(live);
            PaneVideo.Visibility = Visibility.Visible;
            VideoExpand.Visibility = Visibility.Visible;
            RenderFullView();
            return;
        }
        if (!show || Player.Video is not { } video)
        {
            videoTimer?.Stop();
            videoPlayer.Stop();
            PaneVideo.Visibility = Visibility.Collapsed;
            VideoExpand.Visibility = Visibility.Collapsed;
            VideoNotePanel.Visibility = Visibility.Collapsed;
            CoverImage.Visibility = Visibility.Visible;
            CoverBox.Background = (Brush)Application.Current.Resources["ControlFillColorSecondaryBrush"];
            return;
        }
        CoverBox.Background = new SolidColorBrush(Colors.Black);
        CoverImage.Visibility = Visibility.Collapsed;
        VideoNote.Text = L.T("動画を読み込んでいます…", "Loading video…");
        VideoNotePanel.Visibility = Visibility.Visible;
        VideoRetry.Visibility = Visibility.Collapsed;
        (FullView.Visibility == Visibility.Visible ? FullVideo : PaneVideo).SetMediaPlayer(videoPlayer.Player);
        if (!await videoPlayer.LoadAsync(video))
        {
            if (VideoTab.IsChecked != true || Player.Video != video) return;
            VideoNote.Text = L.T("動画を読み込めませんでした", "Couldn't load the video");
            VideoRetry.Visibility = Visibility.Visible;
            return;
        }
        if (VideoTab.IsChecked != true || Player.Video != video) return;
        VideoNotePanel.Visibility = Visibility.Collapsed;
        PaneVideo.Visibility = Visibility.Visible;
        VideoExpand.Visibility = Visibility.Visible;
        RenderFullView();
        videoTimer ??= CreateVideoTimer();
        videoTimer.Start();
    }

    private DispatcherQueueTimer CreateVideoTimer()
    {
        var timer = DispatcherQueue.CreateTimer();
        timer.Interval = TimeSpan.FromMilliseconds(200);
        timer.Tick += (_, _) =>
        {
            if (Player.Video is not { } video) return;
            videoPlayer.Sync(video, Player.IsRemote ? (long)(Player.Position * 1000) : Player.LocalPositionMs, Player.IsPlaying);
            // MV に無い区間（前奏など）は、黒地にその旨を出す（Android と同じ）
            PaneVideo.Visibility = Ui.Show(videoPlayer.Showing);
            if (FullView.Visibility == Visibility.Visible) FullVideo.Visibility = Ui.Show(videoPlayer.Showing);
            VideoNote.Text = L.T("この部分には動画がありません", "There's no video for this part");
            VideoNotePanel.Visibility = Ui.Hide(videoPlayer.Showing);
        };
        return timer;
    }

    // 開いたとき・曲が変わったときだけ、今の曲を一覧の上に合わせる（-1 は「次の描き直しで合わせる」）
    private int queueScrolledIndex = -1;

    /// <summary>
    /// キュー（iOS の QueueView と同じ）: 履歴（古い順）・今の曲・自分で足した曲・元から流れる予定の曲を1本に並べる。
    /// 開いたら今の曲を上に合わせ、上へ引くと履歴が出る。
    /// </summary>
    private void RenderQueue()
    {
        var entries = new System.Collections.ObjectModel.ObservableCollection<QueueEntry>();
        var now = Math.Clamp(Player.Index, 0, Player.Queue.Count);
        for (var i = 0; i < now; i++) entries.Add(new QueueEntry(i, Player.Queue[i], false, i == 0 ? L.T("履歴", "History") : null, isHistory: true));
        var userEnd = Player.UserQueueEnd;
        QueueEntry? current = null;
        for (var i = now; i < Player.Queue.Count; i++)
        {
            string? section = i == Player.Index ? L.T("再生中", "Now playing")
                : i == Player.Index + 1 && i < userEnd ? L.T("キューの次の曲", "Next in queue")
                : i == userEnd ? L.T("次に流れる曲", "Up next")
                : null;
            var entry = new QueueEntry(i, Player.Queue[i], i == Player.Index, section, isFlowHeader: i == userEnd && i > Player.Index);
            if (entry.IsCurrent) current = entry;
            entries.Add(entry);
        }
        ClearQueueButton.Visibility = Ui.Show(userEnd > Player.Index + 1);
        QueueList.ItemsSource = entries;
        SaveQueueButton.Visibility = Ui.Show(AppServices.Client.IsLoggedIn && !Player.IsRemote && QueueSave.Songs(Player.Queue).Count > 0);
        QueueEmpty.Visibility = Ui.Show(entries.Count == 0);
        QueueList.Visibility = Ui.Hide(entries.Count == 0);
        if (current is not null && queueScrolledIndex != Player.Index)
        {
            queueScrolledIndex = Player.Index;
            // 並びの位置が決まってから合わせる
            DispatcherQueue.TryEnqueue(DispatcherQueuePriority.Low, () =>
            {
                QueueList.UpdateLayout();
                QueueList.ScrollIntoView(current, ScrollIntoViewAlignment.Leading);
            });
        }
    }

    private void OnSaveQueue(object sender, RoutedEventArgs e) => _ = Dialogs.SaveQueueAsync();

    private void OnClearQueue(object sender, RoutedEventArgs e)
    {
        Player.ClearUserQueue();
        RenderQueue();
    }

    /// <summary>「次に流れる曲」の見出しの「消去」: 元の流れの曲をまとめて外し、流れも止める（自分で足した曲は残す）。</summary>
    private void OnClearFlow(object sender, RoutedEventArgs e)
    {
        Player.ClearFlow();
        RenderQueue();
    }

    private void OnQueueDragStarting(object sender, DragItemsStartingEventArgs e)
    {
        // 今の曲は並べ替えない（ほかの端末を映している間の並べ替えは、その端末へ送る）
        if (e.Items.OfType<QueueEntry>().Any(q => q.IsCurrent || q.IsHistory)) e.Cancel = true;
    }

    private void OnQueueDragCompleted(ListViewBase sender, DragItemsCompletedEventArgs e)
    {
        if (e.DropResult != Windows.ApplicationModel.DataTransfer.DataPackageOperation.Move || e.Items.FirstOrDefault() is not QueueEntry moved) return;
        if (QueueList.ItemsSource is not IList<QueueEntry> shown) return;
        // 表示の並びでの位置から、キューでの行き先を求める（今の曲より前には置かない）
        var to = Player.Index + Math.Max(1, shown.IndexOf(moved) - shown.Count(q => q.IsHistory));
        Player.MoveUpcoming(moved.Index, to);
        RenderQueue();
    }

    private void OnQueueClick(object sender, ItemClickEventArgs e)
    {
        if (e.ClickedItem is QueueEntry entry && !entry.IsCurrent) Player.PlayAt(entry.Index);
    }

    private void OnQueueRightTapped(object sender, RightTappedRoutedEventArgs e)
    {
        if (sender is FrameworkElement { DataContext: QueueEntry entry } element)
            // ほかの端末を映している間の「キューから削除」は、その端末へ送る
            SongMenu.Build(entry.Song, queueIndex: entry.IsCurrent ? null : entry.Index).ShowAt(element, e.GetPosition(element));
    }

    private void OnShowQueue(object sender, RoutedEventArgs e) => SetRightPane(true, queue: true);

    // ---- Claude に聞く ----

    private bool aiWired;

    // 上のボタンで Claude を閉じたときに戻す、開く前の右の欄（閉じていた・再生中の画面・キュー）
    private (bool Open, bool Queue) beforeAi;

    /// <summary>上のバーの Claude のボタン（Ctrl+J）。開いていれば、開く前の右の欄に戻す。</summary>
    private void OnAiToggle(object sender, RoutedEventArgs e)
    {
        if (rightPaneOpen && AiView.Visibility == Visibility.Visible)
        {
            SetRightPane(beforeAi.Open, beforeAi.Queue);
            return;
        }
        OnShowAi(sender, e);
    }

    private void OnShowAi(object sender, RoutedEventArgs e)
    {
        if (!(rightPaneOpen && AiView.Visibility == Visibility.Visible)) beforeAi = (rightPaneOpen, QueueView.Visibility == Visibility.Visible);
        SetRightPane(true, queue: false);
        NowPlayingView.Visibility = Visibility.Collapsed;
        AiView.Visibility = Visibility.Visible;
        Layout();
        if (!aiWired)
        {
            aiWired = true;
            AppServices.Ai.Changed += () => DispatcherQueue.TryEnqueue(RenderAi);
            foreach (var suggestion in new[]
            {
                L.T("この歌詞ってどういう意味だと思う？", "What do these lyrics mean?"),
                L.T("これに似た曲ある？", "Any songs like this?"),
                L.T("この曲から始まるプレイリストを作って", "Make a playlist from this song"),
            })
            {
                var button = new HyperlinkButton { Content = suggestion, Padding = new Thickness(0, 2, 0, 2) };
                button.Click += (_, _) => AppServices.Ai.Send(suggestion);
                AiSuggestions.Children.Add(button);
            }
        }
        RenderAi();
        AiInput.Focus(FocusState.Programmatic);
    }

    private void RenderAi()
    {
        var chat = AppServices.Ai;
        AiMessages.Children.Clear();
        if (chat.Messages.Count == 0)
            AiMessages.Children.Add(new TextBlock { Text = L.T("曲探し・プレイリスト作りを頼めます。再生中の曲について、歌詞の意味や似た曲も聞けます。", "Ask Claude to find music, make a playlist, or tell you about the song that's playing — what the lyrics mean, similar songs, and more."), TextWrapping = TextWrapping.Wrap, Style = (Style)Application.Current.Resources["SubtleTextStyle"], MaxLines = 0 }); // 案内文は折り返して全部出す（SubtleTextStyle は1行で切る）
        var playing = Player.Current?.VideoId;
        foreach (var message in chat.Messages) AiMessages.Children.Add(AiElement(message, playing));
        if (chat.Running) AiMessages.Children.Add(new ProgressBar { IsIndeterminate = true });
        AiSendIcon.Glyph = chat.Running ? "\uE71A" : "\uE724";
        AiSuggestions.Visibility = Ui.Hide(chat.Running);
        AiScroller.UpdateLayout();
        AiScroller.ChangeView(null, AiScroller.ScrollableHeight, null, disableAnimation: true);
    }

    private static UIElement AiElement(AiMessage message, string? playingVideoId)
    {
        var subtle = (Style)Application.Current.Resources["SubtleTextStyle"];
        switch (message)
        {
            case AiMessage.User user:
                return new Border
                {
                    HorizontalAlignment = HorizontalAlignment.Right,
                    MaxWidth = 260,
                    CornerRadius = new CornerRadius(14),
                    Padding = new Thickness(12, 6, 12, 8),
                    Background = (Brush)Application.Current.Resources["AccentFillColorDefaultBrush"],
                    Child = new TextBlock { Text = user.Text, TextWrapping = TextWrapping.Wrap, Foreground = (Brush)Application.Current.Resources["TextOnAccentFillColorPrimaryBrush"] },
                };
            case AiMessage.Assistant assistant:
                // 答えの中の [mm:ss] は、話している曲がまだ鳴っていれば押せる（その位置へ飛ぶ）
                return MarkdownBlock(assistant.Text, assistant.VideoId is { } id && id == playingVideoId ? id : null);
            case AiMessage.Action action:
                return new TextBlock { Text = "・" + action.Text, TextWrapping = TextWrapping.Wrap, Style = subtle };
            case AiMessage.Failure failure:
                return new TextBlock { Text = failure.Text, TextWrapping = TextWrapping.Wrap, Foreground = (Brush)Application.Current.Resources["SystemFillColorCriticalBrush"] };
            case AiMessage.Songs songs:
            {
                // 押すと再生、右クリックで曲のメニュー
                var panel = new StackPanel { Spacing = 2 };
                foreach (var song in songs.Items)
                {
                    var grid = new Grid { ColumnSpacing = 10 };
                    grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(40) });
                    grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
                    grid.Children.Add(new Border { Width = 40, Height = 40, CornerRadius = new CornerRadius(4), Child = new Image { Source = Ui.Small(song.ThumbnailUrl), Stretch = Stretch.UniformToFill } });
                    var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
                    text.Children.Add(new TextBlock { Text = song.Title, TextTrimming = TextTrimming.CharacterEllipsis });
                    text.Children.Add(new TextBlock { Text = song.ArtistsText, Style = subtle, TextTrimming = TextTrimming.CharacterEllipsis });
                    Grid.SetColumn(text, 1);
                    grid.Children.Add(text);
                    var button = new Button { Content = grid, HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch, Padding = new Thickness(6), Background = new SolidColorBrush(Colors.Transparent), BorderThickness = new Thickness(0) };
                    button.Click += (_, _) => AppServices.Player.PlaySong(song);
                    button.ContextFlyout = SongMenu.Build(song);
                    panel.Children.Add(button);
                }
                return panel;
            }
            default:
                return new TextBlock();
        }
    }

    /// <summary>
    /// Claude の答えの Markdown のうち、太字（**…**）と見出し（# …）だけを見た目にする（Android と同じ）。
    /// seekVideoId があれば、歌詞の時刻 [mm:ss] を押せるリンク（▶ mm:ss）にし、押すとその位置へ飛ぶ。
    /// </summary>
    private static TextBlock MarkdownBlock(string text, string? seekVideoId = null)
    {
        var block = new TextBlock { TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
        void AddRun(string piece, bool bold)
        {
            if (piece.Length == 0) return;
            var run = new Microsoft.UI.Xaml.Documents.Run { Text = piece };
            if (bold) run.FontWeight = Microsoft.UI.Text.FontWeights.Bold;
            block.Inlines.Add(run);
        }
        var lines = text.Split('\n');
        for (var i = 0; i < lines.Length; i++)
        {
            if (i > 0) block.Inlines.Add(new Microsoft.UI.Xaml.Documents.LineBreak());
            var line = lines[i];
            var heading = System.Text.RegularExpressions.Regex.Match(line, @"^#{1,6}\s+");
            if (heading.Success) line = line[heading.Length..];
            var parts = line.Split("**");
            for (var k = 0; k < parts.Length; k++)
            {
                var bold = heading.Success || k % 2 == 1;
                var part = parts[k];
                var at = 0;
                if (seekVideoId is { } videoId)
                {
                    foreach (var stamp in Wave.Core.Ai.AiText.Timestamps(part))
                    {
                        AddRun(part[at..stamp.Index], bold);
                        var link = new Microsoft.UI.Xaml.Documents.Hyperlink { UnderlineStyle = Microsoft.UI.Xaml.Documents.UnderlineStyle.None };
                        link.Inlines.Add(new Microsoft.UI.Xaml.Documents.Run { Text = $"\u00A0▶\u00A0{stamp.Label}\u00A0" });
                        ToolTipService.SetToolTip(link, L.T($"{stamp.Label} へ飛ぶ", $"Jump to {stamp.Label}"));
                        var position = stamp.PositionMs;
                        link.Click += (_, _) => AiChat.Seek(videoId, position);
                        block.Inlines.Add(link);
                        at = stamp.Index + stamp.Length;
                    }
                }
                AddRun(part[at..], bold);
            }
        }
        return block;
    }

    private void OnAiSend(object sender, RoutedEventArgs e)
    {
        if (AppServices.Ai.Running)
        {
            AppServices.Ai.Stop();
            return;
        }
        AppServices.Ai.Send(AiInput.Text);
        AiInput.Text = "";
    }

    private void OnAiInputKeyDown(object sender, KeyRoutedEventArgs e)
    {
        // Enter で送る（Shift+Enter は改行）
        var shift = Microsoft.UI.Input.InputKeyboardSource.GetKeyStateForCurrentThread(Windows.System.VirtualKey.Shift).HasFlag(Windows.UI.Core.CoreVirtualKeyStates.Down);
        if (e.Key != Windows.System.VirtualKey.Enter || shift || AppServices.Ai.Running) return;
        e.Handled = true;
        AppServices.Ai.Send(AiInput.Text);
        AiInput.Text = "";
    }

    private void OnAiClear(object sender, RoutedEventArgs e) => AppServices.Ai.Clear();

    /// <summary>これまでの会話（この PC の中だけ）。押すと開いて続け、ゴミ箱で消す（Android と同じ）。</summary>
    private void OnAiHistory(object sender, RoutedEventArgs e)
    {
        var flyout = new Flyout();
        void Fill()
        {
            var chat = AppServices.Ai;
            var panel = new StackPanel { Spacing = 2, Width = 320 };
            panel.Children.Add(new TextBlock { Text = L.T("これまでの会話", "Past chats"), Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"], Margin = new Thickness(4, 0, 0, 6) });
            if (chat.History.Conversations.Count == 0)
                panel.Children.Add(new TextBlock { Text = L.T("まだ会話はありません。会話はこの PC の中だけに残ります。", "No past chats yet. Chats are kept on this PC only."), TextWrapping = TextWrapping.Wrap, Style = (Style)Application.Current.Resources["SubtleTextStyle"], MaxLines = 0, Margin = new Thickness(4, 0, 0, 0) });
            foreach (var conversation in chat.History.Conversations)
            {
                var grid = new Grid { ColumnSpacing = 4 };
                grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
                grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                var text = new StackPanel();
                text.Children.Add(new TextBlock { Text = conversation.Title.Length > 0 ? conversation.Title : L.T("（質問なし）", "(no question)"), TextTrimming = TextTrimming.CharacterEllipsis });
                text.Children.Add(new TextBlock { Text = DateTimeOffset.FromUnixTimeMilliseconds(conversation.UpdatedAtMs).LocalDateTime.ToString("g"), Style = (Style)Application.Current.Resources["SubtleTextStyle"] });
                var open = new Button { Content = text, HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Left, Padding = new Thickness(6), BorderThickness = new Thickness(0), Background = new SolidColorBrush(Colors.Transparent) };
                if (conversation.Id == chat.ConversationId) open.Background = (Brush)Application.Current.Resources["SubtleFillColorSecondaryBrush"];
                var id = conversation.Id;
                open.Click += (_, _) =>
                {
                    flyout.Hide();
                    chat.Open(id);
                };
                grid.Children.Add(open);
                var delete = new Button { Style = (Style)Application.Current.Resources["IconButtonStyle"], Content = new FontIcon { Glyph = "\uE74D", FontSize = 14 }, VerticalAlignment = VerticalAlignment.Center };
                ToolTipService.SetToolTip(delete, L.T("会話を削除", "Delete chat"));
                delete.Click += (_, _) =>
                {
                    chat.Delete(id);
                    Fill();
                };
                Grid.SetColumn(delete, 1);
                grid.Children.Add(delete);
                panel.Children.Add(grid);
            }
            flyout.Content = new ScrollViewer { Content = panel, MaxHeight = 480 };
        }
        Fill();
        flyout.ShowAt((FrameworkElement)sender);
    }

    private void OnShowNowPlaying(object sender, RoutedEventArgs e) => SetRightPane(true, queue: false);

    private void OnOpenLyrics(object sender, RoutedEventArgs e) => Nav.Lyrics();

    /// <summary>アーティストを押した: 1人ならそのページへ、複数なら選ぶメニューを出す（Android と同じ）。</summary>
    private void OnArtistLink(object sender, RoutedEventArgs e)
    {
        var artists = Player.Current?.Artists.Where(a => a.BrowseId is not null).ToList() ?? [];
        if (artists.Count == 1) OpenFromFull(() => Nav.Artist(artists[0].BrowseId!));
        else if (artists.Count > 1 && sender is FrameworkElement anchor)
        {
            var menu = new MenuFlyout();
            foreach (var artist in artists)
            {
                var item = new MenuFlyoutItem { Text = artist.Name, Icon = new FontIcon { Glyph = "\uE77B" } };
                item.Click += (_, _) => OpenFromFull(() => Nav.Artist(artist.BrowseId!));
                menu.Items.Add(item);
            }
            menu.ShowAt(anchor);
        }
    }

    /// <summary>曲名を押した: アルバムへ。</summary>
    private void OnAlbumLink(object sender, RoutedEventArgs e)
    {
        if (Player.Current?.Album?.BrowseId is { } id) OpenFromFull(() => Nav.Album(id));
    }

    /// <summary>全画面からページを開くときは、全画面を閉じてから開く。</summary>
    private void OpenFromFull(Action open)
    {
        if (FullView.Visibility == Visibility.Visible) SetFullScreen(false);
        open();
    }

    private void OnArtTapped(object sender, TappedRoutedEventArgs e) => SetRightPane(!(rightPaneOpen && NowPlayingView.Visibility == Visibility.Visible), queue: false);

    // ---- 再生の操作 ----

    public string PlayGlyph(bool playing) => playing ? "" : "";

    public bool IsLiked(LikeStatus? like) => like == LikeStatus.Like;

    /// <summary>評価済みは✓、まだなら＋、読めていない（ログイン中で評価が分からない）なら↻（押すと読み直す。Android と同じ）。</summary>
    // Spotify と同じく、高く評価していなくても、どれかのプレイリストに入っていれば✓（押すとプレイリストに追加する画面。Android と同じ）
    public string LikeGlyph(LikeStatus? like, Song? current, bool inPlaylist) => like switch
    {
        LikeStatus.Like => "\uEC61",
        _ when inPlaylist => "\uEC61",
        null when AppServices.Client.IsLoggedIn && current is not null => "\uE72C",
        _ => "\uECC8",
    };

    public Brush LikeBrush(LikeStatus? like, bool inPlaylist) =>
        (Brush)Application.Current.Resources[like == LikeStatus.Like || inPlaylist ? "AccentTextFillColorPrimaryBrush" : "TextFillColorSecondaryBrush"];

    public string LikeTip(LikeStatus? like, Song? current, bool inPlaylist) => like switch
    {
        LikeStatus.Like => L.T("プレイリストに保存", "Save to playlist"),
        _ when inPlaylist => L.T("プレイリストに入っています（追加先を変える）", "Saved in a playlist (change)"),
        null when AppServices.Client.IsLoggedIn && current is not null => L.T("評価を読み直す", "Reload like status"),
        _ => L.T("高く評価した曲に追加", "Add to liked music"),
    };

    public bool IsRepeating(RepeatMode mode) => mode != RepeatMode.Off;

    public string RepeatGlyph(RepeatMode mode) => mode == RepeatMode.One ? "" : "";

    /// <summary>評価のボタンを出すか（RSS のエピソードは YouTube の曲ではないので出さない。ADR-0012）。</summary>
    public Visibility CanLike(Song? song) => Ui.Show(song is not null && !Feed.IsExternal(song.VideoId));

    public string PaneHeader(Song? song) => song?.Album?.Title is { Length: > 0 } album ? album : L.T("再生中", "Now playing");

    public string SongTitleOrIdle(Song? song) => song?.Title ?? L.T("何も再生していません", "Nothing playing");

    public double MaxOf(double duration) => Math.Max(1, duration);

    public string VolumeGlyph(double volume) => volume switch
    {
        <= 0 => "",
        < 0.34 => "",
        < 0.67 => "",
        _ => "",
    };

    private double volumeBeforeMute = 0.7;

    private void OnMute(object sender, RoutedEventArgs e)
    {
        if (Player.Volume > 0)
        {
            volumeBeforeMute = Player.Volume;
            Player.Volume = 0;
        }
        else Player.Volume = volumeBeforeMute;
    }

    private void OnPlayPause(object sender, RoutedEventArgs e) => Player.TogglePlay();

    private void OnNext(object sender, RoutedEventArgs e) => Player.Next();

    private void OnPrevious(object sender, RoutedEventArgs e) => Player.Previous();

    private void OnShuffle(object sender, RoutedEventArgs e) => Player.ToggleShuffle();

    private void OnRepeat(object sender, RoutedEventArgs e) => Player.CycleRepeat();

    /// <summary>評価していなければ評価する。評価済みならプレイリストに追加する画面を開く（Android と同じ）。</summary>
    private void OnLike(object sender, RoutedEventArgs e)
    {
        if (Player.Current is not { } song || Feed.IsExternal(song.VideoId)) return;
        if (Player.Like == LikeStatus.Like || Player.InPlaylist) _ = Dialogs.AddToPlaylistAsync(song);
        else if (Player.Like is null && AppServices.Client.IsLoggedIn) Player.ReloadLike();
        else Player.ToggleLike();
    }

    /// <summary>本人がシークバーを触っている（押している・キーで動かした直後）。これ以外の値の変化（曲が変わって最大値が縮んだなど）ではシークしない。</summary>
    private bool sliderByUser;
    /// <summary>シークバーの上に指・ペン・マウスがある（マウスなら、その種類も覚える）。バーの地を押したときは、Slider が押下の中で値を動かすのが
    /// 上の PointerPressed より先なので、そのときの値の変化は「上にあって押されている」で本人の操作と見なす。</summary>
    private bool sliderPointerOver;
    private bool sliderMouse;

    private void InitPositionSlider()
    {
        PositionSlider.AddHandler(UIElement.PointerEnteredEvent, new PointerEventHandler((_, e) =>
        {
            sliderPointerOver = true;
            sliderMouse = e.Pointer.PointerDeviceType == Microsoft.UI.Input.PointerDeviceType.Mouse;
        }), handledEventsToo: true);
        PositionSlider.AddHandler(UIElement.PointerExitedEvent, new PointerEventHandler((_, _) => sliderPointerOver = false), handledEventsToo: true);
        PositionSlider.AddHandler(UIElement.PointerPressedEvent, new PointerEventHandler((_, _) => sliderByUser = true), handledEventsToo: true);
        PositionSlider.AddHandler(UIElement.PointerReleasedEvent, new PointerEventHandler((_, _) => sliderByUser = false), handledEventsToo: true);
        PositionSlider.AddHandler(UIElement.PointerCaptureLostEvent, new PointerEventHandler((_, _) => sliderByUser = false), handledEventsToo: true);
        PositionSlider.AddHandler(UIElement.KeyDownEvent, new KeyEventHandler((_, _) => sliderByUser = true), handledEventsToo: true);
        PositionSlider.AddHandler(UIElement.KeyUpEvent, new KeyEventHandler((_, _) => sliderByUser = false), handledEventsToo: true);
    }

    private void OnPositionChanged(object sender, RangeBaseValueChangedEventArgs e)
    {
        // 再生位置の更新による変化は小さい。本人が触っていて、大きく動いたときだけ移る
        if ((sliderByUser || SliderPressedNow()) && Math.Abs(e.NewValue - Player.Position) > 1.5) Player.Seek(e.NewValue);
    }

    /// <summary>今まさにシークバーが押されている（指・ペンは触れている間だけ上にいる。マウスは左ボタンが押されている）。</summary>
    private bool SliderPressedNow() =>
        sliderPointerOver && (!sliderMouse || Microsoft.UI.Input.InputKeyboardSource.GetKeyStateForCurrentThread(Windows.System.VirtualKey.LeftButton).HasFlag(Windows.UI.Core.CoreVirtualKeyStates.Down));

    private void OnLyricsToggle(object sender, RoutedEventArgs e)
    {
        if (ContentFrame.Content is LyricsPage && ContentFrame.CanGoBack) ContentFrame.GoBack();
        else Nav.Lyrics();
    }

    private void OnQueueToggle(object sender, RoutedEventArgs e)
    {
        var showing = rightPaneOpen && QueueView.Visibility == Visibility.Visible;
        SetRightPane(!showing, queue: !showing);
    }

    private void OnPaneToggle(object sender, RoutedEventArgs e)
    {
        var showing = rightPaneOpen && NowPlayingView.Visibility == Visibility.Visible;
        SetRightPane(!showing, queue: false);
    }

    /// <summary>スペースで再生・一時停止（文字の入力中は除く）。Ctrl+←/→ で前・次の曲。</summary>
    private void OnRootKeyDown(object sender, KeyRoutedEventArgs e)
    {
        var focused = FocusManager.GetFocusedElement(Content.XamlRoot);
        if (focused is TextBox or AutoSuggestBox or PasswordBox) return;
        var ctrl = Microsoft.UI.Input.InputKeyboardSource.GetKeyStateForCurrentThread(Windows.System.VirtualKey.Control).HasFlag(Windows.UI.Core.CoreVirtualKeyStates.Down);
        switch (e.Key)
        {
            case Windows.System.VirtualKey.Space:
                Player.TogglePlay();
                e.Handled = true;
                break;
            case Windows.System.VirtualKey.Right when ctrl:
                Player.Next();
                e.Handled = true;
                break;
            case Windows.System.VirtualKey.Left when ctrl:
                Player.Previous();
                e.Handled = true;
                break;
            case Windows.System.VirtualKey.F11:
                SetFullScreen(FullView.Visibility != Visibility.Visible);
                e.Handled = true;
                break;
            case Windows.System.VirtualKey.Escape when FullView.Visibility == Visibility.Visible:
                // 映像だけのときは、まず再生中の画面に戻す
                if (VideoOnlyView.Visibility == Visibility.Visible) SetVideoOnly(false); else SetFullScreen(false);
                e.Handled = true;
                break;
        }
    }

    public void ShowToast(string message)
    {
        Toast.Message = message;
        Toast.IsOpen = true;
        ToastFrame.Visibility = Visibility.Visible;
        // 下のバーを満タンから空へ動かし、空になったら閉じる
        toastCountdown?.Stop();
        var animation = new Microsoft.UI.Xaml.Media.Animation.DoubleAnimation
        {
            From = 1,
            To = 0,
            Duration = ToastDuration,
            EnableDependentAnimation = true,
        };
        Microsoft.UI.Xaml.Media.Animation.Storyboard.SetTarget(animation, ToastCountdown);
        Microsoft.UI.Xaml.Media.Animation.Storyboard.SetTargetProperty(animation, "Value");
        var board = new Microsoft.UI.Xaml.Media.Animation.Storyboard();
        board.Children.Add(animation);
        board.Completed += (_, _) =>
        {
            if (toastCountdown != board) return;
            Toast.IsOpen = false;
            ToastFrame.Visibility = Visibility.Collapsed;
        };
        toastCountdown = board;
        board.Begin();
    }

    private void OnToastClosed(InfoBar sender, InfoBarClosedEventArgs args)
    {
        toastCountdown?.Stop();
        toastCountdown = null;
        ToastFrame.Visibility = Visibility.Collapsed;
    }

    // --- 窓を閉じても続ける作業（Spotify から移す） ---

    /// <summary>移す作業のために窓を隠しているか（閉じたが、作業が終わるまでアプリは動いている）。</summary>
    public bool HiddenForTransfer { get; private set; }

    /// <summary>窓を隠して裏で動いているか（移す作業か、設定による再生の継続）。</summary>
    public bool HiddenInBackground { get; private set; }
    private bool quitting;
    private DispatcherQueueTimer? idleQuitTimer;

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern nint PostMessageW(nint hwnd, uint msg, nint wParam, nint lParam);

    /// <summary>開発用: ×を押したのと同じ（WM_SYSCOMMAND の SC_CLOSE）。</summary>
    public void DebugPressClose() => PostMessageW(WinRT.Interop.WindowNative.GetWindowHandle(this), 0x0112, 0xF060, 0);

    private void UpdateIdleQuit()
    {
        if (!HiddenInBackground || HiddenForTransfer || Player.IsPlaying)
        {
            idleQuitTimer?.Stop();
            return;
        }
        if (idleQuitTimer is null)
        {
            idleQuitTimer = DispatcherQueue.CreateTimer();
            idleQuitTimer.Interval = TimeSpan.FromMinutes(10);
            idleQuitTimer.IsRepeating = false;
            idleQuitTimer.Tick += (_, _) =>
            {
                if (!HiddenInBackground || HiddenForTransfer || Player.IsPlaying) return;
                AppPaths.Log("window hidden: idle quit");
                quitting = true;
                Close();
            };
        }
        if (!idleQuitTimer.IsRunning) idleQuitTimer.Start();
    }

    private void InitBackgroundTransfer()
    {
        var transfer = AppServices.Transfer;
        // 突き合わせ・書き込みの途中で閉じたら、終わらせずに窓だけ隠す（再生は止める。閉じたのに鳴り続けないように）
        AppWindow.Closing += (_, e) =>
        {
            if (quitting) return;
            if (pip) SetPip(false);
            // 設定「窓を閉じても再生を続ける」: 鳴っているなら、終了せず窓だけ隠して再生を続ける。鳴っていなければ終了する
            var keepPlaying = AppServices.Settings.KeepPlayingWhenClosed && Player.IsPlaying;
            if (!transfer.RunsLong && !keepPlaying) return;
            e.Cancel = true;
            HiddenForTransfer = transfer.RunsLong;
            HiddenInBackground = true;
            if (!keepPlaying && Player.IsPlaying) Player.TogglePlay();
            Player.SaveQueue();
            AppWindow.Hide();
            AppPaths.Log($"window hidden busy={transfer.Busy} keepPlaying={keepPlaying}");
            if (transfer.RunsLong)
                Toasts.Show(L.T("wave は裏で続けています", "wave is still working"),
                    transfer.Busy == "match"
                        ? L.T("Spotify から移すものを YouTube Music で探しています。終わったら知らせます", "Finding your Spotify items on YouTube Music. You'll be notified when it's done")
                        : L.T("YouTube Music に書き込んでいます。終わったら知らせます", "Writing to YouTube Music. You'll be notified when it's done"),
                    "transfer=1");
            else
                Toasts.Show(L.T("wave は裏で再生しています", "wave is playing in the background"),
                    L.T("押すと窓が戻ります。wave をもう一度開いても戻ります", "Click to bring the window back. Opening wave again also works"), "window=1");
            UpdateIdleQuit();
        };
        // 隠している間に曲が止まったまま 10 分たったら終了する（窓が無いまま居座らないように）
        Player.PropertyChanged += (_, _) => DispatcherQueue.TryEnqueue(UpdateIdleQuit);
        transfer.Finished += (kind, stop) =>
        {
            var foreground = !HiddenForTransfer && AppWindow.IsVisible && AppWindow.Presenter is not OverlappedPresenter { State: OverlappedPresenterState.Minimized }
                && Nav.Frame.Content is TransferPage;
            if (foreground || stop == TransferStop.Cancelled) return;
            var (title, body) = (kind, stop) switch
            {
                ("match", TransferStop.None) => (L.T("突き合わせが終わりました", "Matching is done"), L.T("押すと見直しの一覧を開きます。YouTube Music にはまだ何も書いていません", "Open the review list. Nothing has been written to YouTube Music yet")),
                ("ai", TransferStop.None) => (L.T("Claude で探し終えました", "Claude finished searching"), L.T("押すと見直しの一覧を開きます。YouTube Music にはまだ何も書いていません", "Open the review list. Nothing has been written to YouTube Music yet")),
                ("write", TransferStop.None) => (L.T("Spotify から移し終えました", "Moving from Spotify is done"), L.T("押すと結果を開きます", "Open the results")),
                _ => (L.T("Spotify から移す作業が止まりました", "Moving from Spotify stopped"), L.T("押すと開きます。「続ける」で続きから行えます", "Open it and choose Continue to pick up where it stopped")),
            };
            Toasts.Show(title, body, "transfer=1");
        };
        // 通知を押したら、隠していた窓を出す（開く先は通知ごとの処理が決める）
        Toasts.Activated += _ => DispatcherQueue.TryEnqueue(ShowFromBackground);
    }

    /// <summary>隠していた・最小化していた窓を前に出す（通知を押した・wave をもう一度開いた）。</summary>
    public void ShowFromBackground()
    {
        var wasHidden = HiddenForTransfer;
        HiddenForTransfer = false;
        HiddenInBackground = false;
        idleQuitTimer?.Stop();
        AppWindow.Show();
        if (AppWindow.Presenter is OverlappedPresenter { State: OverlappedPresenterState.Minimized } presenter) presenter.Restore();
        Activate();
        if (wasHidden && Nav.Frame.Content is not TransferPage) Nav.Transfer();
    }

    // --- 端末の連携（Connect v2） ---

    private void InitConnect()
    {
        var connect = AppServices.Connect;
        // 裏（ほかの窓が前・最小化）で再生キーを押したときは、ほかの端末の再生を引き取らずに知らせる
        var active = true;
        Activated += (_, e) =>
        {
            var wasActive = active;
            active = e.WindowActivationState != WindowActivationState.Deactivated;
            // 窓が前に出たら、つながりを確かめ直す（ほかの端末の今の再生がすぐ映るように）
            if (active && !wasActive) connect.Wake();
        };
        connect.IsForeground = () => active && AppWindow.Presenter is not OverlappedPresenter { State: OverlappedPresenterState.Minimized };
        connect.Changed += RenderConnect;
        connect.Notice += ShowToast;
        RenderConnect();
    }

    private void RenderConnect()
    {
        var connect = AppServices.Connect;
        DevicesButton.Visibility = Ui.Show(connect.Configured);
        // ほかの端末で鳴っているときは、アイコンの右にその端末名（Spotify と同じく色を付ける）
        var remote = Player.IsRemote ? Player.RemoteDevice : null;
        DevicesLabel.Visibility = Ui.Hide(remote is null);
        DevicesLabel.Text = remote ?? "";
        DevicesIcon.Glyph = remote is null ? "\uE772" : "\uE8EA";
        DevicesIcon.Foreground = remote is not null ? (Brush)Application.Current.Resources["AccentTextFillColorPrimaryBrush"] : (Brush)Application.Current.Resources["TextFillColorPrimaryBrush"];
        if (DevicesFlyout.IsOpen) BuildDevicesPanel();
    }

    private void OnDevicesOpening(object? sender, object e) => BuildDevicesPanel();

    /// <summary>Spotify の「デバイスに接続」と同じ並び: 今鳴っている端末、その下にグループのほかの端末（押すとその端末に移す）。</summary>
    private void BuildDevicesPanel()
    {
        var connect = AppServices.Connect;
        var info = connect.Info;
        DevicesPanel.Children.Clear();
        var remote = Player.IsRemote ? connect.Remote : null;
        DevicesPanel.Children.Add(new TextBlock { Text = L.T("現在の端末", "Current device"), Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"] });
        if (remote is null)
        {
            DevicesPanel.Children.Add(DeviceRow("\uE7F4", L.T("この PC", "This PC"), null, accent: true, enabled: true, action: null));
        }
        else
        {
            DevicesPanel.Children.Add(DeviceRow(connect.Members.FirstOrDefault(m => m.DeviceId == remote.DeviceId)?.IsPc == true ? "\uE7F4" : "\uE8EA", remote.DeviceLabel, string.Join(" · ", new[] { remote.Title, remote.Artist }.Where(t => !string.IsNullOrEmpty(t))), accent: true, enabled: true, action: null));
        }
        if (!info.InHousehold)
        {
            DevicesPanel.Children.Add(new TextBlock { Text = L.T("スマホと連携すると、再生を引き継げます", "Connect your phone to move playback between devices"), TextWrapping = TextWrapping.Wrap, Style = (Style)Application.Current.Resources["SubtleTextStyle"] });
        }
        else
        {
            var others = connect.Members.Where(m => remote is null ? !m.IsSelf : m.DeviceId != remote.DeviceId).Where(m => !m.IsController && !m.IsApi).ToList();
            if (others.Count > 0)
            {
                DevicesPanel.Children.Add(new TextBlock { Text = L.T("ほかの端末を選択", "Select another device"), Margin = new Thickness(0, 8, 0, 0), Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"] });
                foreach (var member in others.OrderByDescending(m => m.IsSelf).ThenByDescending(m => m.Online))
                {
                    if (member.IsSelf)
                    {
                        DevicesPanel.Children.Add(DeviceRow("\uE7F4", L.T("この PC", "This PC"), null, accent: false, enabled: true, action: () =>
                        {
                            DevicesFlyout.Hide();
                            connect.Transfer();
                        }));
                    }
                    else
                    {
                        var target = member.DeviceId;
                        DevicesPanel.Children.Add(DeviceRow(member.IsPc ? "\uE7F4" : "\uE8EA", member.Label, member.Online ? null : L.T("オフライン", "Offline"), accent: false, enabled: member.Online, action: () =>
                        {
                            DevicesFlyout.Hide();
                            connect.PlayOnDevice(target);
                        }));
                    }
                }
            }
        }
        var settings = new HyperlinkButton { Content = L.T("端末の連携の設定", "Device settings"), Margin = new Thickness(0, 8, 0, 0) };
        settings.Click += (_, _) =>
        {
            DevicesFlyout.Hide();
            Nav.Devices();
        };
        DevicesPanel.Children.Add(settings);
    }

    private static FrameworkElement DeviceRow(string glyph, string title, string? subtitle, bool accent, bool enabled, Action? action)
    {
        var accentBrush = (Brush)Application.Current.Resources["AccentTextFillColorPrimaryBrush"];
        var grid = new Grid { ColumnSpacing = 12, Padding = new Thickness(8) };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        var icon = new FontIcon { Glyph = glyph, FontSize = 24, VerticalAlignment = VerticalAlignment.Center };
        if (accent) icon.Foreground = accentBrush;
        grid.Children.Add(icon);
        var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
        var titleBlock = new TextBlock { Text = title, TextTrimming = TextTrimming.CharacterEllipsis, Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"] };
        if (accent) titleBlock.Foreground = accentBrush;
        text.Children.Add(titleBlock);
        if (!string.IsNullOrEmpty(subtitle)) text.Children.Add(new TextBlock { Text = subtitle, TextTrimming = TextTrimming.CharacterEllipsis, Style = (Style)Application.Current.Resources["SubtleTextStyle"] });
        Grid.SetColumn(text, 1);
        grid.Children.Add(text);
        if (!enabled) grid.Opacity = 0.45;
        if (action is null || !enabled) return grid;
        var button = new Button { Content = grid, HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch, Padding = new Thickness(0), Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent), BorderThickness = new Thickness(0) };
        button.Click += (_, _) => action();
        return button;
    }

    [System.Runtime.InteropServices.DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attribute, ref int value, int size);

    /// <summary>窓の枠（最大化したときの上の縁を含む）をダークで描かせる（DWMWA_USE_IMMERSIVE_DARK_MODE）。</summary>
    private void UseDarkFrame(bool dark)
    {
        var hwnd = WinRT.Interop.WindowNative.GetWindowHandle(this);
        var value = dark ? 1 : 0;
        _ = DwmSetWindowAttribute(hwnd, 20, ref value, sizeof(int));
    }
}
