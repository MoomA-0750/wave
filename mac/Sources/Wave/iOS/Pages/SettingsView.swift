#if os(iOS)
import SwiftUI
import WaveCore

/// 設定（Android の SettingsScreen・Mac の SettingsPage と同じ並び）。アカウント・再生履歴の送信・Claude・新作の通知・言語・
/// 端末の連携・ログアウト・このアプリについて。
struct SettingsView: View {
    @State private var sendHistory = AppServices.settings.sendHistory
    @State private var recordListens = AppServices.settings.recordListens
    @State private var syncListens = AppServices.settings.syncListens
    @State private var releaseNotices = AppServices.settings.releaseNotices
    @State private var musicPip = AppServices.settings.musicPip
    @State private var liveActivity = AppServices.settings.liveActivity
    @State private var lyricsInArtist = AppServices.settings.lyricsInArtist
    @State private var lyricsInArtwork = AppServices.settings.lyricsInArtwork
    @State private var language = AppServices.settings.language
    @State private var originalTitles = AppServices.settings.originalTitles
    @State private var pinnedTab = IOSShell.shared.pinnedTab
    @State private var pairText = ""
    @State private var aiConfigured = AppServices.ai.configured
    @State private var confirmLogout = false
    @State private var confirmDeleteDownloads = false
    @State private var confirmEraseStats = false
    /// Claude の中継の接続の QR をカメラで読んでいる（Android と同じ。貼り付けも残す）。
    @State private var scanningAi = false
    @State private var account = AppServices.account!

