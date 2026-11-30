# Spotify 移行: 書き込む対象の選択と、突き合わせ結果の交換形式（設計メモ）

状態: 設計（実装前、change-reviewer のレビュー待ち）。対象は Windows の `Wave.Core/Transfer/`（Core）と `Wave.App`（画面）。

## 1. 今の `spotify-transfer.json`（`TransferSession`、Version 1）

保存の正本。作業の全部（読んだもの・選び・突き合わせ・進み具合）を 1 ファイルに持つ。主な項目:

| 項目 | 中身 |
|---|---|
| `Source` / `SourceName` / `CreatedAtMs` | 読んだ元（export=ZIP・api）と日時 |
| `Items[]`（`TransferItem`） | 突き合わせる 1 件（曲・アルバム・アーティスト）。`Key`（折りたたんだ名前で作る鍵）、`Title`・`Artists`・`Album`・`DurationMs`・`Isrc`、`Status`（Pending/Matched/Review/NotFound）、`Candidates[]`（`Id`・`Title`・`Subtitle`・`Score`・`Sure`…）、`ChosenId`、`Excluded`、`Manual`、`AiTried`・`AiPicked`・`AiNote` |
| `Playlists[]` | 名前・`TrackKeys`・`Include`・`CreatedPlaylistId`・`Missing` |
| `LikedKeys` / `AlbumKeys` / `ArtistKeys` | 高評価・保存アルバム・フォロー中アーティストの鍵 |
| `Include*` | 種類ごとの「移す」 |
| `Done{}` | 書き込みの操作の鍵（`playlist:N`・`like:<videoId>`・`album:<browseId>`・`artist:<browseId>`）→ Written/Already/Failed |

足りないもの: 突き合わせた日時、出どころの明示（Status・Manual・AiPicked の組から導ける）、書き込みの日時と、区分・曲ごとの結果。Spotify 側の URI は持っていない（鍵は名前から作る）。

## 2. 出どころ（Origin）

`TransferItem` から導く（保存はしない。`TransferOrigin.Of(item)`）。上から最初に当たるもの:

| 出どころ | 条件 | 画面の呼び名 |
|---|---|---|
| `excluded` | `Excluded` | 外したもの（書かない。個別の外し） |
| `manual` | `Manual` | 手で選んだもの |
| `claude` | `AiPicked`（Status が Matched でも Review でも） | Claude で確認したもの |
| `auto` | Status = Matched | 一致（自動） |
| `review` | Status = Review | 要確認（自動で一番近いものを仮に選んである） |
| `none` | 移す先が無い（NotFound・Pending・候補なし） | 書けない |

## 3. 書き込む対象の選択

- セッションに `WriteOrigins`（書き込む出どころの集合）を足す。**既定は auto・claude・manual（要確認は既定で外す）**。今まで要確認も自動で選んだ候補のまま書いていたのを、本人が区分で入れて初めて書く形に変える（戻せる仮決定。理由: 要確認は別の版が 1 位にいる等で誤一致が多い）。
- 個別の外しは既存の `Excluded`（見直しの一覧の「外す」）をそのまま使う。区分のチェックが入っていても `Excluded` の項目は書かない。
- `TransferPlan.Of(session)` が `WriteOrigins` と `Excluded` を見て、書くものだけを並べる（プレイリストの曲も、出どころが選ばれていない曲は入れない）。`Of` に区分の集計（`Breakdown`: 出どころ × 種類［プレイリスト曲・高評価・アルバム・アーティスト］の件数）を持たせる。
- 書き込み前の確認画面（ContentDialog）に、区分ごとのチェックボックス（件数付き）と、区分 × 種類の件数表を出す。チェックを変えると件数が更新される。**「書き込む」ボタンは本人が押す。コード側は画面の確認を飛ばして書かない**（開発用 `DebugConfirm` は確認画面を出すだけ。`skipConfirm` は残すが、本人が使う経路では呼ばない）。
- 書き込み結果は区分ごとに記録する（§5 の `WriteLog`）。完了画面は区分ごとに「書いた・前からあった（重複でスキップ）・失敗」を出す。

## 4. 交換形式 `wave-transfer-matches`（版 1）

他のアプリでも読めるよう、`TransferSession` の内部形（C# の列挙・内部鍵）に依らない JSON を別に定める。1 ファイル（UTF-8、拡張子 `.json`）。保存の正本（spotify-transfer.json）は今のまま、**エクスポート・インポートで変換する**。SQLite でなく JSON にする理由: 1 ファイルで人にも機械にも読め、7933 件・候補 5 件ずつで数 MB に収まり、5 つの実装（C#・Swift・Kotlin・Rust・外のアプリ）が標準で読める。

```json
{
  "format": "wave-transfer-matches",
  "version": 1,
  "exportedAt": "2026-11-30T12:00:00Z",
  "generator": "wave-windows",
  "source": { "service": "spotify", "via": "export|api", "name": "my_spotify_data.zip", "readAt": "…ISO8601" },
  "target": { "service": "youtube-music" },
  "items": [
    {
      "key": "t:…",
      "kind": "track|album|artist",
      "source": { "title": "", "artists": [""], "album": "", "durationMs": 0, "isrc": "" },
      "status": "matched|review|notfound|pending",
      "origin": "auto|claude|manual|review|none",
      "excluded": false,
      "target": { "idType": "videoId|browseId|channelId", "id": "", "title": "", "subtitle": "", "score": 0.0, "sure": true, "durationSeconds": 0 },
      "candidates": [ { "idType": "", "id": "", "title": "", "subtitle": "", "score": 0.0, "sure": true } ],
      "evidence": { "score": 0.0, "sure": true, "note": "Claude の理由（あれば）" },
      "matchedAt": "ISO8601",
      "writes": [ { "purpose": "playlist|like|album|artist", "playlist": "名前（purpose=playlist のとき）", "outcome": "written|already|failed", "at": "ISO8601" } ]
    }
  ],
  "collections": {
    "playlists": [ { "name": "", "trackKeys": [""], "readable": true, "include": true, "createdPlaylistId": "" } ],
    "likedKeys": [""], "albumKeys": [""], "artistKeys": [""]
  }
}
```

