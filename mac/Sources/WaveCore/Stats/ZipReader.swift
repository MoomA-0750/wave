import Compression
import Foundation

/// ZIP を読む最小の部品（Takeout・Spotify の書き出しから JSON を取り出すだけ。iPhone には unzip の命令が無いので自前）。
/// 保存（無圧縮）と deflate だけ。ZIP64 や暗号化は対象外（読めない項目は飛ばす）。
public struct ZipReader {
    public struct Entry: Sendable {
        public var name: String
        var method: UInt16
        var compressedSize: Int
        var size: Int
        var localOffset: Int
    }

    private let data: Data
    public let entries: [Entry]

    public init?(url: URL) {
        guard let data = try? Data(contentsOf: url, options: .mappedIfSafe) else { return nil }
        self.init(data: data)
    }

    public init?(data: Data) {
        self.data = data
        func u16(_ o: Int) -> Int { Int(data[data.startIndex + o]) | Int(data[data.startIndex + o + 1]) << 8 }
        func u32(_ o: Int) -> Int { u16(o) | u16(o + 2) << 16 }
        // 末尾から終わりの記録（PK 05 06）を探す
        guard data.count >= 22 else { return nil }
        var eocd = -1
        var i = data.count - 22
        let lowest = max(0, data.count - 22 - 65_535)
        while i >= lowest {
            if u32(i) == 0x0605_4b50 {
                eocd = i
                break
            }
            i -= 1
        }
        guard eocd >= 0 else { return nil }
        let count = u16(eocd + 10)
        var offset = u32(eocd + 16)
        var list: [Entry] = []
        for _ in 0..<count {
            guard offset + 46 <= data.count, u32(offset) == 0x0201_4b50 else { break }
            let method = UInt16(u16(offset + 10))
            let csize = u32(offset + 20)
            let size = u32(offset + 24)
            let nameLen = u16(offset + 28)
            let extraLen = u16(offset + 30)
            let commentLen = u16(offset + 32)
            let local = u32(offset + 42)
            guard offset + 46 + nameLen <= data.count else { break }
            let nameData = data.subdata(in: (data.startIndex + offset + 46)..<(data.startIndex + offset + 46 + nameLen))
            let name = String(data: nameData, encoding: .utf8) ?? String(decoding: nameData, as: UTF8.self)
            if csize != 0xFFFF_FFFF, size != 0xFFFF_FFFF, local != 0xFFFF_FFFF, !name.hasSuffix("/") {
                list.append(Entry(name: name, method: method, compressedSize: csize, size: size, localOffset: local))
            }
            offset += 46 + nameLen + extraLen + commentLen
        }
        entries = list
    }

    /// 項目の中身。読めなければ nil。
    public func read(_ entry: Entry) -> Data? {
        func u16(_ o: Int) -> Int { Int(data[data.startIndex + o]) | Int(data[data.startIndex + o + 1]) << 8 }
        let o = entry.localOffset
        guard o + 30 <= data.count, u16(o) == 0x4b50, u16(o + 2) == 0x0403 else { return nil }
        let start = o + 30 + u16(o + 26) + u16(o + 28)
        guard start + entry.compressedSize <= data.count else { return nil }
        let raw = data.subdata(in: (data.startIndex + start)..<(data.startIndex + start + entry.compressedSize))
        switch entry.method {
        case 0: return raw
        case 8:
            guard entry.size > 0 else { return Data() }
            var out = Data(count: entry.size)
            let written = out.withUnsafeMutableBytes { dst in
                raw.withUnsafeBytes { src in
                    compression_decode_buffer(dst.bindMemory(to: UInt8.self).baseAddress!, entry.size, src.bindMemory(to: UInt8.self).baseAddress!, raw.count, nil, COMPRESSION_ZLIB)
                }
            }
            return written == entry.size ? out : nil
        default: return nil
        }
    }
}
