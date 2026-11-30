# 中継の SQLite 化と統計の同期（設計メモ。ADR-0018 の実装の順 2〜5）

状態: 設計（2026-11-30 夜、夜間モードの仮決定）。実装前に change-reviewer へ回す。ADR-0018 の決定は変えない。ここは「どう作るか」だけ

## 範囲

| 段階 | 今回 | 今回しない（次へ） |
|---|---|---|
| 2 中継の SQLite 化 | 保存を SQLite（WAL）へ。表にグループ ID を入れる。JSON からの 1 回の移行。`household-reset` を ID 指定に | 実行時に複数のグループを同時に扱う（Hub が接続ごとに別のグループを引く作り直し）。表は複数対応、動きは 1 グループ |
| 3 `stats_*` | プロトコル（Kotlin・C#）、中継の保存と配信、Windows 端末の同期 | Mac・Android・Linux の同期（Swift・Kotlin の端末側。互換の試験データは足す） |
| 4 入口の守り | 1 回の書き込みの大きさ・1 グループの統計の容量・書き込みの頻度の上限 | 招待コード・運営者の招待一覧・接続の回数（IP ごと）・グループ数の上限（複数のグループが実行時に動いてから） |
| 5 Spotify 履歴 | 済み（Windows。ソース「Spotify（取り込み）」）。同期に乗る | 他の OS の取り込み |
| 付随 | Windows の `listens.json` を SQLite へ | 他の OS の聴取ログの保存形式 |

## 1. 中継の SQLite

- ライブラリ: `org.xerial:sqlite-jdbc`（musl の alpine でも動くネイティブを同梱）。`gradle/verification-metadata.xml` に足す。Docker は `eclipse-temurin:21-jre-alpine` のまま、起動の試験で確かめる
- 場所: `WAVE_RELAY_DATA` が `.json` で終わるなら、同じ名前の `.sqlite` を DB にし、元の JSON は移行の入力として扱う。`.json` 以外なら、それが DB のパス。compose の既定（`/data/household.json`）は変えなくてよい
- 接続は 1 本、`PRAGMA journal_mode=WAL; synchronous=FULL; foreign_keys=ON`。書き込みは 1 トランザクションで、コミットしてから返事する（今の「`fsync` してから返事」と同じ保証）。`HouseholdStore` は今も `@Synchronized` なので同時書き込みは無い
- 表（すべて STRICT）:
  - `meta(key PK, value)`: `storeId`、`schema`（=1）
  - `chain_records(household_id, seq, json, PK(household_id, seq))`
  - `household(household_id PK, active_device_id, claim_order, claim_orders_json)`
  - `docs(household_id, kind, version, doc_json, received_at_ms, PK(household_id, kind))`: kind は cursor・queue・library
  - `stats_blocks(household_id, device_id, month, version, doc_json, received_at_ms, PK(household_id, device_id, month))`
- 実行時の形: `HouseholdStore` の公開の口は変えない（ルーターと試験がそのまま通る）。中の `Persisted`（メモリの写し）はそのまま持ち、`save(next)` が「古い写しと新しい写しの差」を 1 トランザクションで書く（鎖は増えた分だけ追記、docs は変わった kind だけ上書き、household は変わったときだけ）。書けなければ例外でメモリも変えない（今と同じ）
- 起動: DB があれば読む。表に 2 つ以上のグループが入っていたら「複数のグループは未対応」で起動を止める。鎖を検証できなければ止める（今と同じ）。DB が無く、JSON があれば移行する（下）。どちらも無ければ `storeId` を作る
- 移行: JSON を読み、鎖から `householdId` を求め、全部を 1 トランザクションで入れてコミットし、`.json` を `.json.migrated` に改名する。`storeId` は同じ値を入れる。コミット後に改名で落ちたら、次の起動は DB があるので JSON を無視して（警告を出し）進む。JSON が壊れていれば止まる（今と同じ）
- `household-reset`: `household-reset <グループ ID>`（鎖の先頭 `householdId`）。そのグループの行を全部消す。ID を省くと、グループが 1 つだけのときに限りそれを消す（今の運用手順を壊さない）。DB が無ければ「no household」。`storeId` も消す（次の起動で新しい ID になり、端末には今と同じ「作り直された」が出る。L-12）
- バックアップ: 運用の文書に `sqlite3 <db> ".backup <file>"` を書く

## 2. プロトコル: stats_*

