using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Navigation;
using Wave.App.Services;
using Wave.Core.Net;

namespace Wave.App.Views;

public sealed partial class SettingsPage : Page
{
    public SettingsPage() => InitializeComponent();

    protected override void OnNavigatedTo(NavigationEventArgs e)
    {
        AppServices.Account.PropertyChanged += OnAccountChanged;
        HistorySwitch.IsOn = AppServices.Settings.SendHistory;
        RenderAi();
        ReleaseSwitch.IsOn = AppServices.Settings.ReleaseNotices;
        OriginalTitlesSwitch.IsOn = AppServices.Settings.OriginalTitles;
        KeepPlayingSwitch.IsOn = AppServices.Settings.KeepPlayingWhenClosed;
        RecordListensSwitch.IsOn = AppServices.Settings.RecordListens;
        SyncListensSwitch.IsOn = AppServices.Settings.SyncListens;
        DiscordSwitch.IsOn = AppServices.Settings.DiscordPresence;
        DiscordIdBox.Text = AppServices.Settings.DiscordClientId ?? "";
        DiscordStateText.Text = DiscordState();
        // Discord へのつなぎ具合は裏で変わるので、開いている間は時々書き直す
        if (discordTimer is null)
        {
            discordTimer = DispatcherQueue.CreateTimer();
            discordTimer.Interval = TimeSpan.FromSeconds(2);
            discordTimer.Tick += (_, _) => DiscordStateText.Text = DiscordState();
        }
        discordTimer.Start();
        LanguageBox.Items.Clear();
        foreach (var (key, label) in Languages) LanguageBox.Items.Add(new ComboBoxItem { Content = label, Tag = key });
        LanguageBox.SelectedIndex = Math.Max(0, Array.FindIndex(Languages, l => l.Key == AppServices.Settings.Language));
        VersionText.Text = $"wave for Windows {typeof(SettingsPage).Assembly.GetName().Version?.ToString(3)}";
        DataPath.Text = L.T("データの場所: ", "Data folder: ") + AppPaths.Data;
        RenderDownloads();
        Render();
    }

