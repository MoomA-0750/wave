# 引き継ぎ（今の状態）

更新: 2026-11-30 深夜（終了前の書き出しと届いたときの統計更新を入れ、appshelf に載せた後。ios-app は 5b4bf6f4 まで push 済み）（ブランチ ios-app）

## 目的

Windows の wave の「Spotify から移す」。Spotify のプレイリスト・高く評価した曲・保存したアルバム・フォローしたアーティストを YouTube Music へ移す。仕様は `SPEC.md` の「Spotify から移す」、経緯は `docs/decisions.md` の 2026-11-18〜22。

## どこまでできたか

- 突き合わせは全 7933 件が終わった。要確認と見つからないだけを新しい比べ方で突き合わせ直した結果、一致 7509・要確認 375・見つからない 49 になった。新しい比べ方は、ローマ字と漢字の名前の組を学ぶ、曲名の後ろの読みや「( + …)」を外す、の2つ。突き合わせの検索はログインしない通信で、10 秒おき・50 件ごとに 5 分休む速さで行い、断られたのは 0 回
- 見直しの画面に「Claude で探す」を足した。Claude は家の PC の ai-bridge を通して呼ぶ。試した結果:
  - 3 件: 確かな一致が 1 件、見つからないが 2 件
  - 10 件（全部 Milkoi）: 要確認が 1 件、見つからないが 9 件。ファンの再アップロードは選ばなかった
  - 見つからないと答えた件は、自動で選んでいた候補を外すようにした
- 見直しの「YouTube Music で探す」で、上位の結果（動画も含む）と曲の検索を合わせ、YouTube の並びのまま全部を出すようにした。リンクや ID（曲・アルバム・共有のアルバム・アーティスト）を貼っても選べる（11-22 15:00、実機で確かめ済み）
- 本人が手で選んだ 29 件（11-22 時点。アルバム 28・アーティスト 1。全部が「見つからない」で、候補が 0 件）を分析した: `docs/transfer-manual-analysis.md`。原因は、アニメや VTuber のシングルの一部がアルバムの検索に載らないこと。同じ語で曲の検索をすると、結果の曲のアルバムが正解だった
- YouTube Music への書き込みはしていない（本人が見直しの一覧を見て決める）

- 案 1 を入れた（`TransferMatcher.AlbumsFromSongs`、`TransferRunner.MatchOneAsync` の Album の分岐。テスト 333 件が通る）。to-fu でアルバムの見つからない・要確認 74 件（手で選んだものを除く）だけを 10 秒おきで突き合わせ直した（30.7 分、断られた回数 0）。アルバム: 一致 366→397、要確認 56→42、見つからない 18→1。全体: 一致 7514→7545、要確認 349→335、見つからない（手で選んだ 29 件を含む）70→53。曲・アーティストは変えていない。`transfer-rematch-unsure album` でアルバムだけを回せる。誤一致の確かめ（一致になった 31 件の中身を見る）はまだ

- 案 3 の一部と案 4 を入れた（2 本目の検索語 `RetryAlbumQueries`・「Various Artists」を名前として比べない・`ArtistsOf` が「、」でも分ける。テスト 336 件が通る）。アルバムの要確認 42 件＋見つからない 1 件を 10 秒おきでもう一度回した（22 分、断られた 0）: アルバム 一致 397→399、要確認 42→41、見つからない 1→0。全体: 一致 7547・要確認 334・見つからない 52（手で選んだ 29 件を含む）。効きは小さい。残る要確認 41 件は点が中くらいの別の版が 1 位にいるもの
- AI コンテンツの識別（本人の了承済みの方針）: 対象は曲とアーティスト。公式の表示（確定）と自前の手がかり（疑い）を見分けられる形で両方出す。「印・絞り込み」と「移すときの除外」は別々の機能。外部の判定サービスは既定で使わず、設定から足せる形。最初の確認として、YouTube Music の匿名の応答（Velvet Sundown の曲の next）には AI の表示が見つからなかった（AI ラベルの付いた曲を確認できていないので未確定）。Spotify の API・ZIP に AI クレジットがあるかも未確認。次は、ラベルが付いた曲を 1 件見つけて応答を調べる、ログイン済みの応答で試す

- 案 2 を入れた（手で選んだアルバム・アーティストからも名前の組を 1 回で学ぶ `NameAliases.Learn`、リンクで選んだアルバムの補足にアーティストを入れる `SubtitleWithArtists`。テスト 338 件が通る）。to-fu でアルバムの要確認を回す命令（`transfer-rematch-unsure album`）を 11-23 に送った。結果は to-fu の wave.log の「transfer match stop=」の行（`scripts/win.sh ps` で `%LOCALAPPDATA%\wave\wave.log` を読む）。件数の確かめは `scripts/win.sh ps < count.ps1` の形（保存データ spotify-transfer.json を Kind/Status で数える）。結果（11-23 06:25、断られた 0）: アルバムは一致 399・要確認 41・見つからない 0 のまま変わらず（案 2 だけでは動かない。残りは別の版が 1 位にいるもの）。全体は一致 7547・要確認 334・見つからない 52
- AI ラベルの確認（続き）: Xania Monet・Breaking Rust・Sienna Rose の曲の search・next・player（匿名、WEB_REMIX）にも AI の語は出なかった。ログイン済みの応答か、ラベルの付いた曲の特定が要る

