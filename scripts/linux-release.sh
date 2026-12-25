#!/usr/bin/env bash
# wave Linux 版（GTK4・libadwaita）の配布アーカイブ（tar.gz と .sha256）を作って安全点検する。
#
# 使い方:
#   scripts/linux-release.sh [--out-dir <dir>] [--arch <arch>] [--skip-build] [--skip-strip] [--bin <path>]
#
# 出力:
#   <out-dir>/wave-linux-<arch>.tar.gz
#   <out-dir>/wave-linux-<arch>.tar.gz.sha256
set -euo pipefail

REPO=$(cd "$(dirname "$0")/.." && pwd)
out_dir="$REPO/build/linux-release"
arch=$(uname -m)
skip_build=0
skip_strip=0
bin_path=""

need_arg() {
  if [ "$1" -lt 2 ] || [ -z "${2:-}" ]; then
    echo "中止: $3 に値が必要です" >&2
    exit 2
  fi
}

while [ $# -gt 0 ]; do
  case "$1" in
    --out-dir) need_arg $# "${2:-}" "$1"; out_dir=$2; shift 2 ;;
    --arch) need_arg $# "${2:-}" "$1"; arch=$2; shift 2 ;;
    --skip-build) skip_build=1; shift ;;
    --skip-strip) skip_strip=1; shift ;;
    --bin) need_arg $# "${2:-}" "$1"; bin_path=$2; shift 2 ;;
    -h|--help)
      sed -n '2,9p' "$0"
      exit 0
      ;;
    *)
      echo "不明な引数: $1" >&2
      sed -n '2,9p' "$0" >&2
      exit 2
      ;;
  esac
done

case "$arch" in
  *[!A-Za-z0-9_.-]*|""|.*|*..*)
    echo "中止: 不正なアーキテクチャ名です: $arch" >&2
    exit 2
    ;;
  x86_64|aarch64) ;;
  *) echo "注意: 未確認のアーキテクチャです: $arch" >&2 ;;
esac

if [ "$skip_build" -eq 0 ]; then
  export PATH="$HOME/.cargo/bin:$PATH"
  # バイナリにビルド機のホームディレクトリやリポジトリ絶対パスを埋め込まない
  # （Cargo の RUSTFLAGS/CFLAGS は空白区切りのため、パスに空白が無いことを確かめる）
  for p in "$HOME" "$REPO" "${CARGO_HOME:-}"; do
    case "$p" in
      *" "*) echo "中止: ビルドパスに空白が含まれるためリマップできません: $p" >&2; exit 2 ;;
    esac
  done
  remap_rust="--remap-path-prefix=$HOME=/build --remap-path-prefix=$REPO=/src"
  remap_c="-ffile-prefix-map=$REPO=/src -ffile-prefix-map=$HOME=/build"
  if [ -n "${CARGO_HOME:-}" ]; then
    remap_rust="$remap_rust --remap-path-prefix=$CARGO_HOME=/cargo"
    remap_c="$remap_c -ffile-prefix-map=$CARGO_HOME=/cargo"
  fi
  export RUSTFLAGS="$remap_rust ${RUSTFLAGS:-}"
  export CFLAGS="$remap_c ${CFLAGS:-}"
  export CXXFLAGS="$remap_c ${CXXFLAGS:-}"
  (cd "$REPO/linux" && cargo build --locked --release -p wave-gtk)
fi

bin_path=${bin_path:-"$REPO/linux/target/release/wave-gtk"}
if [ ! -f "$bin_path" ]; then
  echo "中止: バイナリが見つかりません: $bin_path" >&2
  exit 1
fi