    var body: some View {
        Form {
            accountSection
            Section {
                Toggle(isOn: $sendHistory) {
                    SettingsLabel(title: L.t("再生した曲を YouTube Music の再生履歴に残す", "Save played songs to your YouTube Music history"),
                                  detail: L.t("オフにすると、wave で聴いた曲は履歴やおすすめに使われません", "When off, songs you play in wave won't be used for history or recommendations"))
                }
                .onChange(of: sendHistory) { _, v in
                    AppServices.settings.sendHistory = v
                    AppServices.settings.save()
                }
                Toggle(isOn: $recordListens) {
                    SettingsLabel(title: L.t("聴いた記録をこの端末に残す（統計）", "Keep a listening log on this device (stats)"),
                                  detail: L.t("30 秒（短い曲は半分）聴くたびに、曲名・時刻・聴いた時間をこの端末の中に残し、統計・再生履歴に使います", "Each time you listen for 30 seconds (half for short songs), wave keeps the song, time and listening time on this device for Stats & history"))
                }
                .onChange(of: recordListens) { _, v in
                    AppServices.settings.recordListens = v
                    AppServices.settings.save()
                }
                Toggle(isOn: $syncListens) {
                    SettingsLabel(title: L.t("聴取ログをほかの端末と同期", "Sync the listening log with other devices"),
                                  detail: L.t("連携のグループの端末の間で、聴いた記録を中継（暗号化）経由で合わせます。切ると送らず、受け取りもしません", "Keeps your listening log in step across the devices in your Connect group via the relay (encrypted). When off, nothing is sent or received"))
                }
                .onChange(of: syncListens) { _, v in
                    AppServices.settings.syncListens = v
                    AppServices.settings.save()
                    AppServices.connect?.setSyncListens(v)
                }
                Button(role: .destructive) { confirmEraseStats = true } label: {
                    SettingsLabel(title: L.t("統計を全消去", "Erase all stats"),
                                  detail: L.t("この iPhone に記録した聴取ログをすべて消します。元に戻せません", "Deletes the whole listening log recorded on this iPhone. This can't be undone"))
                }
                .confirmationDialog(L.t("統計を全消去しますか？", "Erase all stats?"), isPresented: $confirmEraseStats, titleVisibility: .visible) {
                    Button(L.t("全消去", "Erase"), role: .destructive) { AppServices.listens.clear() }
                    Button(L.t("キャンセル", "Cancel"), role: .cancel) {}
                } message: {
                    Text(L.t("この iPhone の聴取ログをすべて消します。Spotify・YouTube Music から取り込んだ履歴も消えます。元に戻せません", "This deletes the whole listening log on this iPhone, including history imported from Spotify or YouTube Music. This can't be undone"))
                }
                Toggle(isOn: $liveActivity) {
                    SettingsLabel(title: L.t("ロック画面の再生中（Live Activity）", "Lock Screen player (Live Activity)"),
                                  detail: L.t("ロック画面とダイナミックアイランドに、評価のボタンと次に流れる曲を出す。評価したあとにボタンを押すとプレイリストへ追加する画面を開く",
                                              "Show a like button and the next songs on the Lock Screen and in the Dynamic Island. After liking, the button opens Add to Playlist"))
                }
                .onChange(of: liveActivity) { _, v in
                    AppServices.settings.liveActivity = v
                    AppServices.settings.save()
                    WidgetSync.shared.liveActivitySettingChanged()
                }
                Toggle(isOn: $musicPip) {
                    SettingsLabel(title: L.t("音楽の再生中も小窓を出す", "Picture in picture for music"),
                                  detail: L.t("ホームへ戻ると、曲名とジャケットを小窓に出す。小窓のボタンで再生・一時停止と、次の曲・前の曲へ",
                                              "When you leave wave, show the song and artwork in a small window. Its buttons play, pause and skip songs"))
                }
                .onChange(of: musicPip) { _, v in
                    AppServices.settings.musicPip = v
                    AppServices.settings.save()
                    MusicPip.shared.settingChanged()
                }
            } header: {
                Text(L.t("再生", "Play"))
            }
            Section {
                if #available(iOS 26.0, *) {
                    Toggle(isOn: $lyricsInArtwork) {
                        SettingsLabel(title: L.t("全画面のジャケット", "Full-screen artwork"),
                                      detail: L.t("ロック画面の大きなジャケットを、ぼかしたジャケットの上に今の行と次の行を描いた絵にする",
                                                  "Replace the large Lock Screen artwork with the current and next line over the blurred cover"))
                    }
                    .onChange(of: lyricsInArtwork) { _, v in
                        AppServices.settings.lyricsInArtwork = v
                        lockScreenLyricsChanged()
                    }
                }
                Toggle(isOn: $lyricsInArtist) {
                    SettingsLabel(title: L.t("アーティスト名の欄", "Artist name"),
                                  detail: L.t("再生中のアーティスト名を今の行に替える。車・イヤホン・時計の画面にも出る",
                                              "Replace the artist name with the current line. Car, headphone and watch displays show it too"))
                }
                .onChange(of: lyricsInArtist) { _, v in
                    AppServices.settings.lyricsInArtist = v
                    lockScreenLyricsChanged()
                }
            } header: {
                Text(L.t("ロック画面の歌詞", "Lyrics on the Lock Screen"))
            } footer: {
                Text(L.t("時刻付きの歌詞がある曲で、歌っている行を出します", "For songs with synced lyrics, shows the line being sung"))
            }
            downloadsSection
            claudeSection
            Section {
                Toggle(isOn: $releaseNotices) {
                    SettingsLabel(title: L.t("新作の通知", "New release notifications"),
                                  detail: L.t("登録したアーティストのアルバム・シングル・動画が出たら知らせる（6時間ほどおきに確かめる。閉じている間は iPhone が決めた時に）",
                                              "Notify when artists you subscribe to release albums, singles or videos (checked about every 6 hours; while wave is closed, when iPhone allows)"))
                }
                .onChange(of: releaseNotices) { _, v in
                    AppServices.settings.releaseNotices = v
                    AppServices.settings.save()
                    ReleaseRefresh.schedule()
                }
            } header: {
                Text(L.t("通知", "Notifications"))
            }
            Section {
                Picker(L.t("画面の言語", "App language"), selection: $language) {
                    Text(L.t("端末に合わせる", "Use device language")).tag("system")
                    Text("日本語").tag("ja")
                    Text("English").tag("en")
                }
                .onChange(of: language) { _, v in
                    guard v != AppServices.settings.language else { return }
                    AppServices.settings.language = v
                    AppServices.settings.save()
                    AppServices.toast.show(L.t("次の起動から反映されます", "Takes effect the next time you open wave"))
                }
            } header: {
                Text(L.t("言語", "Language"))
            } footer: {
                Text(L.t("YouTube から届く文字（棚の見出しなど）もこの言語になります。次の起動から反映されます",
                         "Text from YouTube (such as shelf titles) also uses this language. Takes effect the next time you open wave"))
            }
            Section {
                Toggle(isOn: $originalTitles) {
                    SettingsLabel(title: L.t("曲名を元の表記で", "Show titles as released"), detail: Settings.originalTitlesDetail)
                }
                .onChange(of: originalTitles) { _, v in
                    AppServices.settings.originalTitles = v
                    AppServices.settings.save()
                    AppServices.client.originalTitles = v
                }
            }
            Section {
                Picker(selection: $pinnedTab) {
                    ForEach([IOSTab.search, .ai, .library], id: \.self) { Text($0.title).tag($0) }
                } label: {
                    SettingsLabel(title: L.t("右に離して置くボタン", "Button on the right"),
                                  detail: L.t("下の欄の右に離して置き、下へ送って欄を畳んでも出しておく", "Kept on the right of the tab bar, even when it shrinks as you scroll"))
                }
                .onChange(of: pinnedTab) { _, v in
                    IOSShell.shared.pinnedTab = v
                    AppServices.settings.pinnedTab = v.rawValue
                    AppServices.settings.save()
                }
            } header: {
                Text(L.t("下の欄", "Tab bar"))
            }
            if AppServices.connect.configured {
                Section {
                    Button { AppServices.nav.devices() } label: {
                        HStack {
                            Label {
                                SettingsLabel(title: L.t("端末の連携", "Devices"),
                                              detail: L.t("ほかの端末と再生を引き継ぐ・端末を加える", "Move playback between devices and add devices"))
                            } icon: {
                                Image(systemName: "hifispeaker.2")
                            }
                            Spacer()
                            Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(.tertiary)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
            if account.isLoggedIn {
                Section {
                    // 押し間違いでログインが消えないよう、確かめてからログアウトする（Android と同じ）
                    Button(L.t("ログアウト", "Sign out"), role: .destructive) { confirmLogout = true }
                }
            }
            Section {
                LabeledContent("wave for iPhone", value: version)
                // 動作の記録（件数・状態だけで、認証情報・URL は書いていない）を送れるように
                ShareLink(item: AppPaths.file("wave.log")) { Label(L.t("動作の記録を共有", "Share the activity log"), systemImage: "doc.text") }
                Text(L.t("ログイン情報は iOS のキーチェーンに、この iPhone だけが読める形で保存します。",
                         "Your sign-in is stored in the iOS keychain, readable only on this iPhone."))
                    .font(.footnote).foregroundStyle(.secondary)
            } header: {
                Text(L.t("このアプリについて", "About"))
            }
        }
        .navigationTitle(L.t("設定", "Settings"))
        .onAppear { aiConfigured = AppServices.ai.configured }
        .sheet(isPresented: $scanningAi) {
            QrScanSheet(title: L.t("Claude の接続の QR を読む", "Scan Claude pairing QR code")) { text in pairAi(text) }
        }
        .confirmationDialog(L.t("ログアウトしますか？", "Sign out?"), isPresented: $confirmLogout, titleVisibility: .visible) {
            Button(L.t("ログアウト", "Sign out"), role: .destructive) { logOut() }
            Button(L.t("キャンセル", "Cancel"), role: .cancel) {}
        } message: {
            Text(L.t("この iPhone に保存したログイン情報を消します。", "This removes your sign-in saved on this iPhone."))
        }
    }

    private var version: String { Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.1.0" }

    // MARK: アカウント

    private func lockScreenLyricsChanged() {
        AppServices.settings.save()
        LockScreenLyrics.shared.settingsChanged()
    }

    private var accountSection: some View {
        Section {
            HStack(spacing: Kasane.Space.s4) {
                SettingsAvatar(name: account.name, photoUrl: account.photoUrl, size: 52)
                VStack(alignment: .leading, spacing: 2) {
                    Text(account.titleText)
                        .font(.headline).lineLimit(1)
                    Text(account.stateText).font(.footnote).foregroundStyle(.secondary)
                }
            }
            .padding(.vertical, Kasane.Space.s1)
            if !account.isLoggedIn {
                Button(L.t("ログイン", "Sign in")) { LoginGate.shared.skipped = false }
            }
            // ログインが切れたと確かめられた・疑いがある（ADR-0004）: Android と同じく、もう一度ログインを勧める。
            // 通信の失敗だけでは出さない。押してもログアウトはせず、ログインの画面を開くだけ（ログアウトは下の確認付きのボタン）
            if account.isLoggedIn, account.session == .expired {
                VStack(alignment: .leading, spacing: 2) {
                    Label(L.t("再ログインが必要です", "You need to sign in again"), systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.orange)
                    Text(L.t("ログインが切れました。もう一度ログインしてください", "Your sign-in has expired. Please sign in again"))
                        .font(.footnote).foregroundStyle(.secondary)
                }
                Button(L.t("ログインし直す", "Sign in again")) { LoginGate.shared.reLogin = true }
            } else if account.isLoggedIn, case .suspect = account.session {
                VStack(alignment: .leading, spacing: 2) {
                    Label(L.t("ログイン状態を確かめられていません", "Couldn't verify your sign-in"), systemImage: "exclamationmark.circle")
                        .foregroundStyle(.secondary)
                    Text(L.t("少し待っても直らなければ、もう一度ログインしてください。", "If this doesn't clear up soon, sign in again."))
                        .font(.footnote).foregroundStyle(.secondary)
                }
                Button(L.t("ログインし直す", "Sign in again")) { LoginGate.shared.reLogin = true }
            }
            if account.savedLoginUnreadable && !account.isLoggedIn {
                VStack(alignment: .leading, spacing: 2) {
                    Label(L.t("保存したログイン情報を読み込めませんでした", "Couldn't read your saved sign-in"), systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.orange)
                    Text(L.t("ログインし直すと上書きされます", "Signing in again will replace it")).font(.footnote).foregroundStyle(.secondary)
                }
            }
        } header: {
            Text(L.t("アカウント", "Account"))
        }
    }

    /// ログアウトして、ログインの画面を出す。
    private func logOut() {
        account.logOut()
        LoginGate.shared.skipped = false
    }

    // MARK: ダウンロード（ADR-0016 の 17）

    private var downloadsSection: some View {
        let downloads = AppServices.downloads!
        return Section {
            Picker(L.t("ダウンロードに使う通信", "Download over"), selection: Binding(get: { downloads.policy }, set: { downloads.setPolicy($0) })) {
                ForEach(DownloadNetworkPolicy.allCases, id: \.self) { Text(DownloadsModel.policyLabel($0)).tag($0) }
            }
            Toggle(isOn: Binding(get: { downloads.settings.smartDownloads }, set: { downloads.setSmart($0) })) {
                SettingsLabel(title: L.t("スマートダウンロード", "Smart downloads"),
                              detail: L.t("いつも聴いている曲・好きそうな曲・おすすめから、聴きそうな曲を毎日選び直して取っておく",
                                      "Automatically download songs you're likely to play from songs you play often, songs you might like and recommendations, refreshed daily"))
            }
            if downloads.settings.smartDownloads {
                Picker(L.t("曲数", "Songs"), selection: Binding(get: { downloads.settings.smartDownloadCount }, set: { downloads.setSmartCount($0) })) {
                    ForEach(SmartDownloads.countChoices, id: \.self) { Text(DownloadsModel.countLabel($0)).tag($0) }
                }
                Picker(L.t("容量の上限", "Storage limit"), selection: Binding(get: { downloads.settings.smartDownloadLimitGb }, set: { downloads.setSmartLimit($0) })) {
                    ForEach(SmartDownloads.limitChoicesGb, id: \.self) { Text($0 == 0 ? L.t("無制限", "No limit") : "\($0) GB").tag($0) }
                }
            }
            Button { AppServices.nav.downloads() } label: {
                HStack {
                    SettingsLabel(title: L.t("ダウンロード", "Downloads"), detail: DownloadsModel.statusText(downloads))
                    Spacer()
                    Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(.tertiary)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            Button(L.t("ダウンロードをすべて削除", "Delete all downloads"), role: .destructive) { confirmDeleteDownloads = true }
                .disabled(downloads.totalBytes == 0 && downloads.manifest.wanted.isEmpty)
                .confirmationDialog(L.t("ダウンロードをすべて削除しますか？", "Delete all downloads?"), isPresented: $confirmDeleteDownloads, titleVisibility: .visible) {
                    Button(L.t("すべて削除", "Delete all"), role: .destructive) { downloads.deleteAll() }
                    Button(L.t("キャンセル", "Cancel"), role: .cancel) {}
                } message: {
                    Text(L.t("この iPhone に取った曲をすべて消します。", "This removes all songs saved on this iPhone."))
                }
        } header: {
            Text(L.t("ダウンロード", "Downloads"))
        }
    }

    // MARK: Claude

    /// 接続の文字列（貼り付けたもの・QR から読んだもの）で Claude の中継につなぐ。
    private func pairAi(_ text: String) {
        if AiChat.pair(text) {
            pairText = ""
            aiConfigured = AppServices.ai.configured
            AppServices.toast.show(L.t("Claude の中継につなぎました", "Connected to the Claude bridge"))
        } else {
            AppServices.toast.show(L.t("wave の Claude の中継の接続の文字列ではありません", "That isn't a wave Claude bridge pairing text"))
        }
    }

    private var claudeSection: some View {
        Section {
            Text(aiConfigured ? L.t("\(AppServices.settings.aiName ?? AppServices.settings.aiUrl ?? "") の中継につないでいます", "Connected to \(AppServices.settings.aiName ?? AppServices.settings.aiUrl ?? "")")
                : L.t("家の PC の Claude Code で、歌詞の意味・似た曲・プレイリスト作りを頼めます", "Ask about lyrics, find similar songs and make playlists with Claude Code on your PC"))
            if aiConfigured {
                Button(L.t("接続を外す", "Disconnect"), role: .destructive) {
                    AiChat.unpair()
                    aiConfigured = AppServices.ai.configured
                }
            } else {
                Button(L.t("QR を読んでつなぐ", "Scan QR code to connect"), systemImage: "qrcode.viewfinder") { scanningAi = true }
                HStack {
                    SecureField("waveai://pair?u=…&t=…", text: $pairText)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    PasteButton(payloadType: String.self) { strings in
                        if let first = strings.first { pairText = first }
                    }
                    .labelStyle(.iconOnly)
                    .buttonBorderShape(.capsule)
                }
                Button(L.t("接続", "Connect")) { pairAi(pairText) }
                    .disabled(pairText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        } header: {
            Text("Claude")
        } footer: {
            if !aiConfigured {
                Text(L.t("家の PC で ai-bridge の ai_bridge.py --name wave --pair を動かし、出てきた waveai://pair?… の文字列を貼ってください",
                         "Run ai_bridge.py --name wave --pair from ai-bridge on your PC and paste the waveai://pair?… text it prints"))
            }
        }
    }
}

/// 見出しと小さな説明の2段。
private struct SettingsLabel: View {
    var title: String
    var detail: String

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
            Text(detail).font(.footnote).foregroundStyle(.secondary)
        }
    }
}

/// アカウントの絵（無ければ名前の頭文字の丸。Android と同じ）。
private struct SettingsAvatar: View {
    var name: String?
    var photoUrl: String?
    var size: CGFloat

    var body: some View {
        if let url = Ui.small(photoUrl) {
            Cover(url: url, size: size, round: true)
        } else {
            ZStack {
                Circle().fill(Color.accentColor.opacity(0.25))
                if let initial = name?.trimmingCharacters(in: .whitespaces).first {
                    Text(String(initial).uppercased()).font(.title2.weight(.semibold)).foregroundStyle(Color.accentColor)
                } else {
                    Image(systemName: "person.fill").font(.title2).foregroundStyle(Color.accentColor)
                }
            }
            .frame(width: size, height: size)
        }
    }
}
#endif
