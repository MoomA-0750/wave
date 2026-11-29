import Foundation

/// 中継（ai-bridge の /v1/run）へ送る頼み（Android の AiAgentSpec・Windows の Wave.Core.Ai.AiAgentSpec と同じ）。
/// システムプロンプトと道具の定義は ai/agent.json（Android・Windows と同じファイル。bundle.sh・ios-bundle.sh がアプリに入れる）。
/// 中継はアプリのことを知らないので、今の曲・歌詞・それまでのやりとりは頼みの文に入れる。
public struct AiAgentSpec: Sendable {
    public let system: String
    public let tools: [JSON]
    public let maxLyricsChars: Int

    public init(json: JSON) throws {
        guard let system = json["system"]?.str, let tools = json["tools"]?.arr else { throw URLError(.cannotParseResponse) }
        self.system = system
        self.tools = tools
        maxLyricsChars = json["max_lyrics_chars"]?.int ?? 20_000
    }

    /// /v1/run の本文。history は (role, content) で、role は "user" か "assistant"。
    public func body(task: String, history: [(String, String)], song: Song?, lyrics: String?) -> JSON {
        .object(JSONObject([("system", .string(system)), ("prompt", .string(prompt(task: task, history: history, song: song, lyrics: lyrics))),
                            ("tools", .array(tools))]))
    }

    /// 曲名・歌詞・会話の中の < > を全角にして、閉じタグを偽装して指示を紛れ込ませられないようにする。
    public static func fence(_ text: String) -> String {
        text.replacingOccurrences(of: "<", with: "＜").replacingOccurrences(of: ">", with: "＞")
    }

    public func prompt(task: String, history: [(String, String)], song: Song?, lyrics: String?) -> String {
        var out = ""
        if let song {
            out += "<now_playing>\n題名: \(Self.fence(song.title))\nアーティスト: \(Self.fence(song.artistsText))\nアルバム: \(Self.fence(song.album?.title ?? ""))\nvideo_id: \(song.videoId)\n</now_playing>\n\n"
        }
        if let lyrics, !lyrics.isEmpty { out += "<lyrics>\n\(Self.fence(String(lyrics.prefix(maxLyricsChars))))\n</lyrics>\n\n" }
        if !history.isEmpty {
            out += "<conversation>\n"
            for (role, content) in history { out += (role == "user" ? "利用者: " : "アシスタント: ") + Self.fence(content) + "\n" }
            out += "</conversation>\n\n"
        }
        return out + task
    }
}