    private void OnAccountChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e) => DispatcherQueue.TryEnqueue(Render);

    private void Render()
    {
        var account = AppServices.Account;
        NameText.Text = account.IsLoggedIn ? account.Name ?? L.T("ログイン中", "Signed in") : L.T("ログインしていません", "Not signed in");
        StateText.Text = !account.IsLoggedIn ? L.T("ログインすると、ライブラリやおすすめが使えます", "Sign in to use your library and recommendations")
            : !account.AccountChecked ? L.T("アカウントを確かめています…", "Checking account…")
            : L.T("Premium 音質: ", "Premium audio: ") + account.PremiumAudio switch
            {
                true => L.T("使えます", "Available"),
                false => L.T("使えません", "Unavailable"),
                null => account.AccountCheckFailed ? L.T("分かりません", "Unknown") : L.T("確かめています…", "Checking…"),
            };
        // 切れたと確かめられたときは再ログインを求め、疑いのときは確かめられていないことだけを出す（Android と同じ。通信の失敗だけでは出さない）
        ReloginBar.IsOpen = account.IsLoggedIn && account.Session is SessionStatus.Expired or SessionStatus.Suspect;
        if (account.Session == SessionStatus.Expired)
        {
            ReloginBar.Severity = InfoBarSeverity.Warning;
            ReloginBar.Title = L.T("再ログインが必要です", "You need to sign in again");
            ReloginBar.Message = L.T("ログインが切れました。もう一度ログインしてください", "Your sign-in has expired. Please sign in again");
        }
        else
        {
            ReloginBar.Severity = InfoBarSeverity.Informational;
            ReloginBar.Title = L.T("ログイン状態を確かめられていません", "Couldn't verify your sign-in");
            ReloginBar.Message = L.T("確かめています。続くときはログインし直してください", "Checking now. If this continues, sign in again");
        }
        Avatar.DisplayName = account.Name ?? "";
        Avatar.ProfilePicture = Ui.Small(account.PhotoUrl);
        AccountButton.Content = account.IsLoggedIn ? L.T("ログアウト", "Sign out") : L.T("ログイン", "Sign in");
        UnreadableBar.IsOpen = account.SavedLoginUnreadable && !account.IsLoggedIn;
    }

    private void OnRelogin(object sender, RoutedEventArgs e) => App.Window?.ShowLogin();

    private void OnTransfer(object sender, RoutedEventArgs e) => Nav.Transfer();

    private async void OnAccount(object sender, RoutedEventArgs e)
    {
        if (!AppServices.Account.IsLoggedIn)
        {
            App.Window?.ShowLogin();
            return;
        }
        var dialog = new ContentDialog
        {
            Title = L.T("ログアウトしますか？", "Sign out?"),
            Content = L.T("この PC に保存したログイン情報を消します。", "This removes your sign-in saved on this PC."),
            PrimaryButtonText = L.T("ログアウト", "Sign out"),
            CloseButtonText = L.T("キャンセル", "Cancel"),
            XamlRoot = XamlRoot,
        };
        if (await dialog.ShowAsync() == ContentDialogResult.Primary) AppServices.Account.LogOut();
    }

    private static readonly (string Key, string Label)[] Languages =
    [
        ("system", L.T("端末に合わせる", "Use device language")),
        ("ja", "日本語"),
        ("en", "English"),
    ];

    private void OnLanguageChanged(object sender, SelectionChangedEventArgs e)
    {
        if (LanguageBox.SelectedItem is not ComboBoxItem { Tag: string key } || key == AppServices.Settings.Language) return;
        AppServices.Settings.Language = key;
        AppServices.Settings.Save();
        App.Window?.ShowToast(L.T("次の起動から反映されます", "Takes effect the next time you open wave"));
    }

    // --- ダウンロード（ADR-0016 の 17） ---

    private bool renderingDownloads;

    private void RenderDownloads()
    {
        renderingDownloads = true;
        var settings = AppServices.Settings;
        NetworkBox.Items.Clear();
        NetworkBox.Items.Add(new ComboBoxItem { Content = L.T("Wi-Fi など従量制でない通信だけ", "Wi-Fi and other unmetered networks only"), Tag = Wave.Core.Downloads.DownloadNetwork.Unmetered });
        NetworkBox.Items.Add(new ComboBoxItem { Content = L.T("どの通信でも", "Any network"), Tag = Wave.Core.Downloads.DownloadNetwork.Any });
        NetworkBox.SelectedIndex = AppServices.Downloads.Network == Wave.Core.Downloads.DownloadNetwork.Any ? 1 : 0;
        SmartCountBox.Items.Clear();
        foreach (var count in Wave.Core.Downloads.SmartDownloads.Counts) SmartCountBox.Items.Add(new ComboBoxItem { Content = L.Songs(count), Tag = count });
        SmartCountBox.SelectedIndex = Math.Max(0, Array.IndexOf(Wave.Core.Downloads.SmartDownloads.Counts, Wave.Core.Downloads.SmartDownloads.NormalizeCount(settings.SmartDownloadCount)));
        SmartLimitBox.Items.Clear();
        foreach (var gb in Wave.Core.Downloads.SmartDownloads.LimitsGb) SmartLimitBox.Items.Add(new ComboBoxItem { Content = gb == 0 ? L.T("無制限", "No limit") : $"{gb} GB", Tag = gb });
        SmartLimitBox.SelectedIndex = Math.Max(0, Array.IndexOf(Wave.Core.Downloads.SmartDownloads.LimitsGb, Wave.Core.Downloads.SmartDownloads.NormalizeLimit(settings.SmartDownloadLimitGb)));
        SmartSwitch.IsOn = settings.SmartDownloads;
        renderingDownloads = false;
        StorageText.Text = $"{L.Songs(AppServices.Downloads.DownloadedCount)} • {DownloadsPage.Size(AppServices.Downloads.UsedBytes)}";
    }

    private void OnNetworkChanged(object sender, SelectionChangedEventArgs e)
    {
        if (renderingDownloads || NetworkBox.SelectedItem is not ComboBoxItem { Tag: Wave.Core.Downloads.DownloadNetwork network }) return;
        AppServices.Downloads.SetNetwork(network);
    }

    private void OnSmartCountChanged(object sender, SelectionChangedEventArgs e)
    {
        if (renderingDownloads || SmartCountBox.SelectedItem is not ComboBoxItem { Tag: int count }) return;
        AppServices.Downloads.SetSmartCount(count);
    }

    private void OnSmartLimitChanged(object sender, SelectionChangedEventArgs e)
    {
        if (renderingDownloads || SmartLimitBox.SelectedItem is not ComboBoxItem { Tag: int gb }) return;
        AppServices.Downloads.SetSmartLimit(gb);
    }

    private void OnSmartToggled(object sender, RoutedEventArgs e)
    {
        if (renderingDownloads) return;
        AppServices.Downloads.SetSmart(SmartSwitch.IsOn);
    }

    private async void OnDeleteDownloads(object sender, RoutedEventArgs e)
    {
        var dialog = new ContentDialog
        {
            Title = L.T("ダウンロードをすべて削除しますか？", "Delete all downloads?"),
            Content = L.T("この PC に取ったプレイリスト・アルバム・曲・エピソードをすべて消します。スマートダウンロードの設定はそのままです。", "This removes all playlists, albums, songs and episodes saved on this PC. Your smart download setting stays as it is."),
            PrimaryButtonText = L.T("削除", "Delete"),
            CloseButtonText = L.T("キャンセル", "Cancel"),
            DefaultButton = ContentDialogButton.Close,
            XamlRoot = XamlRoot,
        };
        if (await dialog.ShowAsync() != ContentDialogResult.Primary) return;
        AppServices.Downloads.DeleteAll();
        RenderDownloads();
    }

    private void OnReleaseToggled(object sender, RoutedEventArgs e)
    {
        if (AppServices.Settings.ReleaseNotices == ReleaseSwitch.IsOn) return;
        AppServices.Settings.ReleaseNotices = ReleaseSwitch.IsOn;
        AppServices.Settings.Save();
    }

    /// <summary>曲名を元の表記で出すか。次の読み取りから効く（開いているページは読み直したときに変わる）。</summary>
    private void OnKeepPlayingToggled(object sender, RoutedEventArgs e)
    {
        if (AppServices.Settings.KeepPlayingWhenClosed == KeepPlayingSwitch.IsOn) return;
        AppServices.Settings.KeepPlayingWhenClosed = KeepPlayingSwitch.IsOn;
        AppServices.Settings.Save();
    }

    private void OnRecordListensToggled(object sender, RoutedEventArgs e)
    {
        if (AppServices.Settings.RecordListens == RecordListensSwitch.IsOn) return;
        AppServices.Settings.RecordListens = RecordListensSwitch.IsOn;
        AppServices.Settings.Save();
    }

    private void OnSyncListensToggled(object sender, RoutedEventArgs e)
    {
        if (AppServices.Settings.SyncListens == SyncListensSwitch.IsOn) return;
        AppServices.Settings.SyncListens = SyncListensSwitch.IsOn;
        AppServices.Settings.Save();
    }

    /// <summary>聴取ログを全部消す（元に戻せないので、確かめてから）。</summary>
    private async void OnEraseStats(object sender, RoutedEventArgs e)
    {
        var dialog = new ContentDialog
        {
            Title = L.T("統計を全消去しますか？", "Erase all stats?"),
            Content = L.T("この端末の聴取ログをすべて消します。元に戻せません。Spotify・YouTube Music から取り込んだ履歴も消えます（取り込み元のファイルは残るので、取り込み直せます）", "This deletes the whole listening log on this device, including history imported from Spotify or YouTube Music (the source files stay, so you can import again). This can't be undone"),
            PrimaryButtonText = L.T("全消去", "Erase"),
            CloseButtonText = L.T("キャンセル", "Cancel"),
            DefaultButton = ContentDialogButton.Close,
            XamlRoot = XamlRoot,
        };
        if (await dialog.ShowAsync() != ContentDialogResult.Primary) return;
        AppServices.Listens.Clear();
        AppPaths.Log("stats erased (the relay copy is overwritten with empty blocks when connected)");
    }

    private void OnOriginalTitlesToggled(object sender, RoutedEventArgs e)
    {
        if (AppServices.Settings.OriginalTitles == OriginalTitlesSwitch.IsOn) return;
        AppServices.Settings.OriginalTitles = OriginalTitlesSwitch.IsOn;
        AppServices.Client.OriginalTitles = OriginalTitlesSwitch.IsOn;
        AppServices.Settings.Save();
    }

    private Microsoft.UI.Dispatching.DispatcherQueueTimer? discordTimer;

    protected override void OnNavigatedFrom(NavigationEventArgs e)
    {
        discordTimer?.Stop();
        // 開くたびに足していたので、離れるときに外す（前は外さず、開いた回数だけ描き直していた）
        AppServices.Account.PropertyChanged -= OnAccountChanged;
        base.OnNavigatedFrom(e);
    }

    private void OnDiscordToggled(object sender, RoutedEventArgs e)
    {
        if (AppServices.Settings.DiscordPresence == DiscordSwitch.IsOn) return;
        AppServices.Settings.DiscordPresence = DiscordSwitch.IsOn;
        SaveDiscordId();
    }

    private void OnDiscordIdChanged(object sender, RoutedEventArgs e) => SaveDiscordId();

    private void SaveDiscordId()
    {
        // ID は数字だけ（貼るときに混ざった空白などは落とす）
        var id = new string(DiscordIdBox.Text.Where(char.IsAsciiDigit).ToArray());
        AppServices.Settings.DiscordClientId = id.Length > 0 ? id : null;
        AppServices.Settings.Save();
        AppServices.Discord.Push();
        DiscordStateText.Text = DiscordState();
    }

    private static string DiscordState() =>
        !AppServices.Settings.DiscordPresence ? ""
        : AppServices.Settings.DiscordClientId is null ? L.T("Application ID を入れると出せます", "Enter the Application ID to turn this on")
        : AppServices.Discord.StatusText;

    private void RenderAi()
    {
        var settings = AppServices.Settings;
        AiStateText.Text = AppServices.Ai.Configured
            ? L.T($"{settings.AiName ?? settings.AiUrl} の中継につないでいます", $"Connected to {settings.AiName ?? settings.AiUrl}")
            : L.T("家の PC の Claude Code で、歌詞の意味・似た曲・プレイリスト作りを頼めます", "Ask about lyrics, find similar songs and make playlists with Claude Code on your PC");
        AiUnpairButton.Visibility = Ui.Show(AppServices.Ai.Configured);
    }

    private void OnAiPair(object sender, RoutedEventArgs e)
    {
        if (!AiChat.Pair(AiPairBox.Password))
        {
            AppServices.Player.Message = L.T("wave の Claude の中継の接続の文字列ではありません", "That isn't a wave Claude bridge pairing text");
            return;
        }
        AiPairBox.Password = "";
        RenderAi();
    }

    private void OnAiUnpair(object sender, RoutedEventArgs e)
    {
        AiChat.Unpair();
        RenderAi();
    }

    private void OnHistoryToggled(object sender, RoutedEventArgs e)
    {
        AppServices.Settings.SendHistory = HistorySwitch.IsOn;
        AppServices.Settings.Save();
    }
}
