# wave

YouTube Music の自作クライアント。いまは Android のスマホと時計（Jetpack Compose）・Windows（WinUI 3）・macOS と iPhone（SwiftUI）が対象。Android のコアは Kotlin Multiplatform で書き、Windows は C#、macOS・iPhone は Swift へ移したコアを持つ（端末の連携はどれもバイト単位で互換）。iPad は今は対象にしない。

今どう動くべきかは [SPEC.md](SPEC.md)、判断の理由は [docs/decisions.md](docs/decisions.md) にある。

InnerTube との通信には [innertubex](https://github.com/MetrolistGroup/innertubex)（GPL-3.0）を使う。

## 構成

| モジュール | 内容 |
|---|---|
| `core` | 共有コア（KMP: Android + desktop JVM）。desktop ターゲットは、ホスト上でテストを速く回すために置いている |
| `androidApp` | Android アプリ（Compose）。flavor でスマホ（`phone`、Material 3 Expressive）と時計（`wear`、Wear OS の Material 3）を組む。共通の部品は `src/main`、画面はそれぞれの flavor に置く |
| `handoff-protocol` | 端末の連携の形式と暗号（KMP: Android + desktop JVM）。中継とアプリの両方から使うので、innertubex・Android の API に依存しない。Connect v2（グループの鎖・SealedDoc・HPKE・ペアリング・ライブラリの同期）と、キューのスナップショットの形が入っている |
| `relay` | 端末の連携の中継（Kotlin/JVM のサーバー）。暗号文を振り分けてグループの最新の状態を預かるだけで、中身・曲・アカウントは読めない。自宅に置き、tailnet の中だけに出す。v2 だけで動く（運用は [docs/connect-v2-operations.md](docs/connect-v2-operations.md)） |
| `windows/` | Windows 版（WinUI 3、C#）。`Wave.Core` は Android のコアを C# で書き直したもの、`Wave.App` が画面、`Wave.Core.Tests` がテスト（Android と同じ fixture を使う）。試作の扱いで、どこかで作り直す前提 |
| `mac/` | macOS 版と iPhone 版（SwiftUI、`swift build` で組む）。下の「macOS・iPhone」を参照 |
| `linux/` | Linux 版（Rust）。`wave-core` が中身（InnerTube・再生の URL・連携など）、`wave-desktop` が画面に依らない部分（再生・キーリング・MPRIS など）、`wave-gtk` が GTK4・libadwaita の画面、`wave-qt` が QML（Qt Quick ＋ Material）の画面。下の「Linux」を参照 |
| `ai` | 「Claude に聞く」のシステムプロンプトと道具の定義（`agent.json`。4つの OS が同じファイルをアプリに入れる）。中継は別のリポジトリの汎用の中継 ai-bridge（[tools/ai-bridge/README.md](tools/ai-bridge/README.md)） |

設計の決定は `docs/adr/` にある。

## ビルド

必要なもの:

- JDK 21（Android Studio 同梱の JBR でよい）
- Android SDK Platform 37（innertubex が compileSdk 37 を要求する）

```sh
export JAVA_HOME=/opt/android-studio/jbr   # 環境に合わせる
./gradlew :core:desktopTest :androidApp:assembleDebug
```

依存は `gradle/verification-metadata.xml` の sha256 で検証する。依存を変えたら、次のコマンドで更新し、差分を確認してからコミットする。

```sh
# help だけではビルド時にしか取得しない依存（aapt2 など）が記録されないので、実際のタスクを流す
./gradlew --write-verification-metadata sha256 :core:desktopTest :androidApp:assembleDebug
```

commonMain に JVM・Android 専用の API が混ざっていないかは、次で確かめる（今のターゲットはどちらも JVM なので、ビルドでは気づけない）。

```sh
scripts/check-common-main.sh
```

## 時計（Wear OS）

`./gradlew :androidApp:assembleWearDebug` で時計版（`androidApp-wear-debug.apk`）を組む。スマホ版と同じ applicationId・同じ署名で配る（時計とスマホの間の Data Layer に要る）。

- ログインはスマホから受け取る（時計で「スマホに頼む」→ スマホに出た番号を見比べて「送る」。[ADR-0011](docs/adr/0011-watch-login-transfer.md)）
- スマホの再生の操作・時計とスマホの間の受け渡し・Claude への頼みは、Data Layer でスマホを通す（時計は tailnet の中継に届かない）
- 確かめは to-fu の Wear OS エミュレーターで行う（`scripts/watch.sh`）。時計でできないことは [docs/wear.md](docs/wear.md) にまとめた
- 基本操作のテスト: `python3 scripts/watch_smoke.py`（ログインした時計のエミュレーターで、検索・アーティスト・プレイリスト・再生・ベゼルの音量・曲送り・一時停止と再開・プレイリストへの追加と削除を流す。アカウントには確かめ用のプレイリストを作って消すことだけを書き込む）

## macOS・iPhone

`mac/` に macOS 版と iPhone 版（SwiftUI、macOS 15・iOS 18 以降）がある。Mac の画面と機能は Windows 版（`windows/`）と、iPhone は Android 版と同じにする。`WaveCore` は Windows の Wave.Core を Swift へ移したもの（端末の連携は Android・Windows とバイト単位で互換）。アプリは `Sources/Wave` の1つで、`Shared`（再生・ライブラリ・連携など）を両方で使い、`Mac`・`iOS` の画面をそれぞれの OS で組む。ウィジェット（`Sources/WaveWidget`）は両方にある。

組むのは Mac（`ssh mac`、Xcode）で、この機械からは `mac/scripts/mac.sh` で送って組む。

```sh
mac/scripts/mac.sh test     # WaveCore のテスト
mac/scripts/mac.sh run      # wave.app を組み、Apple Development の証明書で署名して起動する（開発用の命令を入れて組む）
mac/scripts/mac.sh cmd "search 米津玄師" "now"   # 開発用の命令を送る（Sources/Wave/Mac/Support/DebugCommands.swift）
mac/scripts/mac.sh log      # アプリのログ（~/Library/Application Support/wave/wave.log）
mac/scripts/mac.sh app      # 配る版（開発用の命令なし）の wave.app を組む
mac/scripts/mac.sh ios-ipa  # iPhone 版の wave.ipa を組んで、この機械の build/wave.ipa に持ってくる
```

- iPhone へは、Sideloadly などで本人の Apple ID で署名し直して入れる（無料の Apple ID だと7日で入れ直しが要る）。iPhone の「デベロッパモード」をオンにし、「VPN とデバイス管理」で自分の Apple ID を信頼する
- Xcode のプロジェクトは使わず `swift build` で組む。ウィジェットのボタンなどの App Intents の一覧（`Metadata.appintents`）は Xcode が作るものなので、組み立ての中で `appintentsmetadataprocessor` を直に呼んで作る
- 連携の中継の宛先は、組むときにこの機械の `local.properties`（`wave.relayV2Url`・`wave.relayV2Host`）から Info.plist に書き込む（Android と同じ）。Mac は設定ファイルにあればそちらを使う
- Mac 版はメニューバーに再生中の曲を出す（押すと操作の窓、右クリックで再生・一時停止、2本指で横に払うと曲送り、縦に払うと音量）

- 署名は Mac の画面側のターミナルで行う（`scripts/sign.command`。ssh からはログインキーチェーンが閉じていて署名できない）。Team ID の付いた署名にしておくと、組み直してもキーチェーンに保存したログイン情報をそのまま読める
- ログイン情報は macOS のキーチェーン（このユーザー・この Mac だけ）に保存する。Windows の DPAPI に当たる
- 再生は AVPlayer。署名付きの URL は渡さず、アプリの中の受け口（127.0.0.1 の LocalMediaServer）から HLS として渡し、求められた範囲をアプリが取って返す。目次が読めない形式と MV は仮の URL（`wave-media://`）で同じことをする

## Linux

`linux/` は Rust の cargo のワークスペース。画面は2つあり、同じ中身（`wave-desktop`）を使う別々の実行ファイルにしている（GTK と Qt を1つの実行ファイルにリンクすると、使わない方まで読み込まれるため）。

| 実行ファイル | 画面 | 向く机 |
|---|---|---|
| `wave-gtk` | GTK4 ＋ libadwaita | GNOME |
| `wave-qt` | Qt Quick ＋ Material（Rust の中身は cxx-qt で QML に渡す）。Omarchy の `colors.toml` を見張って色を、Hyprland の `decoration:rounding` で角の丸みを合わせる | Omarchy（Hyprland）・KDE など |
| `wave`（`scripts/wave`） | 選び役。`WAVE_UI=gtk\|qt` があればそれ、QML 版が入っていて `XDG_CURRENT_DESKTOP` に GNOME が無ければ QML 版、ほかは GTK 版（選んだ方が無ければもう一方） | ランチャーの項目はこれを開く |

入れ方（自分のホームの `~/.local` に入れる）:

```sh
cd linux
scripts/install.sh                 # 本体: wave-gtk・選び役 wave・ランチャーの項目・アイコン（GTK4・libadwaita・WebKitGTK・GStreamer が要る）
scripts/install.sh --qt            # QML 版 wave-qt（qt6-base・qt6-declarative が要る。本体も入れておく）
scripts/install.sh --uninstall-qt  # QML 版だけ外す（選び役は GTK 版に戻る）
scripts/install.sh --uninstall     # 全部外す（キーリングのログインは残す）
```

- 何も指さない `cargo build`・`cargo test` は `wave-core`・`wave-desktop`・`wave-gtk` だけを組む。`wave-qt` は Qt の開発用ファイルがある機械で `cargo build -p wave-qt`（この Fedora には無いので、Omarchy の cramgent で組む）
- QML 版の映像（MV）は GStreamer の appsink で受け取った絵を自分で描く（qml6glsink は GPU の描き方でしか映らないため）
- QML 版にはアプリの中のログインの窓（WebKitGTK）が無いので、「ログイン」は `wave-gtk --login`（ログインの窓だけを開き、キーリングに保存したら閉じる）を開く。「ブラウザのログインを使う」はどちらの画面にもある
- 見た目の確かめ: GTK 版は `scripts/shot.sh`（見えない mutter の中）、QML 版は `scripts/shot-qt.sh 出力.png [テーマ名] [待つミリ秒]`（offscreen・software の描き方で開いて grabWindow。人の画面のセッションにつながず、一時的な設定の場所・キーリングを読まない・自分だけの D-Bus で動かすので、人の機械でも触らない）
- 選び役の確かめ: `scripts/test-chooser.sh`

## Discord に再生中の曲を出す（Windows・macOS）

PC 版（Windows・macOS）は、同じ PC で動いている Discord のアプリ（ローカルの IPC）を通して、Discord のプロフィールに「wave を聴いています」と曲名・アーティスト・ジャケット・残り時間を出せる。既定はオフ。

1. [Discord Developer Portal](https://discord.com/developers/applications) で「New Application」を押し、名前を **wave** にして作る（この名前が「〜を聴いています」に出る）
2. 「General Information」の **Application ID** をコピーする
3. wave の設定 →「Discord」で「Discord に再生中の曲を出す」をオンにし、Application ID を貼る（`settings.json` の `DiscordPresence`・`DiscordClientId`（Windows）／`discordPresence`・`discordClientId`（macOS）に入る）

- Discord のアプリが後から起動しても、15 秒おきにつなぎ直す。一時停止すると消える
- グループのほかの端末（スマホなど）で鳴らしていて、PC の wave がそれを映しているときは、その曲も出す（画像の上の文字に「〜で再生中」と出る）。スマホの Discord には、ほかのアプリが状態を出す手段が無いため
- 送るのは曲が変わった・再生／一時停止・シークのときだけ（シークは 15 秒に 1 回まで）

## 認証情報の扱い

ログインは WebView で Google にサインインし、music.youtube.com の cookie を端末の中だけに暗号化して保存する。
何を守り、何を守らないかは [ADR-0002](docs/adr/0002-webview-login-and-threat-model.md) を参照。

debug ビルドでは、WebView のリモートデバッグ（chrome://inspect）とデバッガの接続を止められない。
実際のアカウントでログインしている間は、DevTools・デバッガ・App Inspection を接続しないこと。

## ライセンス

GPL-3.0。全文は [LICENSE](LICENSE) を参照。