- 曲の項目にも 2 本目の検索語を入れた（`RetryTrackQueries`。テスト 340 件が通り commit 済み）。11-23 朝に to-fu で `transfer-rematch-unsure track`（曲の要確認・見つからない 約 293 件、10 秒おき）を回し始めた。終わると to-fu の wave.log に「transfer match stop=」が出る。その件数（前: 一致 7547・要確認 334・見つからない 52）を書き足す。曲の変化の誤一致は、一致が増えた分を見直しで確かめる
- push 済み（11-23、本人の指示。ここまでの commit）

- AI ラベルの設計は `docs/ai-content-design.md`。調べの命令 `ai-label-probe <videoId ...>`（DebugCommands。ログイン済みの next・player の応答から AI らしい語のパスを記録）を書いたが、**まだビルドしていない・試していない**（ビルドすると to-fu のアプリが止まり、実行中の曲の突き合わせ直しが切れるため、終わってから）。終わったら `scripts/win.sh build` → `run` → `debug-command.txt` に `ai-label-probe 動画ID …` を書き、wave.log の「ai-label-probe」の行を読む
- 容量: Linux 側のリポジトリ 9.4GB の大半は `linux/target`（8GB、Rust のビルド作業。消してよい）。`androidApp/build` 682MB も消してよい。本人の了承の後に消す（確認一覧）

- 容量（11-23）: ビルドの作業（`linux/target`・`androidApp/build`）と `.claude/worktrees` を消した。Fold 7 の wave は、設定の「ダウンロードをすべて削除」で 7.9GB を消し（使用 0B）、端末の空きが約 27.3GiB→34.7GiB（+7.7GB）になった。ただし端末の wave のアプリデータは diskstats で 14.6GB と出ていたので、ダウンロード（7.9GB）以外の約 6.7GB の正体は未解明（diskstats の値は古いまま更新されていなかったので、あとで測り直す。release ビルドで `run-as` が使えず中身を直接は見られない）。端末の wave は古い版（容量の上限の設定が無い）で、スマートダウンロードが入っている
- スマートダウンロードの容量の上限は 5 つの実装に入れた（試験: Windows 341 件・Kotlin core・Rust core は通過、Swift は未確認）。実機で動くことは未確認

- Fold 7 に容量の上限の入った新しい版（`:androidApp:assemblePhoneRelease`、debug 鍵で署名）を `adb install -r --user 0` で上書きで入れた（ログイン・設定は残った）。設定に「Smart download storage limit 5 GB」が出ることを実機で確かめた。ダウンロード削除のあとスマートダウンロードが 73MB まで取り直している。残り約 6.7GB の可能性: Fold 7 の Secure Folder（ユーザー 150）の中の wave（adb の shell では中を見られない。本人に確かめてもらう）

## Spotify から移す: 曲の 2 本目の検索語の結果（11-23 12:23 終了）

曲の要確認・見つからない 約 293 件を回した（途中で to-fu のアプリが止まり、残り 41 件は再開して終えた。断られた 0）。曲: 一致 6809→6840、要確認 270→261、見つからない 23→1。全体: 一致 7578・要確認 325・見つからない 30（手で選んだ 29 件を含む）。案 1〜4 と曲への 2 本目の検索語まで入れ終えた。残りの要確認 325 件（曲 261・アルバム 41・アーティスト 23）は、別の版が 1 位にいるものが中心なので、見直しの画面で選ぶ。YouTube Music への書き込みはしていない（本人が見直しの一覧を見てから）

## appshelf への載せ込み（11-23、本人の依頼「全ての版を載せて」）

載せた（`scripts/shelf.sh`、commit ddb29c9e の中身）: Android（wave・build 20261123-133841-202611231331）、Windows（x86_64・20261123-133219-202611231331）、Linux（x86_64・20261123-133926-202611231331-x86_64）、時計（wave-wear・20261123-134505-202611231345）。版番号はすべて 0.1.0。Mac にログインしてもらってから macOS（build 202611231459・commit af39bc06）と iOS（build 20261123-150259-202611231502）も載せた。載せていない: Linux aarch64（cramgent に ssh が通らない。通ったら `scripts/shelf.sh linux-arm`）。載せる途中で、時計版が使う compose-bom 2 つの pom の sha256（dl.google.com の公開値と一致を確認）を `gradle/verification-metadata.xml` に足した。Mac の RightPane.swift の閉じ括弧の欠け（別セッションの変更）を直した（Mac でコンパイルが通ることは確認）

## 再生画面まわりの要望 8 件（本人の依頼 11-23。計画: `docs/player-requests-plan.md`）

フェーズ 1〜5 は済み（再生画面の要望 8 件は実装が一通り終わった。残りは未確認の端末の確認）。Mac の変更は Linux 機から組み立てられないので「未確認」と書き、本人に Mac で確かめてもらう。Windows は to-fu（`scripts/win.sh`）、Android は Fold 7・Pixel 3 で確かめる。まず `docs/player-requests-plan.md` を読む