規則:
- `version` は整数。項目を足すだけなら上げない（読む側は知らない項目を無視する）。意味が変わる・消すときに上げる。読む側は自分の知らない大きい版を拒む。
- ID の型は `kind` で決まる: track=videoId、album=browseId（MPREb_…）、artist=channelId（UC…）。`idType` で明示する。
- 時刻は ISO 8601 UTC。無い項目は省く（null を書かない）。
- Spotify 側の URI は wave が持っていないので書かない。同定は `key`（名前から作った鍵。仕様は `TransferSession.TrackKey` 等）と `source` の中身で行う。URI を持つ読み込み（Web API）になったら `source.uri` を足す（版は上げない）。
- 個人情報: Extended Streaming History の `ip_addr` 等は入れない（そもそも持っていない）。曲名・アーティスト名は入る（本人のライブラリなので）。リポジトリにはエクスポートを置かない。

### `TransferSession` との対応

| 交換形式 | `TransferSession`／`TransferItem` |
|---|---|
| `items[].key`・`kind`・`source.*` | `Key`・`Kind`・`Title`/`Artists`/`Album`/`DurationMs`/`Isrc` |
| `status` | `Status`（小文字） |
| `origin` | `TransferOrigin.Of(item)`（§2。書き出しのときだけ導く） |
| `excluded` | `Excluded` |
| `target` | `Chosen`（`ChosenId` が指す候補）。`Excluded` でも選びは残して書く |
| `candidates[]` | `Candidates[]`（`Kind` 文字列は捨て、`idType` は `kind` から導く） |
| `evidence.note` | `AiNote`（`score`・`sure` は `target` の候補から） |
| `matchedAt` | 新設 `TransferItem.MatchedAtMs`（`SetCandidates`・`Choose` で更新） |
| `writes[]` | 新設 `TransferSession.WriteLog`（§5）から、その項目の対象 ID に当たる行 |
| `collections.*` | `Playlists`・`LikedKeys`・`AlbumKeys`・`ArtistKeys`（`CreatedPlaylistId` は書き込み済みの印） |
| `source`（トップ） | `Source`・`SourceName`・`CreatedAtMs` |
| （書き出さない） | `Stage`・`Include*`・`Problems`・`Done`（`writes` に分解して出す）・`AiTried`・`WriteOrigins` |

### 読み込み（インポート）

- セッションが無ければ、交換形式から新しいセッションを作る（`Items`・`Playlists`・`*Keys`・`Candidates`・`ChosenId`・`Manual`・`AiPicked`・`Excluded`・`MatchedAtMs`。`Stage` は Review）。`origin=manual` → `Manual=true`、`claude` → `AiPicked=true`。
- セッションがあれば、`key` が同じ項目へ**突き合わせ結果だけを足す**: 既定は、Pending・NotFound・Review で `Manual` でない項目だけ上書きし、手で選んだもの・外したものは残す。
- `writes[]` は取り込まない（書き込みの済みは YouTube Music 側の実際の状態から確かめ直す。`Done` を信じて飛ばすと、別のアカウントのものを「済み」と誤認する）。

## 5. 書き込みの記録 `WriteLog`

`TransferSession.WriteLog: Dictionary<string, WriteEntry>`（`WriteEntry(WriteOutcome Outcome, string Origin, long AtMs)`）。鍵は操作の単位:

- 高評価・アルバム・アーティスト: 既存の `Done` の鍵と同じ（`like:<videoId>` 等）。
- プレイリストの曲: `plsong:<プレイリストの番号>:<videoId>`。書いた後の読み直しで、入っていれば Written（書く前から入っていれば Already＝重複でスキップ）、入っていなければ Failed。

`Origin` は書いた時点の出どころ（あとで手で選び直されても記録は変わらない）。区分ごとの集計 `TransferRunner.SummarizeByOrigin` は `WriteLog` から出す。`Done` は進み具合（続きから）の役、`WriteLog` は結果の記録の役で、両方を残す。

## 6. 変える場所

- `Wave.Core/Transfer/TransferSession.cs`: `MatchedAtMs`・`WriteOrigins`・`WriteLog`・`TransferOrigin`・`TransferPlan.Of` の区分対応と `Breakdown`
- `Wave.Core/Transfer/TransferRunner.cs`: `WriteAsync` で `WriteLog` を書く、`SummarizeByOrigin`
- `Wave.Core/Transfer/TransferExchange.cs`（新規）: `Export(session)`・`Import(json, session?)`
- `Wave.App/Views/TransferPage.xaml(.cs)`: 確認画面の区分チェック・件数表、完了画面の区分別の結果、エクスポート・インポートのボタン
- `Wave.App/Services/SpotifyTransfer.cs`: エクスポート・インポートの口、`DebugCommands` に `transfer-export <path>`・`transfer-import <path>`
- `Wave.Core.Tests/SpotifyTransferTests.cs`（または新ファイル）: 区分の導出・計画・WriteLog・往復
- `SPEC.md`・`docs/decisions.md`

## 7. 未決・仮決定

- 要確認を既定で書き込みから外す（仮決定。区分のチェックで入れられる）
- Claude が選んだ要確認（`AiPicked` かつ Review）も `claude` 区分に入れる（仮決定）
- SQLite 形式は作らない（JSON のみ。件数が桁違いに増えたら版 2 で検討）
