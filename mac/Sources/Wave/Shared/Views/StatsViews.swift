import SwiftUI
import UniformTypeIdentifiers
import WaveCore

/// 統計・再生履歴の中身（Mac・iPhone で同じ。ページの外枠だけ OS ごとに違う）。
/// 上に期間・回数・時間・連続日数・よく聴く曲とアーティスト・端末別、下に同じ期間の聴いた順の履歴。
struct StatsBody: View {
    var model: StatsModel
    @State private var showImport = false
    @State private var matching: ListenEntry?

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            controls
            if model.recorded == 0 {
                Text(AppServices.settings.recordListens
                    ? L.t("まだ記録がありません。曲を30秒（短い曲は半分）聴くと、ここに数えられます。", "Nothing recorded yet. A song counts once you've listened to 30 seconds (half for short ones).")
                    : L.t("聴いた記録は切ってあります（設定）。", "Listening history is turned off (Settings)."))
                    .foregroundStyle(.secondary).padding(.vertical, Kasane.Space.s3)
            } else if let s = model.summary {
                tiles(s)
                if let from = s.longestStart, let to = s.longestEnd {
                    Text(L.t("最長の連続は \(from.text) 〜 \(to.text)（期間にかかわらず全記録から数えた日数。この間は毎日 1 曲以上）",
                             "Longest streak: \(from.text) to \(to.text) (counted over all records, regardless of the period above)"))
                        .foregroundStyle(.secondary).padding(.bottom, Kasane.Space.s3)
                }
                sectionTitle(L.t("よく聴く曲", "Top songs"))
                ForEach(model.topRows) { row in songRow(row, list: model.topRows) }
                sectionTitle(L.t("よく聴くアーティスト", "Top artists"))
                ForEach(model.artists) { artist in artistRow(artist) }
                if !model.devices.isEmpty {
                    sectionTitle(L.t("端末別", "By device"))
                    ForEach(model.devices) { device in
                        StatsInfoRow(number: device.rank, name: device.name, detail: device.detail, url: nil, symbol: "iphone", menu: nil, onTap: nil)
                    }
                }
                if !model.groups.isEmpty { sectionTitle(L.t("再生履歴", "History")) }
                ForEach(model.groups) { group in
                    Text(group.title).font(.headline).padding(.top, Kasane.Space.s3).padding(.bottom, Kasane.Space.s1)
                    ForEach(group.rows) { row in songRow(row, list: model.historyRows) }
                }
                if model.hasMore {
                    // 一番下の近くまで来たら続きを足す（ボタンは予備）。足したあとも見えていれば、また足す
                    Color.clear.frame(height: 1).id(model.groups.reduce(0) { $0 + $1.rows.count }).onAppear { model.loadMore() }
                    Button(L.t("もっと見る", "Show more")) { model.loadMore() }.padding(.top, Kasane.Space.s3)
                }
            }
        }
        .sheet(isPresented: $showImport, onDismiss: { model.rebuild() }) { StatsImportSheet(model: model) }
        .sheet(item: $matching) { entry in StatsMatchSheet(model: model, entry: entry) }
    }

    private var controls: some View {
        VStack(alignment: .leading, spacing: Kasane.Space.s2) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: Kasane.Space.s2) {
                    ForEach(StatsModel.Mode.allCases, id: \.self) { m in
                        Button(m.title) { model.mode = m }
                            .buttonStyle(.bordered).buttonBorderShape(.capsule).tint(model.mode == m ? .accentColor : .primary)
                    }
                }
            }
            if model.mode == .custom {
                HStack(spacing: Kasane.Space.s2) {
                    DatePicker(L.t("開始日", "From"), selection: Binding(get: { model.customFrom }, set: { model.setFrom($0) }), displayedComponents: .date)
                        .labelsHidden()
                    Text(L.t("から", "to")).foregroundStyle(.secondary)
                    DatePicker(L.t("終了日", "To"), selection: Binding(get: { model.customTo }, set: { model.setTo($0) }), displayedComponents: .date)
                        .labelsHidden()
                    Text(L.t("まで（この日を含む）", "(inclusive)")).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            HStack(spacing: Kasane.Space.s3) {
                Button(L.t("履歴を取り込む（Google・Spotify）", "Import history (Google, Spotify)")) { showImport = true }
                if model.pendingArt > 0 || model.importing { ProgressView().controlSize(.small) }
            }
        }
        .padding(.bottom, Kasane.Space.s3)
    }

    private func tiles(_ s: StatsSummary) -> some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 130), alignment: .topLeading)], alignment: .leading, spacing: Kasane.Space.s4) {
            tile("\(s.plays)", L.t("回聴いた", "plays"))
            tile(StatsModel.duration(s.seconds), L.t("聴いた時間", "listening time"))
            tile("\(s.distinctSongs)", L.t("曲", "songs"))
            tile("\(s.currentStreak) / \(s.longestStreak)", L.t("連続日数（今 / 最長）", "streak days (now / best)"))
        }
        .padding(.vertical, Kasane.Space.s3)
    }

    private func tile(_ value: String, _ label: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(value).font(.title.bold()).lineLimit(1).minimumScaleFactor(0.6)
            Text(label).font(.caption).foregroundStyle(.secondary)
        }
    }

    private func sectionTitle(_ title: String) -> some View {
        Text(title).font(.title3.weight(.semibold)).padding(.top, Kasane.Space.s5).padding(.bottom, Kasane.Space.s1)
    }

    private func songRow(_ row: StatsRow, list: [StatsRow]) -> some View {
        StatsSongRow(model: model, row: row, onPlay: { model.playFrom(list, clicked: row) }, onMatch: { matching = $0 })
    }

    private func artistRow(_ a: StatsArtist) -> some View {
        let _ = model.artVersion
        return StatsInfoRow(number: a.rank, name: a.name, detail: a.detail, url: Ui.small(AppServices.listenArt.quick(a.entry).song.thumbnailUrl), symbol: "person.fill",
                            round: true, menu: AnyView(StatsArtistMenu(model: model, name: a.name)), onTap: { model.playArtist(a.name) })
    }
}

