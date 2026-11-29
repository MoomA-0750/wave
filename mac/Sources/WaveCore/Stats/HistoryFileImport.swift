import Foundation

/// 置かれた・選ばれたファイルやフォルダ（ZIP・JSON・フォルダ）から、Google の視聴履歴と Spotify の再生履歴を探して聴取ログへ取り込む。
public enum HistoryFileImport {
    public struct Report: Sendable, Equatable {
        public var found = 0
        public var google = 0
        public var spotify = 0
        public init() {}
    }

    static func isHistoryName(_ name: String) -> Bool {
        name.lowercased().hasSuffix("watch-history.json") || SpotifyHistoryImport.isHistoryFile(name)
    }

    /// ZIP・フォルダ・JSON から、履歴らしい JSON の (名前, 中身を読む関数) を挙げる。
    static func candidates(_ urls: [URL]) -> [(name: String, read: () -> Data?)] {
        var result: [(String, () -> Data?)] = []
        let fm = FileManager.default
        for url in urls {
            var isDir: ObjCBool = false
            guard fm.fileExists(atPath: url.path, isDirectory: &isDir) else { continue }
            if isDir.boolValue {
                let walker = fm.enumerator(at: url, includingPropertiesForKeys: nil)
                while let file = walker?.nextObject() as? URL {
                    if file.pathExtension.lowercased() == "json" && isHistoryName(file.path) { result.append((file.path, { try? Data(contentsOf: file) })) }
                }
            } else if url.pathExtension.lowercased() == "zip" {
                guard let zip = ZipReader(url: url) else { continue }
                for entry in zip.entries where isHistoryName(entry.name) { result.append((entry.name, { zip.read(entry) })) }
            } else if url.pathExtension.lowercased() == "json" {
                result.append((url.path, { try? Data(contentsOf: url) }))
            }
        }
        return result
    }

    public static func importFiles(_ urls: [URL], into log: ListenLog) -> Report {
        var report = Report()
        for (name, read) in candidates(urls) {
            if name.lowercased().hasSuffix("watch-history.json") {
                guard let data = read() else { continue }
                report.found += 1
                report.google += log.importEntries(TakeoutImport.parse(data).entries)
            } else if SpotifyHistoryImport.isHistoryFile(name) {
                guard let data = read() else { continue }
                report.found += 1
                report.spotify += log.importSpotify(SpotifyHistoryImport.parse(data).entries)
            }
        }
        return report
    }
}
