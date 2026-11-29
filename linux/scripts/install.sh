#!/usr/bin/env bash
# wave の Linux 版（GTK 版）を自分のホーム（~/.local）に入れる。ランチャーに wave が1つ出る。
#   scripts/install.sh                入れる・入れ直す（wave-gtk・起動の入口 wave・ランチャーの項目・アイコン）
#   scripts/install.sh --uninstall    外す（キーリングのログインは残す。以前入れた QML 版 wave-qt があれば、それも外す）
set -euo pipefail
cd "$(dirname "$0")/.."
bin_dir="$HOME/.local/bin"
desktop="$HOME/.local/share/applications/xyz.mooma0750.wave.desktop"
icon="$HOME/.local/share/icons/hicolor/256x256/apps/xyz.mooma0750.wave.png"

refresh() {
    update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
    gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
}

case "${1:-}" in
    --uninstall)
        rm -f "$bin_dir/wave" "$bin_dir/wave-gtk" "$bin_dir/wave-qt" "$desktop" "$icon"
        refresh
        echo "removed"
        ;;
    "")
        cargo build --release -p wave-gtk
        install -Dm755 target/release/wave-gtk "$bin_dir/wave-gtk"
        install -Dm755 scripts/wave "$bin_dir/wave"
        # ランチャーから PATH を頼らずに開けるよう、入れた場所を書き込む
        install -d "$(dirname "$desktop")"
        sed "s|^Exec=wave|Exec=$bin_dir/wave|" data/xyz.mooma0750.wave.desktop > "$desktop"
        # アイコンは Windows 版と同じ絵
        install -Dm644 ../windows/Wave.App/Assets/wave.png "$icon"
        refresh
        echo "installed: $bin_dir/wave・$bin_dir/wave-gtk"
        ;;
    *)
        echo "使い方: scripts/install.sh [--uninstall]" >&2
        exit 2
        ;;
esac
