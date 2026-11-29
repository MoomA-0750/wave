import Foundation

/// 統計の行に出すアートワークと、再生できる曲の解決の記憶。聴取ログには画像が入っていない（Spotify の取り込みは曲名とアーティストだけ）ので、
/// 画面に出す行だけを YouTube Music で検索して見つけ、結果を listen-art.json に覚える（同じ曲は二度検索しない）。検索は画面側が行い、結果をここへ入れる。
public final class ListenArtworkCache: @unchecked Sendable {
    public struct Cached: Codable, Hashable, Sendable {
        public var videoId: String?
        public var album: String?
        public var albumId: String?
        public var thumb: String?
        public var duration: Int?
        public init(videoId: String? = nil, album: String? = nil, albumId: String? = nil, thumb: String? = nil, duration: Int? = nil) {
            self.videoId = videoId
            self.album = album
            self.albumId = albumId
            self.thumb = thumb
            self.duration = duration
        }
    }

    private let lock = NSLock()
    private let fileURL: URL
    private var cache: [String: Cached]
    private var dirty = false

    public init(fileURL: URL) {
        self.fileURL = fileURL
        cache = (try? JSONDecoder().decode([String: Cached].self, from: Data(contentsOf: fileURL))) ?? [:]
    }

    public static func key(title: String, artist: String) -> String {
        title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() + "\u{1}" + artist.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    /// 再生できる曲の ID か（Spotify の取り込みの仮の ID・RSS は違う）。
    public static func isReal(_ videoId: String) -> Bool { !videoId.hasPrefix("spotify:") && !videoId.hasPrefix("ext:") }

    public func cached(for e: ListenEntry) -> Cached? { lock.withLock { cache[Self.key(title: e.title, artist: e.artist)] } }

    /// 検索せずに、今わかっている範囲で作った曲。覚えてあればアートワーク付き（known）、無ければ記録の中身だけ。
    public func quick(_ e: ListenEntry) -> (song: Song, known: Bool) {
        let hit = cached(for: e)
        return (Self.build(e, hit ?? Cached()), hit != nil)
    }

    public static func build(_ e: ListenEntry, _ hit: Cached) -> Song {
        let album = e.album ?? hit.album
        return Song(videoId: hit.videoId ?? e.videoId, title: e.title, artists: [ArtistRef(name: e.artist, browseId: nil)],
                    album: (album?.isEmpty == false) ? AlbumRef(title: album!, browseId: hit.albumId) : nil,
                    durationSeconds: e.durationSeconds ?? hit.duration,
                    thumbnailUrl: hit.thumb ?? (isReal(e.videoId) ? "https://i.ytimg.com/vi/\(e.videoId)/hqdefault.jpg" : nil))
    }

    /// 検索の結果を覚える（nil なら見つからなかったことを覚える）。通信の失敗は呼ばない。
    public func remember(_ e: ListenEntry, found song: Song?) {
        let value = song.map { Cached(videoId: $0.videoId, album: $0.album?.title, albumId: $0.album?.browseId, thumb: $0.thumbnailUrl, duration: $0.durationSeconds) } ?? Cached()
        lock.withLock {
            cache[Self.key(title: e.title, artist: e.artist)] = value
            dirty = true
        }
    }

    /// 本人が選んだ対応づけ（この曲名・アーティストは、この YouTube Music の曲）を覚える。検索の結果より優先する。
    public func setMatch(_ e: ListenEntry, song: Song) {
        remember(e, found: song)
        save()
    }

    /// 覚えた結果をファイルに書く（画面の行を解決し終えたあとに呼ぶ）。
    public func save() {
        let snapshot: [String: Cached]? = lock.withLock {
            guard dirty else { return nil }
            dirty = false
            return cache
        }
        guard let snapshot, let data = try? JSONEncoder().encode(snapshot) else { return }
        try? data.write(to: fileURL, options: .atomic)
    }

    /// 検索の結果から、この記録の曲を選ぶ（同じ曲の ID → 同じ曲名で同じアーティスト → 同じ曲名）。
    public static func pick(_ songs: [Song], for e: ListenEntry) -> Song? {
        let title = e.title.trimmingCharacters(in: .whitespacesAndNewlines)
        let first = e.artist.split(separator: ",").first.map { $0.trimmingCharacters(in: .whitespaces) } ?? e.artist
        func sameTitle(_ s: Song) -> Bool { s.title.trimmingCharacters(in: .whitespacesAndNewlines).caseInsensitiveCompare(title) == .orderedSame }
        return songs.first { isReal(e.videoId) && $0.videoId == e.videoId }
            ?? songs.first { sameTitle($0) && $0.artistsText.range(of: first, options: .caseInsensitive) != nil }
            ?? songs.first { sameTitle($0) }
    }
}