フェーズ 2 の結果（キューを「履歴＋今＋次」の1本の一覧にし、開いたとき・曲が替わったとき今の曲を上へ合わせる。「キュー｜履歴」のタブは廃止）:
- Windows: to-fu で確認済み（履歴が上に出る・今の曲が上に来る）。`MainWindow.xaml.cs` の `RenderQueue`
- Android: Pixel 3 で確認済み（`NowPlaying.kt` の `QueueSheet`。Fold 7 は未）
- Linux GTK: 試験は通る（`shell.rs`）が、画面は未確認（Qt 版は未対応）
- Mac: **未確認**（`RightPane.swift` の QueueView・`MainWindowModel.queueEntries`。右欄の左右の余白＝`listRowInsets`、ページ下＝`ContentPane` の `safeAreaPadding(.bottom, 100)`。後者は二重に空く恐れがあるので Mac で見てもらう）
- `SPEC.md` を更新済み

フェーズ 3（PinP）の結果:
- Windows: to-fu で確認済み。`PipWindow.cs`（2 枚目の `Window`。最前面・リサイズ可。ホバーで曲名・アーティスト・評価・前/再生/次・シークバー・「wave に戻す」）。`MainWindow.xaml.cs` の `SetPip`。元の枠（右の欄・全画面）には `PaneVideoPipNote`・`FullVideoPipNote`（「PinP に出しています」）。×で閉じると元の枠へ戻る。曲が替わると「曲」の表示へ戻るので PinP も閉じる（維持はフェーズ 5）。to-fu の画面操作では PinP 窓を一度クリックして前に出さないとホバーが届かなかった
- Mac: **未確認**（`VideoPip.swift` の `PipView` に曲名・評価・シーク、`PlayerBar.swift` の `VideoOrCover` に `inPip` と案内）。Mac で `swift build` と実機の確認が要る
- Linux GTK: ビルド・試験は通る（`shell.rs` の `mini_window`）が、画面は未確認
- Android・iOS は OS の PiP で対象外

フェーズ 4（窓を閉じても再生を続ける設定 `keepPlayingWhenClosed`、既定は切）の結果:
- Windows: to-fu で確認済み（`MainWindow.xaml.cs` の `InitBackgroundTransfer` の `Closing`。窓が隠れ・プロセスが残り・再生が止まらない。戻すのは通知か wave をもう一度開く。`window-close`・`window-show` の開発用命令）。通知の見た目は未確認。設定画面のスイッチも画面では未確認
- Linux GTK: ビルドと設定の試験は通る（`main.rs` の `hide_if_keep_playing`・`HOLD`）が、画面は未確認
- Mac: **未確認**（`WaveApp.swift` の `applicationShouldTerminateAfterLastWindowClosed`・`applicationShouldHandleReopen`、`SettingsPage.swift` のスイッチ）。Mac で `swift build` と、赤丸で閉じて Dock で戻ることの確認が要る
- `SPEC.md`・`docs/decisions.md` を更新済み

フェーズ 5（ビデオの維持と先読み）の結果:
- 維持: Mac `MainView.swift`・iOS `NowPlayingView.swift`・Linux `shell.rs` は曲が変わったときのリセットを外した（ライブは Mac・iOS で次の曲に画質を合わせる）。Windows は `wantVideo`（望む）と `UpdateVideoSwitch`（出せるか）に分けた（`ApplyVideo`）。Android は `VideoPip.wanted` を足し、MV の無い曲で `selected` が外れても選びは残る
- 先読み: 次の曲の songInfo と、維持が ON のとき映像の URL を先に解決する。Windows `PlayerService.PrefetchVideo`＋`MusicVideoPlayer.PrefetchAsync`、Swift `PlayerService.prefetchVideo`＋`MusicVideoPlayer.prefetch`、Android `MusicVideos.prefetch`（`PlaybackService.prefetchVideo`）。映像の先頭のバイトは取っていない（理由は decisions.md）。Linux（Rust）は先読みを入れていない
- Windows: to-fu で確認済み（`keep=True` が MV の無い曲を挟んでも残り、曲の開始の 0.03 秒後に映像が読み込み済みになる）。ログで確認しただけで、画面で「動画」のタブが選ばれた見た目は見ていない
- Android: `compilePhoneDebugKotlin` と Pixel 3 への導入は通った。Pixel 3 が Windows の再生を映す状態だったため、手元の再生での維持・先読みは**未確認**
- Mac: Mac にログインしてもらい `mac.sh run` で起動、`mac.sh cmd` で確認済み（11-23）。`album-play`→`video on`→`next` を繰り返し、`showVideo=true` が MV の無い曲を 4 曲挟んでも残り、`video prefetch resolved` の後、MV のある曲（LOSTSCAPES）で映像が読み込まれ（`mv=ready`、1280x720）。画面の見た目は見ていない。`mac.sh test` 300 件・失敗 0。DebugCommands に `next` と、`now` に動画の状態を足した
- iOS: シミュレーター向けのビルドは通った（`ios-bundle.sh`）が、動きは未確認（シミュレーターを起動しない決まり。実機で確かめる）
- Linux: `cargo check`・試験が通る。次の曲の MV の有無だけ先に引く（`mv_prefetched`。映像の URL の先読みは無い）。画面は未確認
- `SPEC.md`・`docs/decisions.md` を更新済み

