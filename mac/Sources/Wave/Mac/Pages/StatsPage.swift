#if os(macOS)
import SwiftUI
import WaveCore

/// 統計・再生履歴のページ（ADR-0018。旧「再生履歴」の画面はここに統合した）。
struct StatsPageView: View {
    @State private var model = StatsModel()

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Kasane.Space.s2) {
                Text(L.t("統計", "Stats")).font(.system(size: 48, weight: .bold)) // apple-ui-allow: 見出し・歌詞の大きさ（Windows 版と揃える）
                    .padding(.bottom, Kasane.Space.s2)
                StatsBody(model: model)
            }
            .padding(EdgeInsets(top: Kasane.Space.s8, leading: Kasane.Space.s6, bottom: Kasane.Space.s8, trailing: Kasane.Space.s6))
        }
        .onReceive(NotificationCenter.default.publisher(for: ConnectWorker.statsRemoteChanged)) { _ in model.remoteChanged() }
        .task {
            model.rebuild()
            // 開いたときにも YouTube Music の履歴を取り込む（裏でも数時間おきに取り込んでいる）
            if await model.importHistory() > 0 { model.rebuild() }
        }
    }
}
#endif
