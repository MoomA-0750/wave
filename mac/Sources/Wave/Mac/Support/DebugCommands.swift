#if os(macOS)
#if WAVE_DEBUG
import AppKit
import Foundation
import MediaPlayer
import UserNotifications
import WaveCore

/// 開発用（WAVE_DEBUG を付けて組んだときだけ）: データの場所の debug-command.txt に書いた命令を行い、結果を記録に書く
/// （Windows の DebugCommands・Android の DebugActions と同じ）。画面の操作を外から確かめるためのもの。iPhone と同じ命令は Shared の DebugCommon で行う。
@MainActor
enum DebugCommands {
    static func start() { DebugCommon.start(run) }

    private static func run(_ line: String) async {
        let (command, arg) = DebugCommon.split(line)
        let player = AppServices.player!
        let nav = AppServices.nav!
        let window = MainWindowModel.shared
        switch command {
        case "home": nav.home()
        case "login": LoginWindowController.show()
        case "login-probe": LoginProbe.run()
        case "lyrics": nav.lyrics()
        case "devices": nav.devices()
        case "artist":
            // 引数が無ければ今の曲のアーティスト
            if let id = arg.isEmpty ? player.current?.artists.first(where: { $0.browseId != nil })?.browseId : arg { nav.artist(id) }
        case "album":
            if let id = arg.isEmpty ? player.current?.album?.browseId : arg { nav.album(id) }
        case "song":
            // 今の曲の画面
            if let song = player.current { nav.song(song) }
        case "back": nav.goBack()
        case "podcast-play":
            // 番組のページでエピソードを押したのと同じ流し方（引数は「browseId [番号]」）
            let p = arg.split(separator: " ").map(String.init)
            guard let id = p.first, let page = (try? await AppServices.music.podcast(id))?.value, !page.episodes.isEmpty else {
                AppPaths.log("debug podcast-play failed")
                break
            }
            let i = min(Int(p.count > 1 ? p[1] : "0") ?? 0, page.episodes.count - 1)
            player.playList(page.episodes.map(\.song), start: i, source: page.playlistId)
            AppPaths.log("debug podcast-play title=\(page.episodes[i].song.title) artist=\(page.episodes[i].song.artistsText) queue=\(player.queue.count)")
        case "search-tab":
            // 検索の結果の絞り込み（all・songs・artists・albums・podcasts・episodes・live・lyrics）を選ぶ
            SearchPageModel.current?.tab = arg
            try? await Task.sleep(for: .milliseconds(2500))
            AppPaths.log("debug search-tab \(arg) podcasts=\(SearchPageModel.current?.podcasts.count ?? -1) episodes=\(SearchPageModel.current?.episodes.count ?? -1)")
        case "search-fail":
            // 開発用: 開いている検索のページを「読み込めなかった」にする（失敗の出し方の確かめ。network・http・parse・notLoggedIn）
            let kinds: [String: FailureKind] = ["network": .network, "http": .http, "parse": .parse, "notLoggedIn": .notLoggedIn]
            if let model = SearchPageModel.current {
                model.songs = []
                model.albums = []
                model.artists = []
                model.top = nil
                model.failure = kinds[arg] ?? .network
                model.podcastsFailure = kinds[arg] ?? .network
                model.liveFailure = kinds[arg] ?? .network
            }
        case "library-kind": window.libraryKind = arg.isEmpty || arg == "all" ? nil : arg
        case "search":
            // 上の検索欄に打って Enter を押したのと同じ
            window.searchFor(arg)
        case "suggest":
            window.searchText = arg
            window.searchTextChanged(arg)
            try? await Task.sleep(for: .milliseconds(1500))
            AppPaths.log("debug suggest n=\(window.suggestions.count)")
        case "pane":
            switch arg {
            case "queue": window.showQueue()
            case "history": window.showQueue(history: true)
            case "ai": window.showAi()
            case "ai-toggle": window.toggleAi()
            case "close": window.setRightPane(open: false, queue: false)
            default: window.setRightPane(open: true, queue: false)
            }
            AppPaths.log("debug pane \(arg) right=\(window.showRight) view=\(window.rightView)")
        case "fullscreen": window.setFullScreen(arg == "on")
        case "video": window.showVideo = arg == "on"
        case "video-expand": window.expandVideo()
        case "video-only": window.toggleVideoOnly()
        case "video-pip": if arg == "off" { VideoPip.shared.close() } else { VideoPip.shared.open() }
        case "window-fullscreen": window.setWindowFullScreen(arg == "on")
        case "ai-pair":
            AppPaths.log("debug ai pair ok=\(AiChat.pair(arg))")
        case "ai":
            window.showAi()
            AppServices.ai.send(arg)
            try? await Task.sleep(for: .milliseconds(300))
            while AppServices.ai.running { try? await Task.sleep(for: .milliseconds(500)) }
            for m in AppServices.ai.messages {
                let text: String = switch m {
                case .user: "user"
                case .assistant(let t, let videoId): "assistant chars=\(t.count) stamps=\(AiText.timestamps(t).map(\.label)) synced=\(videoId != nil)"
                case .action(let t): "action " + t
                case .songs(let s): "songs n=\(s.count)"
                case .failure(let t): "failure " + t
                }
                AppPaths.log("debug ai " + text)
            }
        // Claude の会話の履歴: 一覧・新しい会話・開く（番号）・消す（番号）・最後の答えの時刻へ飛ぶ（番号）
        case "ai-history":
            let chat = AppServices.ai!
            for (i, c) in chat.history.conversations.enumerated() {
                AppPaths.log("debug ai history \(i) title_chars=\(c.title.count) messages=\(c.messages.count) current=\(c.id == chat.conversationId)")
            }
            AppPaths.log("debug ai history n=\(chat.history.conversations.count)")
        case "ai-new":
            AppServices.ai.clear()
        case "ai-open":
            let list = AppServices.ai.history.conversations
            let i = Int(arg) ?? 0
            if list.indices.contains(i) { AppServices.ai.open(list[i].id) }
            AppPaths.log("debug ai open messages=\(AppServices.ai.messages.count)")
        case "ai-delete":
            let list = AppServices.ai.history.conversations
            let i = Int(arg) ?? 0
            if list.indices.contains(i) { AppServices.ai.delete(list[i].id) }
        case "ai-seek":
            var found: (String?, AiText.Timestamp?) = (nil, nil)
            for case .assistant(let t, let videoId) in AppServices.ai.messages.reversed() {
                let stamps = AiText.timestamps(t)
                if stamps.isEmpty { continue }
                found = (videoId, stamps.indices.contains(Int(arg) ?? 0) ? stamps[Int(arg) ?? 0] : nil)
                break
            }
            AppPaths.log("debug ai seek stamp=\(found.1?.label ?? "nil") synced=\(found.0 != nil)")
            if let id = found.0, let stamp = found.1 { AiChat.seek(videoId: id, positionMs: stamp.positionMs) }
        case "membership-toggle":
            // 追加の画面で、名前の一致するプレイリストの行を押したのと同じ（入っていれば外し、無ければ足す）
            guard let song = player.current, let target = AppServices.library.editable.first(where: { $0.title == arg }) else {
                AppPaths.log("debug membership-toggle no playlist")
                break
            }
            let status = await AppServices.library.membership.check(target.playlistId, song.videoId)
            if status == .isIn { _ = await SongActions.remove(target, song) } else { await SongActions.add(target, song) }
            AppPaths.log("debug membership-toggle was=\(status) inPlaylist=\(player.inPlaylist)")
        case "album-play":
            // アルバムの検索の先頭を、アルバムのページの再生と同じく鳴らす。最後の2曲目から始める（流し終えたあとのラジオを確かめる）
            guard let found = (try? await AppServices.music.searchAlbums(arg))?.value?.items.first,
                  let album = (try? await AppServices.music.album(found.browseId))?.value, !album.songs.isEmpty
            else {
                AppPaths.log("debug album-play failed")
                break
            }
            player.playList(album.songs, start: max(0, album.songs.count - 2), source: found.browseId)
            AppPaths.log("debug album-play songs=\(album.songs.count) index=\(player.index)")
        case "artist-play":
            // アーティストのページの再生ボタンと同じ流し方（人気の曲から始め、「すべての曲」の残りを足す）
            guard let artist = (try? await AppServices.music.artist(arg))?.value else { break }
            let all = artist.allSongsPlaylistId.map { id in Task { try? await AppServices.music.fullPlaylist(id) } }
            await player.playArtist(arg, artist.topSongs, start: 0, shuffle: nil, allSongs: all)
            AppPaths.log("debug artist-play queue=\(player.queue.count) artists=\(Set(player.queue.compactMap { $0.artists.first?.name }).count)")
        case "queue-clear": player.clearUserQueue()
        case "volume": player.volume = Double(arg) ?? player.volume
        case "set-like":
            // 検索の先頭の曲の評価を直接変える（確かめで変えた評価を戻す）。引数は「on|off 検索語」
            let p = arg.split(separator: " ", maxSplits: 1).map(String.init)
            guard p.count == 2, let song = await DebugCommon.firstSong(p[1]) else { break }
            let r = try? await AppServices.music.setLiked(song.videoId, liked: p[0] == "on")
            if r?.isOk == true { AppServices.library.likedChanged(song.videoId, p[0] == "on") }
            AppPaths.log("debug set-like \(p[0]) ok=\(r?.isOk ?? false) liked=\(AppServices.library.isLiked(song.videoId))")
        case "dialog-close":
            Dialogs.shared.addToPlaylist = nil
            Dialogs.shared.creating = false
        case "next": player.next()
        case "now":
            AppPaths.log("debug now showVideo=\(window.showVideo) keep=\(player.keepVideo) hasVideo=\(player.hasVideo) mv=\(MusicVideoPlayer.shared.state) title=\(player.current?.title ?? "nil") position=\(Int(player.position)) duration=\(Int(player.duration)) playing=\(player.isPlaying) loading=\(player.isLoading) like=\(String(describing: player.like)) lyrics=\(player.lyrics != nil) video=\(player.video != nil) remote=\(player.isRemote) videoSize=\(MusicVideoPlayer.shared.player.currentItem?.presentationSize ?? .zero) remoteLive=\(player.remoteLivePlayer.timeControlStatus.rawValue) waiting=\(player.remoteLivePlayer.reasonForWaitingToPlay?.rawValue ?? "-") item=\(player.remoteLivePlayer.currentItem?.status.rawValue ?? -1) itemError=\(player.remoteLivePlayer.currentItem?.error?.localizedDescription ?? "-") liveSize=\(player.remoteLivePlayer.currentItem?.presentationSize ?? .zero)")
        case "route":
            AppPaths.log("debug route=\(nav.current.route) back=\(nav.canGoBack)")
        case "widget-items":
            // ワンタップ再生の候補（種類ごとの数と先頭）
            let items = WidgetStore.items
            for kind in WidgetItem.Kind.allCases {
                let some = items.filter { $0.kind == kind }
                AppPaths.log("debug widget-items \(kind.rawValue)=\(some.count) first=\(some.first?.title ?? "-")")
            }
        case "widget-item":
            // ワンタップ再生のボタンを押したのと同じ頼み（引数は「種類 何番目 [shuffle]」。例: widget-item live 0）
            let p = arg.split(separator: " ").map(String.init)
            let some = WidgetStore.items.filter { $0.kind.rawValue == p.first }
            guard p.count >= 2, let i = Int(p[1]), i < some.count else { break }
            AppPaths.log("debug widget-item \(some[i].kind.rawValue) title=\(some[i].title) current=\(some[i].isCurrent(WidgetStore.nowPlaying))")
            await WidgetBridge.run(.playItem(some[i], shuffle: p.count > 2))
            AppPaths.log("debug widget-item done playing=\(player.isPlaying) source=\(player.sourceId ?? "-") title=\(player.current?.title ?? "-")")
        case "live-play":
            // ライブ配信の検索の先頭を、検索の行を押したのと同じく鳴らす
            let page = (try? await AppServices.music.searchLive(arg))?.value
            AppPaths.log("debug live-play found=\(page?.songs.count ?? -1) continuation=\(page?.continuation != nil) first=\(page?.songs.first?.title ?? "-")")
            if let song = page?.songs.first { player.playSong(song) }
        case "live-unmarked":
            // ライブの印の無い曲として渡しても、ライブと分かって HLS で流すか（引数は videoId）
            player.playSong(Song(videoId: arg, title: arg, artists: [], album: nil, durationSeconds: 100, thumbnailUrl: nil))
        case "live-tab":
            // 検索して「ライブ」の絞り込みを開いたのと同じ
            window.searchFor(arg)
            try? await Task.sleep(for: .milliseconds(500))
            SearchPageModel.current?.tab = "live"
            for _ in 0..<40 where SearchPageModel.current?.liveLoading != false { try? await Task.sleep(for: .milliseconds(250)) }
            try? await Task.sleep(for: .milliseconds(300))
            let rows = SearchPageModel.current?.liveSongs ?? []
            AppPaths.log("debug live-tab rows=\(rows.count) failed=\(SearchPageModel.current?.liveFailure != nil) allLive=\(rows.allSatisfy(\.song.isLive))")
        case "lyrics-tab":
            // 検索して「歌詞」の絞り込みを開いたのと同じ。先頭の行の曲名・アーティスト・引用を記録に書く
            window.searchFor(arg)
            try? await Task.sleep(for: .milliseconds(500))
            SearchPageModel.current?.tab = "lyrics"
            for _ in 0..<80 where SearchPageModel.current?.lyricsLoading != false { try? await Task.sleep(for: .milliseconds(250)) }
            try? await Task.sleep(for: .milliseconds(300))
            let hits = SearchPageModel.current?.lyricsHits ?? []
            let top = hits.first.map { "\($0.song.title) / \($0.song.artistsText) / \($0.match.map(SearchPageView.quote) ?? "-")" } ?? "-"
            AppPaths.log("debug lyrics-tab rows=\(hits.count) matched=\(hits.filter { $0.match != nil }.count) failed=\(SearchPageModel.current?.lyricsFailure != nil) top=\(top)")
        case "lofi":
            // 検索の「すべてをブラウズ」の Lo-Fi のタイルを押したのと同じ
            let moods = (try? await AppServices.music.moods())?.value ?? []
            let genres = moods.first { $0.categories.contains { $0.params == LofiGenre.params } }
            AppPaths.log("debug lofi tile section=\(genres?.title ?? "-") first=\(genres?.categories.first?.title ?? "-")")
            nav.mood(LofiGenre.category)
        case "lofi-page":
            let page = (try? await AppServices.music.moodCategory(LofiGenre.params))?.value
            AppPaths.log("debug lofi-page shelves=" + (page?.shelves.map { "\($0.title):\($0.items.count)" }.joined(separator: " | ") ?? "failed"))
        case "lofi-play":
            // Lo-Fi のページの「ライブ配信」の棚の先頭のカードを押したのと同じ
            let page = (try? await AppServices.music.moodCategory(LofiGenre.params))?.value
            if let item = page?.shelves.first?.items.first { nav.openCard(item) }
            AppPaths.log("debug lofi-play route=\(nav.current.route)")
        case "live-state":
            let info = MPNowPlayingInfoCenter.default().nowPlayingInfo ?? [:]
            AppPaths.log("debug live-state isLive=\(player.isLive) title=\(player.current?.title ?? "nil") playing=\(player.isPlaying) loading=\(player.isLoading) " +
                "duration=\(player.duration) lyrics=\(String(describing: player.lyrics)) video=\(player.video != nil) queue=\(player.queue.count) " +
                "infoLive=\(info[MPNowPlayingInfoPropertyIsLiveStream] as? Bool ?? false) seekCommand=\(MPRemoteCommandCenter.shared().changePlaybackPositionCommand.isEnabled) " +
                "message=\(player.message ?? "-") " + player.engine.debugState)
        case "playlist-delete":
            // 名前の一致する自分のプレイリストを消す（確かめで作ったものの後片付け）
            let targets = AppServices.library.editable.filter { $0.title == arg }
            if targets.isEmpty { AppPaths.log("debug playlist delete none") }
            for p in targets {
                let id = p.playlistId.hasPrefix("VL") ? String(p.playlistId.dropFirst(2)) : p.playlistId
                let r = try? await AppServices.client.post("playlist/delete", body: .obj(["playlistId": .string(id)]))
                AppPaths.log("debug playlist delete ok=\(r?.isOk ?? false)")
            }
            AppServices.library.refresh()
        case "playlist-create":
            let r = try? await AppServices.music.createPlaylist(arg)
            AppPaths.log("debug playlist create ok=\(r?.isOk ?? false)")
        case "window-shot":
            // 見えている窓（シートも）を、それぞれの中身から絵にする（画面の収録の許可が要らない）。引数は保存先の頭（…-0.png, …-1.png）
            for (i, w) in NSApp.windows.filter({ $0.isVisible }).enumerated() {
                guard let view = w.contentView?.superview ?? w.contentView, let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { continue }
                view.cacheDisplay(in: view.bounds, to: rep)
                let path = "\(arg)-\(i).png"
                try? rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: path))
                AppPaths.log("debug window-shot \(path) \(Int(view.bounds.width))x\(Int(view.bounds.height)) sheet=\(w.isSheet)")
            }
        case "playlists":
            AppPaths.log("debug playlists " + AppServices.library.editable.map(\.title).joined(separator: " | "))
        case "connect-accept":
            // グループの端末が出した文字列（wave-pair:…）で加わる（「はじめる」に貼って「加わる」を押したのと同じ）
            AppServices.connect.accept(arg)
        case "connect-offer":
            // 「端末を追加」を押したのと同じ。出た文字列（wave-pair:…）は加える端末へ渡すため、データの場所の debug-offer.txt に書く（2分で無効）
            let c = AppServices.connect!
            c.startOffer()
            for _ in 0..<40 where c.pairingState.offerText == nil { try? await Task.sleep(for: .milliseconds(250)) }
            if let offer = c.pairingState.offerText { try? offer.write(to: AppPaths.file("debug-offer.txt"), atomically: true, encoding: .utf8) }
            AppPaths.log("debug connect offer ok=\(c.pairingState.offerText != nil)")
        case "connect-code": AppServices.connect.enterCode(arg)
        case "connect-confirm": AppServices.connect.confirmOnB()
        case "connect-cancel": AppServices.connect.cancelPairing()
        case "connect-play":
            // デバイスの一覧で、名前の一致する端末を選んだのと同じ
            if let m = AppServices.connect.members.first(where: { $0.label == arg }) { AppServices.connect.playOnDevice(m.deviceId) }
        case "connect-kind":
            // 「connect-kind <名前> <種類>」: グループの端末の種類を仮に替える（wave API の行の見え方を確かめる。戻すときは元の種類を入れる）
            let parts = arg.split(separator: " ").map(String.init)
            if parts.count >= 2, let m = AppServices.connect.members.first(where: { $0.label == parts.dropLast().joined(separator: " ") }) {
                AppServices.connect.debugSetKind(m.deviceId, parts.last!)
            }
        case "connect-state":
            let c = AppServices.connect!
            let p = c.pairingState
            AppPaths.log("debug connect relay=\(c.info.relay) household=\(c.info.inHousehold) pairing=\(p.kind) code=\(p.code ?? "") peer=\(p.peerName ?? "") offer=\(p.offerText != nil) text=\(p.text ?? "")")
            for m in c.members { AppPaths.log("debug connect member label=\(m.label) self=\(m.isSelf) online=\(m.online) active=\(m.active) pc=\(m.isPc) api=\(m.isApi) controller=\(m.isController)") }
            if let r = c.remote { AppPaths.log("debug connect remote device=\(r.deviceLabel) title=\(r.title ?? "") playing=\(r.playing) positionMs=\(r.positionMs) online=\(r.online)") }
        case "menubar": MenuBarController.shared.toggle()
        case "menubar-pos": MenuBarController.shared.debugLogPosition()
        case "menubar-pick": MenuBarState.shared.picking = true
        case "menubar-dblclick": MenuBarController.shared.debugDoubleClick()
        case "notify-plain":
            let content = UNMutableNotificationContent()
            content.title = "wave"
            content.body = L.t("通知の確かめ", "Notification test")
            do { try await UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "debug-plain", content: content, trigger: nil)) }
            catch { AppPaths.log("debug notify-plain error=\(error)") }
            try? await Task.sleep(for: .seconds(2))
            AppPaths.log("debug notify-plain delivered=\(await UNUserNotificationCenter.current().deliveredNotifications().count)")
        case "notify-test":
            // 最近の新作の先頭を、新しく見つけたときと同じ通知で出す
            let settings = await UNUserNotificationCenter.current().notificationSettings()
            AppPaths.log("debug notify status=\(settings.authorizationStatus.rawValue) recent=\(AppServices.releases.recent.count)")
            if let release = AppServices.releases.recent.first { await AppServices.releases.notify(release) }
            AppPaths.log("debug notify delivered=\(await UNUserNotificationCenter.current().deliveredNotifications().count)")
        default: await DebugCommon.run(command, arg)
        }
    }
}
#endif
#endif