## iPhone の Live Activity・プレーヤーまわり（本人の依頼 11-23。セッション 4033c98e。設計: `docs/ios-live-activity-design.md`、経緯: `docs/decisions.md` の 2026-11-23）

appshelf（`mac.sh ios-shelf`、最新ビルド 20261124-004736）に載せ済み。iPhone へ入れるのは本人が appshelf から。実機の確認は本人の操作待ち。
- Live Activity: 再生の操作・位置の棒・歌詞を外し、評価のボタン（＋は一発で高く評価、✓は押すとアプリのプレイリスト追加画面）と次の 3 曲（押すとその曲へ）だけ。背景は透明（`.clear`）。設定「ロック画面の再生中」で入切。ロック画面の高さ・追加画面の二重表示・設定の入切は実機で確認済み。背景の透過・Dynamic Island 展開（2 曲）は未確認
- 小窓（PiP）が出ているとき、ロック画面から追加画面を開くと再生画面が重なって二重に出た問題は、`IOSShell.holdPlayerUntil` で直し、実機で確認済み
- 全画面プレイヤー: 斜めの引き下ろしで曲が替わる問題は、横が縦の 1.5 倍より大きいときだけ曲送りにして直した（実機は未確認）
- ミニプレーヤー（11-27 夕方に確定。A に戻した）: OS のタブバーの付属部品（`tabViewBottomAccessory`＋`tabBarMinimizeBehavior(.onScrollDown)`、Apple Music と同じ作り）の中の `MiniPlayer`。左右に払うと曲の欄だけが動いて曲が替わる。ゆっくり払うと途中で止まる件は、払いの向きを最初に決めて直した。appshelf 最新 20261127-151928。実機は未確認。経緯: 自前の枠（B）→自前のタブバーまで作って試したが、サイズ・位置・グリッチ・畳みのずれが多く、本人が A へ戻すと決めた。B と自前のタブバーのコードは削除済み（履歴は commit 59cc4705 以前。設計の知見は decisions.md の 2026-11-23〜27）。設定ファイルの `miniPlayerCustom` は互換のため読むだけで使わない
- 本人の判断待ち: B で良かった点（文字が指と同じ量動く、枠ごと入れ替わる）を A に持ち込むか。A は付属部品の中なので、背景ごとの入れ替わりは作れない（文字の動きだけなら可）
- 関係する場所: `mac/Sources/WaveWidget/WaveWidgetBundle.swift`（`NowPlayingLiveActivity`）、`Shared/Widget/WidgetShared.swift`（`NowPlayingAttributes`）、`Shared/Services/WidgetSync.swift`（`updateActivity`）、`iOS/Player/MiniPlayer.swift`、`iOS/App/RootView.swift`（`MiniPlayerAccessory`）、`iOS/Player/NowPlayingView.swift`（ジャケットの横の払い）
- Mac は `ssh mac`（`mac/scripts/mac.sh`）。画面のセッションにログインしてもらうと `mac.sh run`・`cmd`・`log` で Mac 版も確かめられる。iPhone 実機へ入れるには Mac に iPhone をつなぐ（ロックを外す）か、appshelf を使う

## Mac のメニューバー（本人の依頼 11-28。セッション 63d5f80e）

- 実装済み（Mac で通過。小窓の追加画面は撮って余白が対称なのを確認、`menubar-dblclick` で評価が like になるのを確認。実際のダブルクリックの操作は未確認）: メニューバーの曲名のダブルクリックでライク（`MenuBarController.likeByDoubleClick`）、小窓の評価のボタンで小窓の中にプレイリスト追加（`MenuBarState.picking`・`MenuBarLikeButton`）、追加画面の左右の余白を対称に（`AddToPlaylistContent`、`SongMenu.swift`）。開発用の命令 `menubar-pick`・`menubar-dblclick`
- 依頼にあった「進行中の B」は、このブランチでは 11-27 に A へ戻して削除済み（ミニプレーヤーは iPhone のもの。Mac のメニューバーとは別なので壊していない）
- 本人が実機で確認済み（11-28、appshelf 20261128-181420）: ダブルクリックでライク、小窓の追加画面の出入りのアニメーション。浮かせた再生バーが左右の欄に被る件も直した。残りは push（本人に確認してから）

## spotatui を参考にした改善（本人の依頼 11-29。セッション aa769fad）

案を `docs/spotatui-adoption-plan.md` に書いた（実装はまだ）。(1) 世代番号・聴取カウントは Wave に既にある。残りは歌詞の手動スクロール後の追従復帰・メディアキーの経路・出力デバイスの確認。(2) ソースの見せ方は案 A/B/C、(3) 統計ページは骨組みを書いた。どちらも本人が骨組みを見て了承してから作る（確認一覧に積んだ）。本人の返事（同日。呼び名は「グループ」に統一済み、中継は公開を想定して設計する。案の §7）: ソースの見せ方はライブラリのプルダウン（案の §6）、統計は中継で全端末へ同期し端末別も記録。Spotify の再生履歴（Extended Streaming History）も統計へ取り込む方針（案の §8）。追加（同日）: spotatui の AI DJ の提案 8 点を「Claude に聞く」の今の実装と照らした（案の §5）。guard・失敗の文字返しは済み。フェンス（＜＞置換とデータの明記）・書き込みの上限（50 曲）・play_songs の説明が入れる候補。