- `DocKind.Stats`（`"stats"`）を足す。見出しは今のまま（`writerId`・`version`・`headSeq`…）。月は見出しに入れられない（形を変えない）ので、メッセージに `month`（`YYYY-MM`、UTC）を持たせ、ブロックの本文にも `month` を入れて、受け取った端末が一致を確かめる（中継が月を入れ替えても取り込まない）
- 本文（暗号化）: `StatsBody { v, month, entries: [ListenEntry の形] }`（ADR の聴取ログ 1 件の項目。端末の名前は入れない）。塊を 1 つの SealedDoc にし、宛先は今の一覧の全端末
- 命令（5 つ）:
  - `stats_get { have: { "<端末ID>/<月>": 版 } }` — `have` は端末が持っている版。中継は違うものだけ返す。この接続を統計の購読者にする
  - `stats { blocks: [{deviceId, month, version, doc, receivedAtServerMs}], done }` — 返事は 1MB ずつ複数に分け、最後に `done=true`。ほかの端末の書き込みの配信は 1 塊 1 通で `done=true`
  - `stats_put { requestId, month, expectVersion, doc }` — 書けるのは**自分の塊だけ**（中継は送り手の端末 ID のキーに書く。`writerId == 送り手` を確かめる）。版の CAS
  - `stats_ok { requestId, month, version }` / `stats_conflict { requestId, month, latest }`
- 検査（中継）: グループの端末である（role は問わない。ライブラリと同じ）、`writerId == 送り手`、`householdId` 一致、`kind == stats`、`version == expect+1`、`headSeq == 今の鎖の先頭`（古い・先の鎖は `stale_head`・`future_head`）、宛先の数 ≤ 32、`month` が `^\d{4}-(0[1-9]|1[0-2])$`、暗号文の長さ ≤ 上限（§3）
- 全消去: 端末は自分の全ての月を、空の塊（`entries=[]`）で版を進めて書く。中継の専用の命令は足さない（5 つのまま）。空の塊は小さい
- 古い端末は `stats_get` を送らないので、知らない命令を受けない（ライブラリと同じ）。知らない命令を送られた古い中継は、今と同じく `error` を返す

## 3. 入口の守り（今回の分）

- 1 回の `stats_put` の暗号文: 上限 4MB（base64url 文字で）。超えたら `too_large`
- 1 グループの統計の合計: 上限 256MB（`SUM(length(doc_json))` を書く前に見る）。超えたら `quota`
- 書き込みの頻度: 端末ごとに 1 分あたり 60 回まで（メモリ。超えたら `rate_limited`）
- WebSocket の 1 フレームの上限（Ktor の `maxFrameSize`）を 8MB にして、上限と合わせる
- 上の 3 つは環境変数で変えられる（`WAVE_RELAY_STATS_MAX_BLOCK`・`_MAX_GROUP`・`_RATE`）。いずれも「実行していない」を返し、接続は切らない

## 4. Windows 端末

- 聴取ログの保存を SQLite へ（`Microsoft.Data.Sqlite`）。`%LOCALAPPDATA%\wave\listens.db`。表: `listens`（自分が書いた記録。`id PK, device_id, video_id, title, artist, album, duration, played_at_ms, listened_s, source, month`）、`remote_listens`（ほかの端末の塊から来た記録。同じ形＋`block_device`）、`sync_state(block_device, month, version, local_dirty)`。記録の追加は `INSERT OR IGNORE` 1 行（全体を書き直さない）
- 移行: 起動時に `listens.db` が無く `listens.json` があれば、全件を 1 トランザクションで入れてから `.json.migrated` に改名（今の 30MB を 1 回読む）。上限（30 万件）は DB では外し、統計側の既存の扱いは変えない
- 統計ページは `listens` ∪ `remote_listens`（ID で重複を捨てる）を使う。端末別の表は `device_id` で分ける
- 同期: `StatsSync`（`Wave.Core/Connect`）。LibrarySync と同じ流れ（`onConnected` で `stats_get(have)`、`onMessage`、1 本ずつ書く）。自分の塊は `listens`（自分が書いた分。Spotify・YouTube の取り込みも含む）を月ごとにまとめて書く。変わった月だけを `local_dirty` にし、記録から 30 秒たったら（またはアプリ終了前に）書く。一覧が変わった（端末が加わった）ときは、自分の全ての塊を包み直す
- 受け取り: 開いて `month` と `writerId` が塊の宣言と一致するものだけ `remote_listens` に入れる（同じ ID は捨てる）。開けない・食い違いは捨てて、記録に理由だけ残す
- 設定: 「聴取を中継へ送る」（既定は入）。切れば `stats_get` も送らない。「統計を全消去」は §2 の空の塊も書く（つながっていなければ、つながったときに）

## 5. 試験

- 中継: 移行（JSON → SQLite で `storeId`・鎖・docs が同じ）、再起動で残る、複数グループの行がある DB は止まる、`household-reset <ID>`、`stats_put` の各拒否（他人の塊・古い鎖・大きすぎ・容量・月の形）、CAS、`stats_get` の差分と分割、配信
- 既存の `ConnectSimulationTest` などがそのまま通ること
- C#・Kotlin の互換: `csharp.json`・`kotlin.json` の試験データに stats の命令を足す
- Windows: 聴取ログの SQLite 化の試験（追加・取り込み・移行・全消去）、StatsSync のシミュレーション（2 端末で塊が合う）

## 6. 戻し方

