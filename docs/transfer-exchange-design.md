# Spotify 移行: 書き込む対象の選択と、突き合わせ結果の交換形式（設計メモ）

状態: 実装済み（Windows。change-reviewer のレビューを反映した §8 が最終）。この文書が交換形式 wave-transfer-matches 版 1 のスキーマの正本。対象は Windows の `Wave.Core/Transfer/`（Core）と `Wave.App`（画面）。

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

- セッションに `WriteOrigins`（書き込む出どころの集合）を足す。**既定は auto（確信度が高い自動）・manual（2026-11-30 に claude も外した。`autolow`＝点 0.85 未満の自動一致を足した。decisions.md 参照）**。今まで要確認も自動で選んだ候補のまま書いていたのを、本人が区分で入れて初めて書く形に変える（戻せる仮決定。理由: 要確認は別の版が 1 位にいる等で誤一致が多い）。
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

## 8. 改訂（change-reviewer の指摘の反映。§2〜5 と食い違うときは本節が優先）

レビューの指摘 11 点への対応。実装は本節に従う。

1. **プレイリストの済みの判定**: `Done["playlist:N"]` を「丸ごと飛ばす」印に使うのをやめる。プレイリストは、計画の曲（区分で絞ったあと）のうち `WriteLog` に `plsong:N:<videoId>` が Written・Already で無いものがあれば計画に載せる。書くときは今までどおり、入っている曲を読んで足りない曲だけを足す。これで、あとから区分を足しても曲が増え、再開とも矛盾しない。`Summarize` の曲数は `WriteLog` の plsong（Written・Already）から数える。
2. **確認なしに書く経路**: `SpotifyTransfer.WriteAsync` は、確認画面で本人が承認した `TransferPlan`（確認画面が見せた計画そのもの）を引数に取り、`TransferRunner.WriteAsync(session, plan, …)` はその計画だけを書く（中で作り直さない。書く直前に `IsDone` で済みを除くだけ）。DEBUG の `transfer-write` は確認画面を出すだけの `DebugConfirm` と同じにする（直接は書かない）。`skipConfirm` は削除する。
3. **インポートを信じない**: インポートした項目は `TransferItem.Imported = true` とし、出どころは `imported`（区分の 1 つ。**既定では書かない**。確認画面で本人がチェックすれば書ける）。`Manual`・`AiPicked` はインポートでは立てない（`origin` は `Imported` と元の出どころを `ImportedOrigin` 文字列で持つだけ）。`createdPlaylistId`・`writes[]` は取り込まない。`ShareMatches`（統計のキャッシュへの上書き）は `Imported` の項目を対象から外す。本人が見直しで選び直した（`Choose`）・再度突き合わせた（`SetCandidates`）項目は `Imported` を外す。
4. **古いセッション**: `WriteOrigins` が JSON に無い（null）ときは、`Stage` が Writing・Finished か `Done` が空でなければ「今までの動き」＝ auto・claude・manual・review を全部入れる。そうでなければ既定（auto・claude・manual）。完了画面は、選ばなかった区分の件数も出す（「要確認 N 件は書いていません」）。
5. **往復で落とさない**: 交換形式の候補に `thumbnailUrl`・`kind`（song・music_video・user_video…）・`durationSeconds`・`sure`・`score`、項目に `aiTried`・`aiNote` を足す。`Missing`・`Readable` は collections.playlists に残す。
6. **plsong の Written・Already**: プレイリストを作るとき一緒に渡した曲は Written。続きの足し直しで、書く前から入っていた曲は Already（重複のスキップ）、足して入った曲は Written、入らなかった曲は Failed。計画の段階で同じ videoId にまとめた曲は、記録を 1 行にする（別の項目が同じ ID を指すのは 7 の規則）。
7. **同じ ID を指す複数の項目**: 出どころは強い順に manual > claude > auto > review > imported で 1 つに決める。`Breakdown`・`WriteLog.Origin` は ID（曲・アルバム・アーティスト）ごとに 1 回数える。
8. **`excluded` は出どころでなく別の印**: `TransferOrigin.Of(item)` は `Excluded` を見ずに導く（manual・claude・auto・review・imported・none）。`excluded` は項目の別のブール値。交換形式の `origin` は Of の値、`excluded` は別の項目のまま。
9. **`writes[]`**: 書き出しは `WriteLog`（plsong・like・album・artist）だけから出す。`WriteLog` が無い（古い）セッションでは、`Done` の like・album・artist から `origin` 不明（`"unknown"`）で補う。
10. **アーティストの ID**: `idType` は `browseId`（wave が持っているのは検索結果の browseId）。`channelId` は書かない。
11. **鍵の突き合わせ**: `key` の作り方（NFKC・小文字・かたかなをひらがなに・文字と数字だけ。`t:タイトル|最初のアーティスト|アルバム`、`a:…|…`、`r:…`）を `docs` の本節に明記し、`source` の中身（title・artists・album）でも同じ鍵を作り直して突き合わせる（`key` が合わなくても `source` から作った鍵が合えば使う）。インポートで合わなかった件数を返す。
12. **Claude の要確認**: `AiPicked` でも Status が Review のもの（Claude も迷ったもの）は `review` に入れる。`claude` 区分は Status が Matched のものだけ（理由: 要確認を既定で外す方針と食い違わせない）。

本人の判断が要る仮決定（確認一覧に積む）: 要確認を既定で書かない／Claude が迷ったものは要確認／インポートは別区分で既定は書かない／古いセッションは今までの動きを保つ。