本人の承認（11-29「全て問題ありません」）: 案の全部を了承。進捗: ①「Claude に聞く」のフェンス・書き込み上限 50・play_songs の説明を 4 OS に入れ済み（Rust・Mac・Windows の試験は通過、Android は Java が無く未コンパイル）。②ADR `docs/adr/0018-relay-public-groups-stats-log.md`（採用）。③ライブラリのソースのプルダウンを Windows に入れ済み（commit b15ad85e。ビルド通過、ボタンの表示は to-fu で確認、メニュー操作は未確認。Mac・Android・Linux は未）。**次は④統計**（聴取ログ＝端末内の保存と統計ページを Windows から。`PlayerService.cs` の `ListenCounter`（約 2328 行）で 1 回に数えた所に記録を足す。Android は `LocalPlayCounter`・Mac は `PlayerService.swift` 約 2060 行）、⑤中継の SQLite・`stats_*` の同期・Spotify 履歴の取り込み（ADR-0018 の実装の順 2〜5）。Mac・Android のプルダウンも同じ形で。screen-auditor はまだ（プルダウンの画面を切り抜いて点検）。push は未実施（確認が要る）。確認画面（play_songs の実行前）は作っていない（推しは「鳴っている曲があるときだけ」）。

play_songs の実行前の確認（本人の「推し通り」）: 鳴っている曲があるときだけ、置き換える前に確認（「置き換える／やめる」。やめたら Claude へ「断られた・何もしていない」と返す）。Windows（`AiChat.cs` の `ConfirmReplaceAsync`）・Mac/iOS（`AiChat.swift` の `confirmReplace`、Mac は NSAlert、iOS は UIAlertController）に入れた。Windows・Mac はビルド通過、画面での確認は未。iOS 側のコンパイルは未確認。**Android と Linux は未実装**（Android は Java が無くコンパイルできない／Linux は ai_chat.rs が GTK・Qt 共通で確認の口が無い）。次のセッションで: Android（`AiTools.kt` の `play`）と Linux に同じ確認を足す。

統計（フェーズ 4、Windows）を入れた: `Wave.Core/Stats/ListenStats.cs`（集計）・`Wave.App/Services/ListenStore.cs`（端末内の保存）・`Views/StatsPage`・`PlayerService.cs` の記録・アカウントのメニューの「統計」・SPEC に（仮）。試験 3 件通過、ビルド通過。画面の見た目は未確認。統計は YouTube Music の再生履歴も取り込む（窓口は直近約 200 曲で続きが無いと分かった。裏で 3 時間おきに取り込み、古い期間は Google Takeout の JSON を統計ページのボタンで取り込む。`TakeoutImport.cs`。ボタンの実機の確認は未）（`Wave.Core/Stats/HistoryImport.cs`。試験 5 件通過。実際の履歴の取り込み件数は wave.log の「stats history import added=」で見る。未確認）。Spotify の履歴（拡張版 96,275 件＋通常版の直近 1 年。両方取り込んで重なりを除き 96,210 件）を to-fu の聴取ログに取り込み済み（listens.json は約 30MB。毎回全体を書き直すので、同期の前に SQLite などの追記向けの保存へ移したい）。取り込みの窓（ドラッグ・エクスプローラー）は `StatsPage.xaml.cs` の `OnImportTakeout`、実機の見た目は未確認。残り（フェーズ 5）: 設定の「統計を全消去」と記録の入切のスイッチ、中継の SQLite 化と `stats_*`、他の OS（Mac・Android・Linux）の記録と統計ページ、Spotify 履歴の取り込み。

### 統計ほかを全 OS へ移した（11-30。Mac/iOS・Android・Linux はそれぞれ担当に分けて実装）

- Linux は QML 版（wave-qt）を捨てて GTK 版だけにした（`docs/decisions.md` 2026-11-30）。
- 統計（聴取ログ・期間と日付の範囲・タイル・最長連続の日付・履歴の統合・アートワーク・押して再生・行のメニュー・アーティスト行・YouTube/Takeout/Spotify の取り込み）、ライブラリのソースのプルダウン、play_songs の確認（Android・Linux にも）、再生できない曲で前の曲の音が残る不具合の修正を、Mac/iPhone・Android・Linux に入れた。SPEC の各 OS の項を参照。
- 確かめ: Mac/iOS は `swift build`・iPhone 向けコンパイル・WaveCore の試験（全 317 件）、Android は JDK 21（`~/.local/opt/jdk-21.0.12.1+1`）で `:core:desktopTest`・`compilePhoneDebugKotlin`・`testPhoneDebugUnitTest`・`check_m3e.sh`、Linux は `cargo test`（246+30+11）が通った。**画面の実操作はどの OS も未確認**（Linux は統計ページの全体のスクショだけ）。
- 無い・未実装: 統計の全消去・中継への同期（ADR-0018 の次の段階）。Spotify 移行の突き合わせ結果の取り込みは Windows だけ（他の OS に移行機能が無い）。Android の「前の曲の音が残る」はコード上の確認のみで直していない。統計の曲の行は Mac でも 1 回押すと再生する。
- 次: 各 OS の画面を触って確かめる（本人）、統計のログの保存を SQLite 等へ（Windows は JSON 30MB を毎回書き直す）、中継の SQLite 化と `stats_*` 同期。