extension ListenEntry: Identifiable {}

/// 曲の行（アルバム等の曲一覧と同じ行）。押すと、その行から画面の順で再生する。
struct StatsSongRow: View {
    var model: StatsModel
    var row: StatsRow
    var onPlay: () -> Void
    var onMatch: (ListenEntry) -> Void

    var body: some View {
        let song = model.song(for: row)
        let unmatched = song.videoId.hasPrefix("spotify:")
        let menu = AnyView(StatsRowMenu(entry: row.entry, unmatched: unmatched, onMatch: onMatch))
        #if os(macOS)
            // Mac の一覧は二度押しで再生だが、統計は Windows と同じく一度押して再生する
            TrackRowView(row: TrackRow(number: row.number, song: song), onPlay: onPlay, onSelect: { if !unmatched { onPlay() } }, note: row.note, extraMenu: menu, showSongMenu: !unmatched)
        #else
            SongRow(song: song, number: nil, onPlay: { if !unmatched { onPlay() } }, note: row.note, extraMenu: menu, showSongMenu: !unmatched)
        #endif
    }
}

/// 行のメニューの末尾。見つからなかった曲（Spotify の取り込みで対応が無いもの）は対応づけとリンクのコピーだけ。
struct StatsRowMenu: View {
    var entry: ListenEntry
    var unmatched: Bool
    var onMatch: (ListenEntry) -> Void

    var body: some View {
        Button(unmatched ? L.t("YouTube Music の曲に対応づける…", "Match to a YouTube Music song…") : L.t("別の YouTube Music の曲に対応づける…", "Match to another YouTube Music song…"),
               systemImage: "arrow.triangle.2.circlepath") { onMatch(entry) }
        if entry.source == ListenStats.sourceSpotifyImport {
            Button(L.t("Spotify のリンクをコピー", "Copy Spotify link"), systemImage: "link") { StatsModel.copy(StatsModel.spotifyLink(entry)) }
        }
    }
}

struct StatsArtistMenu: View {
    var model: StatsModel
    var name: String

    var body: some View {
        Button(L.t("再生", "Play"), systemImage: "play.fill") { model.playArtist(name) }
        Button(L.t("シャッフル再生", "Shuffle play"), systemImage: "shuffle") { model.playArtist(name, shuffle: true) }
        Button(L.t("アーティストのページを開く", "Open artist page"), systemImage: "person") { model.openArtist(name) }
    }
}

/// アーティスト・端末別の行（曲の行と同じ寸法。画像が無いものは記号）。
struct StatsInfoRow: View {
    var number: Int
    var name: String
    var detail: String
    var url: URL?
    var symbol: String
    var round = false
    var menu: AnyView?
    var onTap: (() -> Void)?

    #if os(macOS)
        private let cover: CGFloat = 40
        private let height: CGFloat = 56
    #else
        private let cover: CGFloat = 48
        private let height: CGFloat = 60
    #endif