- 中継: 移行は元の JSON を `.migrated` で残す。戻すには DB を消し `.migrated` の名前を戻す（新しい書き込みは失う）。配布はまだしない（コードだけ。実際の中継への反映は本人）
- Windows: `listens.json.migrated` を戻し、`listens.db` を消せば、前の版が読める

## 7. 独立レビュー（change-reviewer, 11-30）の指摘と反映

| # | 指摘 | 反映 |
|---|---|---|
| 1 | 移行の途中で落ちると空の DB が「ある」とみなされる | 「DB がある」は `meta.storeId` があること。移行は 1 トランザクションで storeId を最後に入れる。途中で落ちれば storeId が無いので次の起動で移し直す。Windows の listens.db も同じ（`meta` に移行済みの印） |
| 2 | 上限が実装と合わない（平文 1MB・フレーム 1.2M 文字） | 塊の暗号文は 900,000 文字まで（`too_large`）。`stats` の 1 通は合計 900,000 文字まで。フレームの上限は変えない。端末は平文 600KB を超える月を `YYYY-MM.N`（N=1〜99）に分ける。中継は `YYYY-MM[.N]` を受ける |
| 3 | 消した・入れ替えた行が他の端末で残る | 受け取りは **`(書いた端末, 月)` の塊ごと丸ごと置き換え**（足すだけにしない）。手元の消去・入れ替えは自分の塊を書き直せば伝わる |
| 4 | 端末のデータを失った後の最初の書き込みで中継の履歴を上書き | 自分の塊は、この端末がまだ同期した記録（`sync_state`）が無い塊に限り、中継から届いたものを開いて `listens` へ ID で合わせてから書く。`stats_conflict` は開いて合わせてから書き直す（LibrarySync と同じ）。全消去は空の塊で版を進めるので、その後に古い塊は届かない（届くのは空の最新） |
| 5 | `stats_get` 1 回で全部（最大 256MB）を返す・回数の上限が無い | `stats_get` は端末ごとに 1 分 10 回まで（`rate_limited`）。1 回の返事は暗号文 32MB まで。超える分は `stats.more=true` で知らせ、端末は `have` を更新してもう一度 `stats_get` する |
| 6 | 容量の数え方が書き換え前を引かない・端末ごとの上限が無い | 書き換える行の古い分は引く（実装済み、`doc_size` 列）。端末ごとの上限は今回は入れない（運営者が `WAVE_RELAY_STATS_MAX_GROUP` で制御）。外した端末の塊を消す手段は未実装（確認一覧） |
| 7 | 外した端末のログは、後から加わった端末が開けない（`writer_not_member`） | そのまま受け入れる。すでに取り込んだ端末の中には残る。後から加わる端末には見えない。ADR の「残す」は「取り込み済みの端末の中で」と読む（確認一覧） |
| 8 | 記録の端末 ID（GUID）と Connect の端末 ID が 2 種類ある | 塊の鍵は Connect の端末 ID。記録の `DeviceId`（GUID）は本文の中にそのまま入れ、端末別の表はこの GUID で分ける（名前は「端末 xxxxxx」）。GUID は `meta` に残して移行で失わない |
| 9 | `household-reset` の storeId・移行前に打つ・動かしたまま打つ | storeId も消す（今と同じ。L-12）。移行前の JSON だけがある状態で打つと、JSON を `.reset` に改名して消す。動かしたまま打つのは今も禁止（運用文書に明記） |
| 10 | 中継の作り直し後も古い版で書き続ける | 端末の `sync_state` に storeId を結びつけ、違えば版を忘れる（LibrarySync の ForgetRemote と同じ） |
| 11 | 中継が古い版を返す | 端末は署名された `header.version` を覚えている版と比べ、古ければ捨てる。`header.kind==stats`・`householdId`・`writerId`・本文の `month` を確かめる |
| 12 | 断りに requestId が要る | `Error(code, requestId)` で返す（実装済み）。`too_large`・`quota` で書き直しを回し続けない（端末は断られた塊を止め、設定画面に出す） |
| 13 | 書く量が多い | 30 秒のまとめ書き。当月の塊が大きくなったら `.N` に分ける |
| 14 | 空の鎖の JSON・壊れた JSON | 鎖が空なら householdId は無し（グループの行は入れない）。壊れた JSON は起動を止める／Windows も壊れていれば止めて `.corrupt` に残す |
| 15 | `-wal`・`-shm` | 運用文書に「バックアップは `.backup`」「消すときは 3 つまとめて」 |
| 16 | sqlite-jdbc が /tmp に書く | compose で `-Dorg.sqlite.tmpdir=/data/tmp` を `JAVA_OPTS` に足す |

本人に決めてほしいこと（仮決定で進める。確認一覧に積む）: 外した端末の統計の扱い（7）、全消去を他の端末にも効かせる（3 の方式で効く）、wave-api の端末にも統計の鍵を渡してよいか（今のカーソル・キューと同じ。宛先は一覧の全端末）