name="wave-linux-$arch"
mkdir -p "$out_dir"
out_dir=$(cd "$out_dir" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
umask 022
pkg="$work/$name"
mkdir -m 755 -p "$pkg"

install -m755 "$bin_path" "$pkg/wave-gtk"
if [ "$skip_strip" -eq 0 ] && command -v strip >/dev/null 2>&1; then
  strip --strip-unneeded "$pkg/wave-gtk"
fi
install -m755 "$REPO/linux/scripts/wave" "$pkg/wave"
install -m644 "$REPO/linux/data/xyz.mooma0750.wave.desktop" "$pkg/xyz.mooma0750.wave.desktop"
install -m644 "$REPO/windows/Wave.App/Assets/wave.png" "$pkg/wave.png"
install -m644 "$REPO/LICENSE" "$pkg/LICENSE"

cat >"$pkg/install.sh" <<'SH'
#!/usr/bin/env bash
# wave Linux 版（GTK4・libadwaita）を自分のホーム（~/.local）に入れる。ランチャーに wave が 1 つ出る。
#   ./install.sh                入れる・入れ直す（wave-gtk・入口 wave・ランチャーの項目・アイコン）
#   ./install.sh --uninstall    外す（キーリングのログイン情報は残す。以前入れた wave-qt があればそれも外す）
set -euo pipefail
cd "$(dirname "$0")"

bin_dir="$HOME/.local/bin"
desktop="$HOME/.local/share/applications/xyz.mooma0750.wave.desktop"
icon="$HOME/.local/share/icons/hicolor/256x256/apps/xyz.mooma0750.wave.png"

refresh() {
  update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
  gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
}

format_exec_arg() {
  # Desktop Entry 仕様に合わせて Exec の実行パスを安全に整形する（空白・&・|・"・% 等）
  local raw=$1
  raw=${raw//%/%%}
  case "$raw" in
    *[[:space:]\"\`\$\\\&\|\;\<\>\(\)\*\?\[\]\#\~]*)
      raw=${raw//\\/\\\\}
      raw=${raw//\"/\\\"}
      raw=${raw//\`/\\\`}
      raw=${raw//\$/\\\$}
      printf '"%s"' "$raw"
      ;;
    *)
      printf '%s' "$raw"
      ;;
  esac
}

case "${1:-}" in
  --uninstall)
    rm -f "$bin_dir/wave" "$bin_dir/wave-gtk" "$bin_dir/wave-qt" "$desktop" "$icon"
    refresh
    echo "removed"
    ;;
  "")
    install -Dm755 wave-gtk "$bin_dir/wave-gtk"
    install -Dm755 wave "$bin_dir/wave"
    # ランチャーから PATH に頼らず起動できるよう、入れた場所を絶対パスで原子的に書き込む
    install -d "$(dirname "$desktop")"
    exec_path=$(format_exec_arg "$bin_dir/wave")
    tmp_desktop="$desktop.tmp.$$"
    while IFS= read -r line || [ -n "$line" ]; do
      if [ "$line" = "Exec=wave" ]; then
        printf 'Exec=%s\n' "$exec_path"
      else
        printf '%s\n' "$line"
      fi
    done < xyz.mooma0750.wave.desktop > "$tmp_desktop"
    mv -f "$tmp_desktop" "$desktop"
    install -Dm644 wave.png "$icon"
    refresh
    echo "installed: $bin_dir/wave ($bin_dir/wave-gtk)"
    case ":${PATH:-}:" in
      *":$bin_dir:"*) ;;
      *)
        echo "注意: $bin_dir が PATH にありません。端末から wave で起動する場合は次をシェル設定に追加してください:"
        echo "  export PATH=\"\$HOME/.local/bin:\$PATH\""
        ;;
    esac
    ;;
  *)
    echo "使い方: ./install.sh [--uninstall]" >&2
    exit 2
    ;;
esac
SH
chmod 755 "$pkg/install.sh"

# 公開前の自動安全点検（バイナリの生バイト・同梱テキスト・PNG メタデータ・local.properties の値）
# 個人固有の追加パターンは git 管理外の環境変数 WAVE_AUDIT_DENY_FILE（1行1正規表現）から読み込める
python3 - "$REPO" "$pkg" <<'PY'
import os, pathlib, re, struct, subprocess, sys
from urllib.parse import urlparse

repo = pathlib.Path(sys.argv[1])
pkg = pathlib.Path(sys.argv[2])

patterns = [
    ("local home path", re.compile(r"/home/")),
    ("tailnet domain", re.compile(r"ts\.net", re.I)),
    ("LAN IP", re.compile(r"\b192\.168\.\d+\.\d+\b")),
    ("Tailscale IP", re.compile(r"\b100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.\d+\.\d+\b")),
]

# 実行時ユーザー名が公式識別子以外で混入していないかも点検する（ソースに識別子は書かない）
runtime_user = os.environ.get("USER", "").strip()
if len(runtime_user) >= 4:
    patterns.append(("build username", re.compile(re.escape(runtime_user), re.I)))

deny_file = os.environ.get("WAVE_AUDIT_DENY_FILE", "").strip()
if deny_file:
    df = pathlib.Path(deny_file)
    if not df.is_file():
        print(f"中止: WAVE_AUDIT_DENY_FILE が見つかりません: {df}", file=sys.stderr)
        sys.exit(2)
    for line in df.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line and not line.startswith("#"):
            patterns.append(("custom deny pattern", re.compile(line, re.I)))

def unescape_prop(val: str) -> str:
    out = []
    i = 0
    while i < len(val):
        if val[i] == "\\" and i + 1 < len(val):
            out.append(val[i + 1])
            i += 2
        else:
            out.append(val[i])
            i += 1
    return "".join(out)

local_values = []
lp = repo / "local.properties"
if lp.is_file():
    for line in lp.read_text(encoding="utf-8", errors="ignore").splitlines():
        if "=" in line and not line.lstrip().startswith("#"):
            k, v = line.split("=", 1)
            k = k.strip()
            v = unescape_prop(v.strip())
            if len(v) >= 4:
                local_values.append((k, v))
                parsed = urlparse(v)
                if parsed.hostname and len(parsed.hostname) >= 4 and parsed.hostname != v:
                    local_values.append((f"{k} (host)", parsed.hostname))

# 公式のアプリ ID とリポジトリ識別子の正規出現だけを大小文字無視で除外
allowed_re = re.compile(r"xyz\.mooma0750\.wave|mooma-0750/wave", re.I)

def scan_text(label: str, text: str):
    cleaned = allowed_re.sub("", text)
    errs = []
    for desc, pat in patterns:
        m = pat.search(cleaned)
        if m:
            errs.append(f"{label}: {desc} matched {m.group(0)!r}")
    return errs

def scan_bytes(label: str, raw: bytes):
    errs = []
    for k, v in local_values:
        vb = v.encode("utf-8")
        v16 = v.encode("utf-16-le")
        if vb in raw or v16 in raw:
            errs.append(f"{label}: contains local.properties value for {k}")
    # ASCII/UTF-8 互換の正規表現走査（非 ASCII 直後・binutils なし環境でも検出）
    ascii_allowed = re.compile(rb"xyz\.mooma0750\.wave|mooma-0750/wave", re.I)
    cleaned_bytes = ascii_allowed.sub(b"", raw)
    for desc, pat in patterns:
        bpat = re.compile(pat.pattern.encode("utf-8"), pat.flags & ~re.UNICODE)
        m = bpat.search(cleaned_bytes)
        if m:
            errs.append(f"{label} (raw): {desc} matched {m.group(0)!r}")
    return errs

def check_png_metadata(path: pathlib.Path):
    data = path.read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        return [f"{path.name}: not a valid PNG"]
    errs = []
    pos = 8
    while pos + 8 <= len(data):
        length = struct.unpack(">I", data[pos:pos+4])[0]
        ctype = data[pos+4:pos+8]
        if ctype in (b"tEXt", b"iTXt", b"zTXt", b"eXIf"):
            errs.append(f"{path.name}: contains metadata chunk {ctype.decode('ascii', 'ignore')}")
        pos += 12 + length
        if ctype == b"IEND":
            break
    return errs

errors = []
binary = pkg / "wave-gtk"
raw_bin = binary.read_bytes()
errors.extend(scan_bytes("wave-gtk", raw_bin))
try:
    strings_out = subprocess.check_output(["strings", str(binary)], text=True, errors="ignore")
    errors.extend(scan_text("wave-gtk", strings_out))
except FileNotFoundError:
    pass

for path in sorted(pkg.iterdir()):
    if path.name == "wave-gtk":
        continue
    if path.name == "wave.png":
        errors.extend(check_png_metadata(path))
        continue
    raw_file = path.read_bytes()
    errors.extend(scan_bytes(path.name, raw_file))
    try:
        errors.extend(scan_text(path.name, raw_file.decode("utf-8")))
    except UnicodeDecodeError:
        pass

if errors:
    print("中止: 配布物に公開不可の文字列またはメタデータが見つかりました:", file=sys.stderr)
    for e in errors:
        print(f"  - {e}", file=sys.stderr)
    sys.exit(1)
print("audit: ok (no local paths, tailnet/IP strings, PNG metadata, or local.properties values)")
PY

archive="$out_dir/$name.tar.gz"
tar --owner=0 --group=0 --numeric-owner --sort=name --mtime="@${SOURCE_DATE_EPOCH:-0}" -C "$work" -czf "$archive" "$name"
(cd "$out_dir" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
echo "built: $archive"
cat "$archive.sha256"