    var body: some View {
        HStack(spacing: Kasane.Space.s3) {
            Text("\(number)").foregroundStyle(.secondary).monospacedDigit().frame(width: 32, alignment: .trailing)
            ZStack {
                if url != nil || menu != nil {
                    Cover(url: url, size: cover, round: round)
                } else {
                    RoundedRectangle(cornerRadius: Kasane.Radius.sm, style: Kasane.cornerStyle).fill(Color.primary.opacity(0.08))
                }
                if url == nil { Image(systemName: symbol).foregroundStyle(.secondary) }
            }
            .frame(width: cover, height: cover)
            VStack(alignment: .leading, spacing: 2) {
                Text(name).lineLimit(1)
                Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer(minLength: 0)
            if let menu {
                Menu { menu } label: { Image(systemName: "ellipsis").frame(width: 32, height: 44).contentShape(Rectangle()) }
                    .foregroundStyle(.secondary)
                    #if os(macOS)
                        .menuStyle(.borderlessButton).menuIndicator(.hidden)
                    #endif
            }
        }
        .padding(.horizontal, Kasane.Space.s3)
        .frame(height: height)
        .contentShape(Rectangle())
        .onTapGesture { onTap?() }
        .contextMenu { if let menu { menu } }
    }
}

/// 履歴の取り込みの案内（Google Takeout の手順とリンク、ZIP・JSON・フォルダを置く場所、ファイルを選ぶボタン）。
struct StatsImportSheet: View {
    var model: StatsModel
    @State private var result = ""
    @State private var picking = false
    @State private var targeted = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: Kasane.Space.s3) {
            Text(L.t("履歴を取り込む", "Import listening history")).font(.title2.bold())
            Text(L.t("Google（YouTube Music の履歴）", "Google (YouTube Music history)")).font(.headline)
            Text(L.t("Google のデータのダウンロード（Takeout）で「YouTube と YouTube Music」の「履歴」だけを選び、形式を「JSON」にして書き出します。届いた ZIP をそのまま置けます。",
                     "In Google Takeout, pick only the “History” of “YouTube and YouTube Music”, set the format to JSON and export. Drop the ZIP as is."))
                .foregroundStyle(.secondary)
            Link("takeout.google.com", destination: URL(string: "https://takeout.google.com/")!)
            ZStack {
                RoundedRectangle(cornerRadius: Kasane.Radius.base, style: Kasane.cornerStyle).fill(Color.primary.opacity(targeted ? 0.14 : 0.07))
                RoundedRectangle(cornerRadius: Kasane.Radius.base, style: Kasane.cornerStyle).strokeBorder(Color.secondary, lineWidth: 2)
                Text(L.t("ここに ZIP・JSON・フォルダをドラッグして置く", "Drag a ZIP, JSON or folder here")).multilineTextAlignment(.center).padding()
            }
            .frame(minHeight: 110)
            .dropDestination(for: URL.self) { urls, _ in
                run(urls)
                return true
            } isTargeted: { targeted = $0 }
            Button(L.t("ファイルを選ぶ…", "Choose files…")) { picking = true }
            if !result.isEmpty { Text(result).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            HStack {
                Spacer()
                if model.importing { ProgressView().controlSize(.small) }
                Button(L.t("閉じる", "Close")) { dismiss() }.keyboardShortcut(.cancelAction)
            }
        }
        .padding(Kasane.Space.s5)
        #if os(macOS)
            .frame(width: 500)
        #endif
        .fileImporter(isPresented: $picking, allowedContentTypes: [.zip, .json, .folder], allowsMultipleSelection: true) { picked in
            if case .success(let urls) = picked { run(urls) }
        }
    }

    private func run(_ urls: [URL]) {
        Task { result = await model.importFiles(urls) }
    }
}

/// YouTube Music で曲を探して選び、この曲名・アーティストの対応として覚える。
struct StatsMatchSheet: View {
    var model: StatsModel
    var entry: ListenEntry
    @State private var query = ""
    @State private var found: [Song] = []
    @State private var note = ""
    @State private var selected: Song?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: Kasane.Space.s3) {
            Text(L.t("YouTube Music の曲に対応づける", "Match to a YouTube Music song")).font(.title2.bold())
            Text("\(entry.title) • \(entry.artist)").foregroundStyle(.secondary)
            HStack {
                // 変換の確定の Enter では送られない（onSubmit は確定後だけ）
                TextField(L.t("曲名・アーティスト", "Song, artist"), text: $query).onSubmit { Task { await search() } }
                Button(L.t("探す", "Search")) { Task { await search() } }
            }
            List(found, id: \.videoId, selection: Binding(get: { selected?.videoId }, set: { id in selected = found.first { $0.videoId == id } })) { song in
                HStack(spacing: Kasane.Space.s3) {
                    Cover(url: Ui.small(song.thumbnailUrl), size: 40)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(song.title).lineLimit(1)
                        Text(song.subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
                .tag(song.videoId)
            }
            .frame(minHeight: 260)
            if !note.isEmpty { Text(note).foregroundStyle(.secondary) }
            HStack {
                Spacer()
                Button(L.t("閉じる", "Close")) { dismiss() }.keyboardShortcut(.cancelAction)
                Button(L.t("対応づける", "Match")) {
                    if let selected { model.match(entry, to: selected) }
                    dismiss()
                }
                .buttonStyle(.borderedProminent).disabled(selected == nil)
            }
        }
        .padding(Kasane.Space.s5)
        #if os(macOS)
            .frame(width: 520, height: 520)
        #endif
        .task {
            query = "\(entry.title) \(entry.artist)"
            await search()
        }
    }

    private func search() async {
        let q = query.trimmingCharacters(in: .whitespaces)
        guard !q.isEmpty else { return }
        note = L.t("探しています…", "Searching…")
        let result = try? await AppServices.music.searchSongs(q)
        found = result?.value?.songs ?? []
        selected = nil
        note = result?.isOk == true ? (found.isEmpty ? L.t("見つかりませんでした。言葉を変えて探してください", "Nothing found. Try different words") : "") : L.t("検索できませんでした", "Search failed")
    }
}
