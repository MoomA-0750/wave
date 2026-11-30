#if os(iOS)
import SwiftUI
import WaveCore

/// 統計・再生履歴のページ（ADR-0018。旧「再生履歴」の画面はここに統合した）。
struct StatsView: View {
    @State private var model = StatsModel()

    var body: some View {
        ScrollView {
            StatsBody(model: model).padding(.horizontal, Kasane.Space.s4).padding(.bottom, Kasane.Space.s6)
        }
        .navigationTitle(L.t("統計・再生履歴", "Stats & history"))
        .onReceive(NotificationCenter.default.publisher(for: ConnectWorker.statsRemoteChanged)) { _ in model.remoteChanged() }
        .task {
            model.rebuild()
            if await model.importHistory() > 0 { model.rebuild() }
        }
    }
}
#endif