### 11-30 夜: Spotify 移行の書き込み区分・交換形式・統計の全消去

- 書き込む区分（Windows）: 出どころ（一致[自動]・Claude で確認・手で選んだ・要確認・読み込んだもの）をチェックで選び、個別は「外す」。確認画面に区分ごとの件数・種類別（プレイリストの曲・高評価・アルバム・アーティスト）の要約を出し、本人が「書き込む」を押した計画だけを書く（`SpotifyTransfer.WriteAsync(plan, origins)`。DEBUG の `transfer-write` も確認画面を出すだけ）。結果は `WriteLog`（区分つき）に記録し、完了画面に区分ごとに出す。既定は「自動・確信度が高い（点 0.85 以上）」と「手で選んだもの」だけ（本人の指示 11-30。確信度が低い一致［AutoLow］・Claude・要確認・読み込みは本人が区分ごとに足す。根拠は decisions.md の 11-30 夜、境目は `TransferOrigins.HighConfidence`。境目 0.85 は本人が了承済み）。YouTube Music への実書き込みは**していない**
- 交換形式 `wave-transfer-matches` 版 1: `TransferExchange.Export/Import`、見直しの「突き合わせ結果を書き出す／読み込む」、開発用 `transfer-export <path>`・`transfer-import <path>`。スキーマ・`spotify-transfer.json` との対応は `docs/transfer-exchange-design.md`（change-reviewer の指摘は §8 に反映）。読み込んだ結果は既定で書かず統計にも使わない
- テスト: Core 361 件通過（to-fu）。実データ 7933 件の書き出しを確認（自動 7573・Claude 5・手 30・要確認 325）、確認画面のスクショ確認。書き込みボタンは押していない
- 統計の全消去: Windows・Android・Linux・Mac・iPhone の設定に入れた（Windows・Android に聴いた記録の入切も）。Android は compile・M3E 検査、Mac/iPhone は swift build・iPhone 向けコンパイル、Linux は cargo check を通した。画面の実操作は未確認
- Android「前の曲の音が残る」: ExoPlayer はエラー時に IDLE になり前の音を保持しないので、コード上は直す所が無いと再確認（実機未確認）
- 実装後の独立レビュー（change-reviewer）の指摘を直した: 書き込みボタンは選んでいない区分に書けるものがあれば押せる／読み込みは外した項目を保ち「見つからない」に候補を選ばず壊れた JSON は黙って error を返す／プレイリストの曲は書いた分から記録／Claude が選び直したら読み込みの印を外す／書き出しの origin は読み込んだものを imported にして元を importedOrigin に分ける。Core 試験 364 件通過
- appshelf: Windows・Android・時計・Linux x86_64・macOS・iOS を載せた（11-30 11:xx。Linux aarch64 は cramgent に ssh が通らず未）
- 残り: 他の OS に書き込み区分・交換形式（Windows だけに移行機能がある）、中継の SQLite 化と `stats_*` 同期、listens.json の SQLite 化

### 11-30 深夜: 中継の SQLite 化と統計の同期（ADR-0018 の 2〜4。セッション 6a2f1412）

設計は `docs/relay-sqlite-stats-design.md`（change-reviewer の指摘 16 点の反映は §7）、決定は `docs/decisions.md` の 2026-11-30。
- 中継: 保存を SQLite（WAL）に。JSON は初回に自動で移す。`stats_get/put/ok/conflict/stats` と入口の上限。`./gradlew :relay:test :handoff-protocol:desktopTest` 通過。**本番の中継は入れ替えていない**（確認一覧）。sqlite-jdbc が alpine で動くかは入れ替え時に確かめる
- Windows: `Wave.Core/Stats/ListenDb.cs`（SQLite）・`Wave.Core/Connect/StatsSync.cs`・`ConnectClient.AttachStats`。設定に「聴取ログをほかの端末と同期」。Core 試験 376 件通過、App のビルド通過、to-fu で listens.json（30MB）→ listens.db の移行を確認、appshelf に載せた。**実際の中継との通信は未確認**（中継が古いので。偽の中継での 2 端末の試験は通過）。画面（設定のスイッチ・統計ページ）は未確認
- 未実装（次）: Mac/iPhone・Android・Linux の StatsSync と聴取ログの保存形式（今は jsonl の追記。同期の塊の形は `StatsBody`＝`{v, month, entries[]}`、`Chunk`・版・置き換えの決まりは StatsSync.cs と設計メモ）、`kotlin.json`/`csharp.json` の互換データに stats を足す、複数グループの実行時の扱い・招待・IP ごとの回数、外した端末の塊の削除、古い月の集計への畳み込み
- 注意: 中継のメッセージは Kotlin（handoff-protocol）・C#（RelayV2.cs）にだけ stats がある。Swift（RelayV2.swift）は未

### 11-30 夜: 他の OS の統計の同期（StatsSync）と互換データ（セッション 9c51c3）

