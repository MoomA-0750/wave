#if os(macOS)
import SwiftUI
import WaveCore

/// 設定（Windows の SettingsPage と同じ並び）。
struct SettingsPageView: View {
    @State private var sendHistory = AppServices.settings.sendHistory
    @State private var recordListens = AppServices.settings.recordListens
    @State private var syncListens = AppServices.settings.syncListens
    @State private var releaseNotices = AppServices.settings.releaseNotices
    @State private var language = AppServices.settings.language
    @State private var originalTitles = AppServices.settings.originalTitles
    @State private var pairText = ""
    @State private var aiConfigured = AppServices.ai.configured
    @State private var confirmLogout = false
    @State private var confirmDeleteDownloads = false
    @State private var confirmEraseStats = false
    @State private var keepPlaying = AppServices.settings.keepPlayingWhenClosed
    @State private var discordOn = AppServices.settings.discordPresence
    @State private var discordId = AppServices.settings.discordClientId ?? ""
    @State private var discordState = SettingsPageView.discordStateText()

    var body: some View {
        let account = AppServices.account!
        ScrollView {
            VStack(alignment: .leading, spacing: Kasane.Space.s2) {
                Text(L.t("設定", "Settings")).font(.system(size: 48, weight: .bold)).padding(.bottom, Kasane.Space.s4) // apple-ui-allow: 見出し・歌詞の大きさ（Windows 版と揃える）

                section(L.t("アカウント", "Account"))
                card {
                    HStack(spacing: Kasane.Space.s4) {
                        if let url = Ui.small(account.photoUrl) {
                            Cover(url: url, size: 56, round: true)
                        } else {
                            Image(systemName: "person.crop.circle.fill").font(.system(size: 50)).foregroundStyle(.secondary) // apple-ui-allow: 記号の大きさ（Windows 版と揃える）
                        }
                        VStack(alignment: .leading, spacing: 2) {
                            Text(account.titleText).subtitleStyle()
                            Text(account.stateText).subtle()
                        }
                        Spacer()
                        Button(account.isLoggedIn ? L.t("ログアウト", "Sign out") : L.t("ログイン", "Sign in")) {
                            if account.isLoggedIn { confirmLogout = true } else { LoginWindowController.show() }
                        }
                    }
                }
                // ログインが切れたと確かめられた・疑いがある（ADR-0004）: Android と同じく、もう一度ログインを勧める。
                // 通信の失敗だけでは出さない
                if account.isLoggedIn, account.session == .expired {
                    warning(L.t("再ログインが必要です", "You need to sign in again"),
                            L.t("ログインが切れました。もう一度ログインしてください", "Your sign-in has expired. Please sign in again")) {
                        Button(L.t("ログインし直す", "Sign in again")) { LoginWindowController.show() }
                    }
                } else if account.isLoggedIn, case .suspect = account.session {
                    warning(L.t("ログイン状態を確かめられていません", "Couldn't verify your sign-in"),
                            L.t("少し待っても直らなければ、もう一度ログインしてください。", "If this doesn't clear up soon, sign in again.")) {
                        Button(L.t("ログインし直す", "Sign in again")) { LoginWindowController.show() }
                    }
                }
                if account.savedLoginUnreadable && !account.isLoggedIn {
                    warning(L.t("保存したログイン情報を読み込めませんでした", "Couldn't read your saved sign-in"), L.t("ログインし直すと上書きされます", "Signing in again will replace it")) {
                        EmptyView()
                    }
                }

                section(L.t("再生", "Play"))
                card {
                    toggleRow(L.t("再生した曲を YouTube Music の再生履歴に残す", "Save played songs to your YouTube Music history"),
                              L.t("オフにすると、wave で聴いた曲は履歴やおすすめに使われません", "When off, songs you play in wave won't be used for history or recommendations"),
                              isOn: $sendHistory)
                        .onChange(of: sendHistory) { _, v in
                            AppServices.settings.sendHistory = v
                            AppServices.settings.save()
                        }
                }
                card {
                    toggleRow(L.t("聴いた記録をこの端末に残す（統計）", "Keep a listening log on this device (stats)"),
                              L.t("30 秒（短い曲は半分）聴くたびに、曲名・時刻・聴いた時間をこの端末の中に残し、統計・再生履歴に使います", "Each time you listen for 30 seconds (half for short songs), wave keeps the song, time and listening time on this device for Stats & history"),
                              isOn: $recordListens)
                        .onChange(of: recordListens) { _, v in
                            AppServices.settings.recordListens = v
                            AppServices.settings.save()
                        }
                    toggleRow(L.t("聴取ログをほかの端末と同期", "Sync the listening log with other devices"),
                              L.t("連携のグループの端末の間で、聴いた記録を中継（暗号化）経由で合わせます。切ると送らず、受け取りもしません", "Keeps your listening log in step across the devices in your Connect group via the relay (encrypted). When off, nothing is sent or received"),
                              isOn: $syncListens)
                        .onChange(of: syncListens) { _, v in
                            AppServices.settings.syncListens = v
                            AppServices.settings.save()
                            AppServices.connect?.setSyncListens(v)
                        }
                }
                card {
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("統計を全消去", "Erase all stats"))
                            Text(L.t("この Mac に記録した聴取ログをすべて消します。元に戻せません", "Deletes the whole listening log recorded on this Mac. This can't be undone"))
                                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 40)
                        Button(L.t("全消去…", "Erase…"), role: .destructive) { confirmEraseStats = true }
                    }
                }
                .confirmationDialog(L.t("統計を全消去しますか？", "Erase all stats?"), isPresented: $confirmEraseStats) {
                    Button(L.t("全消去", "Erase"), role: .destructive) { AppServices.listens.clear() }
                    Button(L.t("キャンセル", "Cancel"), role: .cancel) {}
                } message: {
                    Text(L.t("この Mac の聴取ログをすべて消します。Spotify・YouTube Music から取り込んだ履歴も消えます。元に戻せません", "This deletes the whole listening log on this Mac, including history imported from Spotify or YouTube Music. This can't be undone"))
                }
                card {
                    toggleRow(L.t("新作の通知", "New release notifications"),
                              L.t("登録したアーティストのアルバム・シングル・動画が出たら知らせる（wave が動いている間、6時間おきに確かめる）",
                                  "Notify when artists you subscribe to release albums, singles or videos (checked every 6 hours while wave is running)"),
                              isOn: $releaseNotices)
                        .onChange(of: releaseNotices) { _, v in
                            AppServices.settings.releaseNotices = v
                            AppServices.settings.save()
                        }
                }

