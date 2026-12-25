# wave

> **Unofficial. Use at your own risk.** wave is not affiliated with or endorsed by YouTube, Google, or Apple. It reads YouTube Music / YouTube in ways outside YouTube's Terms of Service (for example, it extracts streams with your own logged-in session). Your account could be restricted. Use it only with your own account and accept the risk yourself. Your credentials and cookies stay on your device: they are never sent to any server of ours and are never stored in this repository.
>
> **非公式・自己責任。** wave は YouTube・Google・Apple とは無関係で、公認も受けていません。YouTube の利用規約の外にある方法（ご自身のログイン済みセッションでストリームを取り出すなど）を使います。アカウントに制限がかかる可能性があります。ご自身のアカウントで、自己責任でお使いください。認証情報と cookie は端末の中にだけ置き、外へは送らず、このリポジトリにも入れません。

YouTube Music の自作クライアント。いまは Android のスマホと時計（Jetpack Compose）・Windows（WinUI 3）・macOS と iPhone（SwiftUI）・Linux（GTK4・libadwaita）が対象。Android のコアは Kotlin Multiplatform で書き、Windows は C#、macOS・iPhone は Swift、Linux は Rust へ移したコアを持つ（端末の連携はどれもバイト単位で互換）。iPad は今は対象にしない。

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
| `linux/` | Linux 版（Rust）。`wave-core` が中身（InnerTube・再生の URL・連携など）、`wave-desktop` が画面に依らない部分（再生・キーリング・MPRIS など）、`wave-gtk` が GTK4・libadwaita の画面。下の「Linux」を参照 |
| `ai` | 「AI に聞く」のシステムプロンプトと道具の定義（`agent.json`。4つの OS が同じファイルをアプリに入れる）。中継は別のリポジトリの汎用の中継 ai-bridge（[tools/ai-bridge/README.md](tools/ai-bridge/README.md)） |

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
- スマホの再生の操作・時計とスマホの間の受け渡し・AI への頼みは、Data Layer でスマホを通す（時計は tailnet の中継に届かない）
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

`linux/` は Rust の cargo のワークスペース（`wave-core`・`wave-desktop`・`wave-gtk`）。画面は GTK4 ＋ libadwaita の `wave-gtk` だけ（以前あった QML 版 `wave-qt` は 2026-11-30 に捨てた）。起動の入口 `wave`（`scripts/wave`）は `wave-gtk` に置き換わるだけの小さな入口で、ランチャーの項目はこれを開く。

### GitHub Releases からインストール（推奨・x86_64）

配布バイナリは **x86_64** 向けです（aarch64 や古いディストリビューションでは下の「ソースからビルド」を使ってください）。ランタイム要件は GTK 4.18 以上・libadwaita 1.7 以上・WebKitGTK 6.0・GStreamer 1.0・glibc 2.39 以上です（目安: Arch Linux / Fedora 42 以降 / Debian 13 以降 / Ubuntu 25.04 以降）。

1. 必要なランタイムパッケージを入れます（Secret Service 対応のキーリングは `gnome-keyring` 以外でも可）。

   **Arch Linux**

   ```sh
   sudo pacman -S gtk4 libadwaita webkitgtk-6.0 gstreamer gst-plugins-base gst-plugins-good gst-plugins-bad gst-plugins-ugly gst-libav libsecret gnome-keyring
   ```

   **Fedora**

   ```sh
   sudo dnf install gtk4 libadwaita webkitgtk6.0 gstreamer1 gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-plugins-bad-free gstreamer1-plugin-libav libsecret gnome-keyring
   ```

   **Debian 13+ / Ubuntu 25.04+**

   ```sh
   sudo apt install libgtk-4-1 libadwaita-1-0 libwebkitgtk-6.0-4 gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav libsecret-1-0 gnome-keyring
   ```

   > MV の映像表示を使う場合は、任意で Arch `gst-plugin-gtk4` / Fedora `gstreamer1-plugin-gtk4` / Debian・Ubuntu `gstreamer1.0-gtk4` を追加してください。最小構成の Debian/Ubuntu で音が出ない場合は `gstreamer1.0-pipewire` または `gstreamer1.0-pulseaudio` を追加してください。

2. [GitHub Releases](https://github.com/MoomA-0750/wave/releases) から `wave-linux-x86_64.tar.gz` と `.sha256` をダウンロードし、展開して `./install.sh` を実行します（自分のホームの `~/.local` に入ります）。

   ```sh
   curl -LO https://github.com/MoomA-0750/wave/releases/latest/download/wave-linux-x86_64.tar.gz
   curl -LO https://github.com/MoomA-0750/wave/releases/latest/download/wave-linux-x86_64.tar.gz.sha256
   sha256sum -c wave-linux-x86_64.tar.gz.sha256
   tar -xzf wave-linux-x86_64.tar.gz
   cd wave-linux-x86_64
   ./install.sh
   ```

3. 起動します。ランチャー（GNOME・Walker・fuzzel など）から **wave** を開けます。端末から `wave` で起動したい場合、`~/.local/bin` が `PATH` に入っていなければ `~/.bashrc` や `~/.zshrc` に次を追加してください。

   ```sh
   export PATH="$HOME/.local/bin:$PATH"
   ```

アンインストール（展開ディレクトリを消した場合は、再展開して実行するか `~/.local/bin/{wave,wave-gtk}`・`~/.local/share/applications/xyz.mooma0750.wave.desktop`・`~/.local/share/icons/hicolor/256x256/apps/xyz.mooma0750.wave.png` を削除してください。キーリングのログイン情報は残ります）:

```sh
./install.sh --uninstall
```

### ソースからビルドしてインストール（開発向け・aarch64 等）

Rust（`cargo`）・C コンパイラ・`pkg-config` と、`gtk4`・`libadwaita`・`webkitgtk-6.0`・`libsoup3`・`gstreamer`・`gstreamer-plugins-base` の開発パッケージ（`-devel` / `-dev` 等）および上記の実行時プラグインを用意して、次を実行します。

```sh
cd linux
scripts/install.sh              # wave-gtk・入口 wave・ランチャーの項目・アイコンを ~/.local に入れる
scripts/install.sh --uninstall  # 外す（キーリングのログインは残す。以前入れた wave-qt があればそれも外す）
```

- Release 配布アーカイブを作る（リポジトリのルートで実行）: `scripts/linux-release.sh`（出力は `build/linux-release/`）
- 見た目の確かめ（`linux/` の中で実行）: `scripts/shot.sh`（見えない mutter の中）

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