- Mac/iPhone（870af116）・Android（9e4a662a・c1eae856）・Linux（bc6dba3a）に、聴取ログの SQLite 化（`listens`・`remote_listens`・`sync_state`・`meta`。jsonl は初回に移して `.migrated`）と StatsSync（Windows と同じ決まり）を入れた。設定に「聴取ログをほかの端末と同期」（既定は入）。全消去は空の塊で版を進める
- 互換: `kotlin.json`・`csharp.json` に stats の命令 10 種と stats の doc を足し、C#（377）・Kotlin・Swift（InteropTests 9）・Rust（interop 8）が互いの成果物を開ける（ce5f70ed）。C# StatsSync の conflict（latest 無し）で書き直しを積まない不具合も直した
- 試験: Mac `swift test` 341＋iPhone 向けコンパイル、Android `:handoff-protocol:desktopTest` 66・`:relay:test` 88（StatsSyncSimulationTest は本物の HouseholdStore で 2 端末）・`:core:desktopTest` 344・`testPhoneDebugUnitTest` 115・m3e 検査、Linux `cargo test --workspace` 通過。**実際の中継への接続と、設定・統計ページの実操作は未確認**（本番の中継は未入れ替え）
- appshelf: Android・時計・Linux x86_64・macOS・iOS は 20261130-12xx（11-30 夜、commit 3ee0806d）、Windows は 20261130-124617 に載せた（Linux aarch64 は ssh が通らず未）
- 済み（11-30 深夜）: アプリ終了前の書き出し（Windows＝MainWindow.Closed、Mac＝applicationWillTerminate、iPhone＝裏へ回るとき、Linux＝GTK の close_request、Android＝onActivityStopped で元から）と、他端末の塊が届いたとき統計ページを読み直す（Windows＝`ConnectService.StatsRemoteChanged`、Mac/iPhone＝通知 `ConnectWorker.statsRemoteChanged`＋`StatsModel.remoteChanged`、Linux＝`Connect::on_stats_changed`）。試験: Windows `FlushBeforeExit…`（StatsSync 7 件通過）、Mac `StatsSyncTests` 10 件、Linux `flush_before_exit…`。実機の操作は未確認
- appshelf（11-30 12:5x、commit 86d46059）: Android・時計・iOS・macOS・Windows・Linux x86_64 を載せた（Linux aarch64 は ssh が通らず未）
- 未実装（全 OS 共通の穴）: Android は中継を画面が前面の間だけつなぐので、裏で聴いた分は次に開いたときに書く

### 11-30 夜: オフライン時の再生・ダウンロードの取りこぼし（本人の不具合報告。経緯は decisions.md 2026-11-30）

- 直した（commit f05194b6・以降）: Android の通信判定に VALIDATED、通信の失敗で取った曲へ進む、通信が無いときは取ってあるページを通信せず出す、起動直後の目録、1曲の失敗が後ろを止めない（`DownloadPlan.next`）、空の読み直し・一部失敗の選び直しで消さない（Android・Windows・Mac・Linux）、通信が無いとき再生ボタンが中継を待たない（Android・Windows・Mac）。core 試験・Android 単体試験・Mac/Windows のビルドは通過。
- **実機の通しの確認（ネットワーク遮断）は未**: Fold 7 は無線 adb なので、遮断で adb が切れる。本人が機内モード・外へ出られない Wi-Fi で、取った曲の再生・取ったプレイリスト/アルバムのページ・通知の再生ボタンを確かめる。ログの見分け: `playback error ... reason=Network` の後に `offline skip`、`connect-v2 play button waited outcome=Unreachable` が出なくなること。
- 残り: ジャケットの端末保存（原因 C）、Mac/iPhone の NWPath 判定、Linux の再生ボタン（connect.rs）と「取っていない曲を飛ばす」。
- appshelf に載せた（下の注意を参照。結果は shelf のログ）。push はしていない（夜間モード。朝の確認一覧）。

### 11-30 夜（セッション 4d2eae19）: 実機の画面確認の試み（確認一覧の「実機で確かめる」項目）

機械の区別: mac-computer の Mac＝家の常時接続の Mac（Reiyas-Air、バッテリー1%）。cramshell＝本人が持ち歩く MacBook（ここからは触れない）。cramgent＝cramshell の omarchy（ssh が通らない）。
- Windows（to-fu、最新 598c596d を build・起動）: 開発命令 `stats` で統計ページが開き、期間チップ・タイル（3595 plays / 182 h / 2842 songs / 9/213 日）・上位の曲・最長連続の日付・取り込みボタンが描画されることを画面で確認。ただし to-fu は本人の画面で他のセッションも操作しており、mcp のクリックが画面に届かず（実カーソルが動かない）、期間チップ・行のメニュー・取り込み窓・設定スイッチの押す操作は確かめられなかった。`win.sh uia` は Wave.App の MainWindowHandle が 0 で「no window」になる
- 家の Mac（Reiyas-Air）: `mac.sh run` で最新を組み起動できた。右上のアカウントのメニューは開くが、ポップアップが別窓で、押す前に閉じてしまい「Stats & history」を開けなかった（背景クリック・キー送りとも）。統計ページの実操作は未確認。DebugCommands に統計へ移る命令は無い（足すと確かめやすい）
- 追加（指示の型で再試行）: to-fu の画面の撮影が途中から 1025x577 の領域に縮み（実画面の倍率が変わった）、撮る→押す→撮るで期間チップを 3 回押しても変わらなかった（`computer_find_element` は Cua Driver では使えない）。1 回目のクリックで wave が前面に出ただけ。取りこぼしの原因は未特定（倍率の違いか、本人の実カーソルとの競合か）。本人が to-fu の前にいない時間に、画面の倍率を確定してから再試行する
- 11-30 夜（to-fu の画面サーバー修正後に再試行、Windows＝to-fu で確認）: 統計ページの期間チップ（7日・30日・1年・全期間）、Custom range（日付ピッカーで集計が変わる）、行の「⋯」メニュー、「Import history」窓（ドラッグ欄・Explorer ボタン）、設定のスイッチ（窓を閉じても再生を続ける・記録・同期）が画面の操作で動くことを確認。クリックの反映は約 1 秒遅れる（撮る前に待つ）。窓を閉じても再生を続ける設定: 入にして × で、ログ `window hidden keepPlaying=True`・プロセス残り・通知「wave is playing in the background」・再生継続を確認（通知を押して戻す操作は、通知が消えていて未確認。`window-show` で戻した）。切にして × するとプロセスが終了する。終了前の書き出し（FlushStatsForExit）はログに行が無く、書き出しの中身は未確認。Mac・Linux・iPhone は未
- 未着手: PinP の Mac・Linux GTK、窓を閉じても再生を続ける設定の Mac、iPhone（実機が要る）、cramshell が要るもの