                downloadsSection

                section("Discord")
                card {
                    VStack(alignment: .leading, spacing: Kasane.Space.s2) {
                        toggleRow(L.t("Discord に再生中の曲を出す", "Show what you're playing on Discord"),
                                  L.t("この Mac の Discord のアプリに「聴いています」を出します。スマホなどほかの端末で鳴らしている曲も出します",
                                      "Shows “Listening to” through the Discord app on this Mac, including songs playing on your other devices"),
                                  isOn: $discordOn)
                            .onChange(of: discordOn) { _, _ in saveDiscord() }
                        Text(L.t("discord.com/developers/applications で「wave」という名前のアプリケーションを作り、その Application ID を貼ってください",
                                 "Create an application named “wave” at discord.com/developers/applications and paste its Application ID"))
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        TextField("Application ID", text: $discordId).textFieldStyle(.roundedBorder)
                            .onSubmit { saveDiscord() }
                            .onChange(of: discordId) { _, _ in saveDiscord() }
                        if !discordState.isEmpty {
                            Text(discordState).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }

                section("Claude")
                card {
                    VStack(alignment: .leading, spacing: Kasane.Space.s2) {
                        Text(aiConfigured ? L.t("\(AppServices.settings.aiName ?? AppServices.settings.aiUrl ?? "") の中継につないでいます", "Connected to \(AppServices.settings.aiName ?? AppServices.settings.aiUrl ?? "")")
                            : L.t("家の PC の Claude Code で、歌詞の意味・似た曲・プレイリスト作りを頼めます", "Ask about lyrics, find similar songs and make playlists with Claude Code on your PC"))
                        Text(L.t("家の PC で ai-bridge の ai_bridge.py --name wave --pair を動かし、出てきた waveai://pair?… の文字列を貼ってください",
                                 "Run ai_bridge.py --name wave --pair from ai-bridge on your PC and paste the waveai://pair?… text it prints"))
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: Kasane.Space.s2) {
                            SecureField("waveai://pair?u=…&t=…", text: $pairText).textFieldStyle(.roundedBorder)
                            Button(L.t("接続", "Connect")) {
                                if AiChat.pair(pairText) {
                                    pairText = ""
                                    aiConfigured = AppServices.ai.configured
                                } else {
                                    AppServices.player.message = L.t("wave の Claude の中継の接続の文字列ではありません", "That isn't a wave Claude bridge pairing text")
                                }
                            }
                            if aiConfigured {
                                Button(L.t("接続を外す", "Disconnect")) {
                                    AiChat.unpair()
                                    aiConfigured = AppServices.ai.configured
                                }
                            }
                        }
                    }
                }

                section(L.t("言語", "Language"))
                card {
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("画面の言語", "App language"))
                            Text(L.t("YouTube から届く文字（棚の見出しなど）もこの言語になります。次の起動から反映されます",
                                     "Text from YouTube (such as shelf titles) also uses this language. Takes effect the next time you open wave"))
                                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 40)
                        Picker("", selection: $language) {
                            Text(L.t("端末に合わせる", "Use device language")).tag("system")
                            Text("日本語").tag("ja")
                            Text("English").tag("en")
                        }
                        .labelsHidden()
                        .frame(width: 200)
                        .onChange(of: language) { _, v in
                            guard v != AppServices.settings.language else { return }
                            AppServices.settings.language = v
                            AppServices.settings.save()
                            AppServices.toast.show(L.t("次の起動から反映されます", "Takes effect the next time you open wave"))
                        }
                    }
                }
                card {
                    toggleRow(L.t("曲名を元の表記で", "Show titles as released"), Settings.originalTitlesDetail, isOn: $originalTitles)
                        .onChange(of: originalTitles) { _, v in
                            AppServices.settings.originalTitles = v
                            AppServices.settings.save()
                            AppServices.client.originalTitles = v
                        }
                }

                section(L.t("このアプリについて", "About"))
                card {
                    VStack(alignment: .leading, spacing: Kasane.Space.s1) {
                        Text("wave for Mac \(Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.1.0")")
                        Text(L.t("ログイン情報は macOS のキーチェーンに、このユーザーとこの Mac だけが読める形で保存します。",
                                 "Your sign-in is stored in the macOS keychain, readable only by this user on this Mac."))
                            .font(.caption).foregroundStyle(.secondary)
                        Text(L.t("データの場所: ", "Data folder: ") + AppPaths.data.path).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                }
            }
            .padding(EdgeInsets(top: Kasane.Space.s8, leading: Kasane.Space.s10, bottom: Kasane.Space.s8, trailing: Kasane.Space.s10))
            .frame(maxWidth: 880, alignment: .leading)
        }
        .task {
            // Discord へのつなぎ具合は裏で変わるので、開いている間は時々書き直す
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(2))
                discordState = Self.discordStateText()
            }
        }
        .confirmationDialog(L.t("ログアウトしますか？", "Sign out?"), isPresented: $confirmLogout) {
            Button(L.t("ログアウト", "Sign out"), role: .destructive) { AppServices.account.logOut() }
            Button(L.t("キャンセル", "Cancel"), role: .cancel) {}
        } message: {
            Text(L.t("この Mac に保存したログイン情報を消します。", "This removes your sign-in saved on this Mac."))
        }
    }

    // ダウンロード（ADR-0016 の 17）
    @ViewBuilder
    private var downloadsSection: some View {
        let downloads = AppServices.downloads!
        section(L.t("ダウンロード", "Downloads"))
        card {
            HStack {
                Text(L.t("ダウンロードに使う通信", "Download over"))
                Spacer(minLength: 40)
                Picker("", selection: Binding(get: { downloads.policy }, set: { downloads.setPolicy($0) })) {
                    ForEach(DownloadNetworkPolicy.allCases, id: \.self) { Text(DownloadsModel.policyLabel($0)).tag($0) }
                }
                .labelsHidden()
                .frame(width: 280)
            }
        }
        card {
            VStack(alignment: .leading, spacing: Kasane.Space.s2) {
                toggleRow(L.t("スマートダウンロード", "Smart downloads"),
                          L.t("いつも聴いている曲・好きそうな曲・おすすめから、聴きそうな曲を毎日選び直して取っておく",
                              "Automatically download songs you're likely to play from songs you play often, songs you might like and recommendations, refreshed daily"),
                          isOn: Binding(get: { downloads.settings.smartDownloads }, set: { downloads.setSmart($0) }))
                if downloads.settings.smartDownloads {
                    HStack {
                        Text(L.t("曲数", "Songs"))
                        Spacer()
                        Picker("", selection: Binding(get: { downloads.settings.smartDownloadCount }, set: { downloads.setSmartCount($0) })) {
                            ForEach(SmartDownloads.countChoices, id: \.self) { Text(DownloadsModel.countLabel($0)).tag($0) }
                        }
                        .labelsHidden()
                        .fixedSize()
                    }
                    HStack {
                        Text(L.t("容量の上限", "Storage limit"))
                        Spacer()
                        Picker("", selection: Binding(get: { downloads.settings.smartDownloadLimitGb }, set: { downloads.setSmartLimit($0) })) {
                            ForEach(SmartDownloads.limitChoicesGb, id: \.self) { Text($0 == 0 ? L.t("無制限", "No limit") : "\($0) GB").tag($0) }
                        }
                        .labelsHidden()
                        .fixedSize()
                    }
                }
            }
        }
        card {
            toggleRow(L.t("窓を閉じても再生を続ける", "Keep playing when the window is closed"),
                      L.t("赤丸で窓を閉じても wave を終了せず、裏で曲を鳴らし続けます。Dock のアイコンを押すと窓が戻ります", "Closing the window with the red button keeps wave running and playing in the background. Click the Dock icon to bring the window back"),
                      isOn: Binding(get: { keepPlaying }, set: { keepPlaying = $0; AppServices.settings.keepPlayingWhenClosed = $0; AppServices.settings.save() }))
        }
        card {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(L.t("ダウンロード", "Downloads"))
                    Text(DownloadsModel.statusText(downloads)).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 40)
                Button(L.t("開く", "Open")) { AppServices.nav.downloads() }
                Button(L.t("すべて削除", "Delete all"), role: .destructive) { confirmDeleteDownloads = true }
                    .disabled(downloads.totalBytes == 0 && downloads.manifest.wanted.isEmpty)
            }
        }
        .confirmationDialog(L.t("ダウンロードをすべて削除しますか？", "Delete all downloads?"), isPresented: $confirmDeleteDownloads) {
            Button(L.t("すべて削除", "Delete all"), role: .destructive) { downloads.deleteAll() }
            Button(L.t("キャンセル", "Cancel"), role: .cancel) {}
        } message: {
            Text(L.t("この Mac に取った曲をすべて消します。", "This removes all songs saved on this Mac."))
        }
    }

    private func saveDiscord() {
        // ID は数字だけ（貼るときに混ざった空白などは落とす）
        let id = String(discordId.filter { $0.isASCII && $0.isNumber })
        let settings = AppServices.settings!
        guard settings.discordPresence != discordOn || settings.discordClientId != (id.isEmpty ? nil : id) else { return }
        settings.discordPresence = discordOn
        settings.discordClientId = id.isEmpty ? nil : id
        settings.save()
        AppServices.discord.push()
        discordState = Self.discordStateText()
    }

    private static func discordStateText() -> String {
        let settings = AppServices.settings!
        if !settings.discordPresence { return "" }
        if settings.discordClientId == nil { return L.t("Application ID を入れると出せます", "Enter the Application ID to turn this on") }
        return AppServices.discord.statusText
    }

    private func section(_ title: String) -> some View {
        Text(title).font(.body.weight(.semibold)).padding(.top, Kasane.Space.s4).padding(.bottom, Kasane.Space.s1)
    }

    private func card<C: View>(@ViewBuilder _ content: () -> C) -> some View {
        content()
            .padding(Kasane.Space.s4)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: Kasane.Radius.base, style: Kasane.cornerStyle).fill(Color.primary.opacity(0.05)))
            .overlay(RoundedRectangle(cornerRadius: Kasane.Radius.base, style: Kasane.cornerStyle).strokeBorder(Color.primary.opacity(0.08)))
    }

    private func toggleRow(_ title: String, _ detail: String, isOn: Binding<Bool>) -> some View {
        HStack {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                Text(detail).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 40)
            Toggle("", isOn: isOn).toggleStyle(.switch).labelsHidden()
        }
    }

    private func warning<A: View>(_ title: String, _ message: String, @ViewBuilder action: () -> A) -> some View {
        HStack(alignment: .top, spacing: Kasane.Space.s3) {
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.yellow)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.body.weight(.semibold))
                Text(message).font(.callout)
            }
            Spacer()
            action()
        }
        .padding(Kasane.Space.s3)
        .background(RoundedRectangle(cornerRadius: Kasane.Radius.base, style: Kasane.cornerStyle).fill(Color.yellow.opacity(0.12)))
    }
}
#endif