## 次のセッションが最初にやること（11-30 時点）

1. push は本人の決まりで止まる理由にしない（5a6dc1e5 まで 11-30 に push 済み。以降の commit は区切りで push してよい）
2. 中継の入れ替えを本人が決めたら実施（確認一覧。入れ替え後に Windows の同期を実中継で確かめる: wave.log と `listens.db` の `sync_state`）
3. （済み 11-30 夜〜深夜）他の OS の StatsSync・互換データ・終了前の書き出し・届いたときの更新。次は中継を入れ替えた後の実接続での確認と、Android の裏の同期
4. 本人が各 OS の統計ページ・設定スイッチ・取り込み窓・ソース切替・play_songs を触って出した不具合を直す
5. 新しい版を作ったら appshelf に載せる（Windows は 11-30 に載せ済み）

## 次にやること（Spotify から移す・AI 識別。再生画面の要望と並行）

1. AI コンテンツの識別（本人の了承済みの方針は上の「どこまで」）。最初の確認: AI ラベルが付いた YouTube Music の曲の応答に表示が入っているかを調べる（本人が曲を教えるか、自分で探す。ログインしない通信と、必要ならログイン済みの応答）。Spotify の API・ZIP に AI クレジットがあるかも調べる。結果を見て `SPEC.md` に仕様（確定／仮）を書き、実装は本人の了承の後
2. 案 2 の残り: 同じ題の別項目の ID を候補に足す（一致にはせず候補だけ）
3. 案 3 の残り: 曲の項目にも 2 本目の検索語を使う（アルバムだけ入れた）。案 5: 曲の検索の上位 20 件まで見る
4. 件数の変化は `transfer-rematch-unsure`（引数 `album` でアルバムだけ）で数え、本人へ報告する。書き込みはしない

## 本人の判断待ち（確認一覧にもある）

- ミニプレーヤー（A に戻した版、appshelf 20261127-151928）の実機の感想待ち

- YouTube Music へ書き込むか。要確認を見直してから書くか、一致だけを先に書くか
- Windows 機から中継への転送を常に張るか。to-fu の 127.0.0.1:18798 から家の PC の 8797 への `ssh -R`。11-22 17:00 に切れた（ssh が 255 で終わった）。「Claude で探す」を使う前に `ssh -N -R 18798:127.0.0.1:8797 <to-fu>` を張り直す
- Spotify のアカウントデータの ZIP が届いたら、ZIP の読み込みを試す

## 注意

- 11-30 夜（このセッション fab1e611）: 書き込みの既定を絞り、Windows を appshelf 20261130-121428 に載せた。残りは他の OS の StatsSync など（下の次にやること 3）
- 11-30 夜: 次セッション wave-2（herdr）が ADR-0018 の中継 SQLite 化・stats_* 同期・listens.json の追記向け保存を進めている。重ならないよう、まずそちらの commit を確認する
- 裏で動かしている作業は無い（このセッション分）。to-fu のアプリは起動したまま（突き合わせは終わっている）。to-fu の MCP（画面操作）は途中で切れたが、`scripts/win.sh`（ssh）は使えた
- 未 commit の変更は無い（11-30 の引き継ぎ時点も clean）
- YouTube Music へ書き込む前に、必ず本人に見直しの一覧を見せる
- push は止まる理由にしない（本人の決まり 11-30）。YouTube Music への書き込みだけは本人が確認画面で押したときだけ
- Extended Streaming History（~/Downloads/spotify-extended-history/）には ip_addr が入っている。リポジトリに入れない
- 開発用の命令:
  - `transfer-rematch-unsure`: 要確認と見つからないだけを突き合わせ直す
  - `transfer-ai N`: 先頭の N 件を Claude で探す
  - `transfer-aliases`: 学んだ名前の組を出す
  - `transfer-pace 間ms 件数 休む秒`: 突き合わせの速さを変える
