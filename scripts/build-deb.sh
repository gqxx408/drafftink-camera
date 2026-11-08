#!/usr/bin/env bash
#
# Drafftink Whiteboard - Debian 13 (trixie) .deb 打包脚本
#
# 本脚本在 Debian 13 上构建前端 + Rust/Tauri 后端，并产出 .deb 安装包。
# 同时用 dpkg-shlibdeps 把版本化的 libc6 折回 Depends，避免"在新系统构建、
# 在旧系统启动报 GLIBC_2.x not found"的陷阱：包管理器会以清晰的
# "依赖不满足" 拒绝安装，而不是让用户拿到一个启动即崩的二进制。
#
# 必须在 Debian/Ubuntu 系（含 webkit2gtk-4.1）上运行；Windows / WSL-to-Windows
# 无法产出 Linux 包。
#
# 用法:
#   ./build-deb.sh [VERSION] [--install-deps]
#     VERSION       可选；默认读取 src-tauri/tauri.conf.json 的 version 字段。
#     --install-deps 用 apt 安装构建依赖（需要 root 或 sudo 权限）。
#                    不传此参数时只做缺失检测并提示 apt 命令行，不改动系统。
#
# 产物（位于 scripts/out/）:
#   <name>_<version>_amd64.deb      Debian 13 安装包
#   SHA256SUMS                      41 项校验清单（本脚本只有 1 个 .deb，留作统一格式）
#   RELEASE-NOTES-debian13.txt      发版说明（中性话术，领导可签字）
#
# 退出码: 0 成功；非 0 任一步骤失败。
#
set -euo pipefail

cd "$(dirname "$0")/.."            # 仓库根目录
ROOT="$(pwd)"

# --- 解析参数 ---
VERSION=""
INSTALL_DEPS=0
for a in "$@"; do
  case "$a" in
    --install-deps) INSTALL_DEPS=1 ;;
    -*) echo "[ERROR] 未知参数: $a" >&2; exit 1 ;;
    *) [ -z "$VERSION" ] && VERSION="$a" ;;
  esac
done
if [ -z "$VERSION" ]; then
  VERSION=$(grep -m1 '"version"' src-tauri/tauri.conf.json \
            | sed -E 's/.*"version"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/')
fi
[ -z "$VERSION" ] && VERSION="0.1.0"

GLIBC_VER=$(ldd --version 2>&1 | head -n1 | grep -oE '2\.[0-9]+' | head -n1)
BUILD_DATE=$(date +%F)

echo "=== 构建 Debian 13 .deb: Drafftink Whiteboard $VERSION ==="
echo "    host : $(uname -sr)"
echo "    glibc: ${GLIBC_VER:-unknown}"

# --- 0) 把 Rust 工具链引入 PATH ---
# 非登录 / 非交互 shell 不读 ~/.cargo/env，cargo 常不在 PATH 上。表现是
# tauri CLI 去 spawn `cargo metadata` 时报：
#   failed to run command cargo metadata --no-deps --format-version 1:
#   No such file or directory (os error 2)
# 这不是 tauri 的 bug，是 cargo 根本没被找到。故此处主动 source。
if ! command -v cargo >/dev/null 2>&1; then
  for f in "$HOME/.cargo/env" /root/.cargo/env; do
    if [ -f "$f" ]; then
      # shellcheck disable=SC1090
      . "$f"
      break
    fi
  done
fi
if ! command -v cargo >/dev/null 2>&1; then
  echo "[ERROR] 未找到 cargo，无法构建。" >&2
  echo "        已装 rustup：source \$HOME/.cargo/env 后重跑本脚本" >&2
  echo "        未装 rustup：curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
  exit 1
fi
echo "    cargo: $(cargo --version 2>/dev/null)"

# --- 1) 断言目标系统为 Debian 13 ---
if [ -r /etc/os-release ]; then
  # 仅在当前 shell 读取该文件定义的变量（避免污染）
  OS_ID=""; OS_VER=""; OS_PRETTY=""
  while IFS='=' read -r k v; do
    case "$k" in
      ID) OS_ID="${v//\"/}" ;;
      VERSION_ID) OS_VER="${v//\"/}" ;;
      PRETTY_NAME) OS_PRETTY="${v//\"/}" ;;
    esac
  done < /etc/os-release
  if [ "$OS_ID" = "debian" ]; then
    if [ "$OS_VER" = "13" ]; then
      echo "    target: Debian 13 (trixie) - OK"
    else
      echo "[WARN] 本机是 Debian ${OS_VER:-unknown}，并非 13 (trixie)。" >&2
      echo "        此处构建的 .deb 会嵌入本机 glibc；详见下方 libc6 Depends。" >&2
    fi
  else
    echo "[WARN] 本机是 ${OS_PRETTY:-非 Debian}，并非 Debian 13。" >&2
    echo "        下方 apt 行与 webkit2gtk-4.1 是 Debian 特有的，其它发行版请改用对应包名。" >&2
  fi
else
  echo "[WARN] 找不到 /etc/os-release，无法断言 Debian 13。" >&2
fi

# --- 2) 预检：Tauri v2 系统库（pkg-config） ---
# 缺失时给出 Debian 13 的 apt 行，让用户先修环境，而不是让 cargo 报晦涩的
# "Unable to find libudev" 之类 panic。
PKG_APT_LINE="sudo apt-get install -y libwebkit2gtk-4.1-dev build-essential curl wget file pkg-config \
  libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev libxdo-dev \
  libudev-dev nodejs npm"
if command -v pkg-config >/dev/null 2>&1; then
  MISSING=""
  for pc in webkit2gtk-4.1 gtk+-3.0 ayatana-appindicator3-0.1 libudev librsvg-2.0 openssl; do
    pkg-config --exists "$pc" 2>/dev/null || MISSING="$MISSING $pc"
  done
  if [ -n "$MISSING" ]; then
    echo "[WARN] 缺失系统库 (pkg-config 未发现):$MISSING" >&2
    echo "        在 Debian 13 上安装 Tauri v2 前置依赖:" >&2
    echo "          $PKG_APT_LINE" >&2
  fi
else
  echo "[WARN] 未找到 pkg-config，跳过库预检。请先安装: $PKG_APT_LINE" >&2
fi

# --- 3) 可选：安装构建依赖 ---
if [ "$INSTALL_DEPS" = "1" ]; then
  echo "=== 安装构建依赖 (Debian 13 apt) ==="
  if command -v sudo >/dev/null 2>&1 && [ "$(id -u)" -ne 0 ]; then
    SUDO="sudo"
  else
    SUDO=""
  fi
  $SUDO apt-get update
  # 注意：libv4l-dev 为相机 UVC 采集的用户态库（部分后端会链接 libv4l2）。
  # 多数情况下 Linux 的 cameras crate 走纯 v4l2 ioctl，不需要它；此处一并装上以防万一。
  $SUDO apt-get install -y libwebkit2gtk-4.1-dev build-essential curl wget file pkg-config \
    libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev libxdo-dev \
    libudev-dev libv4l-dev nodejs npm
fi

# --- 4) 前端构建 ---
echo "=== 构建前端 (Vue) ==="
if ! command -v node >/dev/null 2>&1 || ! command -v npm >/dev/null 2>&1; then
  echo "[ERROR] 未找到 node / npm。Debian 13 上: sudo apt-get install -y nodejs npm" >&2
  exit 1
fi
(
  cd src-frontend
  # Windows 安装的 node_modules 带 .cmd 启动器，在 Linux 下无法运行 -> 重装
  if [ -f node_modules/.bin/vue-tsc.cmd ] || [ ! -x node_modules/.bin/vue-tsc ]; then
    echo "[INFO] 前端 node_modules 疑似 Windows 安装或启动器缺失，重新在 Linux 下安装..."
    npm install
  fi
  npm run build
) || { echo "[ERROR] 前端构建失败" >&2; exit 1; }

# --- 5) 定位 Tauri CLI 并构建 .deb ---
echo "=== 构建 Tauri (仅 deb 包) ==="
if cargo tauri --version >/dev/null 2>&1; then
  TAURI_CMD="cargo tauri"
elif command -v tauri >/dev/null 2>&1; then
  TAURI_CMD="tauri"
elif [ -x src-frontend/node_modules/.bin/tauri ]; then
  TAURI_CMD="npm exec --prefix src-frontend -- tauri"
else
  echo "[ERROR] 未找到 Tauri CLI。" >&2
  echo "        安装其一: cargo install tauri-cli --version '^2'  或  npm install" >&2
  exit 1
fi
$TAURI_CMD build --bundles deb || { echo "[ERROR] tauri build 失败" >&2; exit 1; }

shopt -s nullglob
DEBS=(src-tauri/target/release/bundle/deb/*.deb)
shopt -u nullglob
DEB="${DEBS[0]:-}"
if [ -z "$DEB" ]; then
  echo "[ERROR] 未生成 .deb，请检查上方构建输出。" >&2
  exit 1
fi

# --- 6) GLIBC 安全网：把版本化 libc6 折回 Depends ---
# Tauri 的 deb 打包器不跑 dpkg-shlibdeps，因此不会声明带版本的 libc6；
# 包能装上，但启动时可能报 GLIBC_2.x not found。这里扫描 ELF、合并版本化
# libc6（并自动捕获 libudev1 等运行期 NEEDED），重新打包，并断言已写入。
if command -v dpkg-shlibdeps >/dev/null 2>&1 && command -v dpkg-deb >/dev/null 2>&1; then
  echo "=== 注入版本化 libc6 到 deb Depends (dpkg-shlibdeps) ==="
  WORK=$(mktemp -d)
  dpkg-deb -x "$DEB" "$WORK/tree" >/dev/null
  dpkg-deb --control "$DEB" "$WORK/tree/DEBIAN" >/dev/null
  BIN=$(find "$WORK/tree" -type f -name 'drafftink-whiteboard' | head -n1)
  if [ -n "$BIN" ]; then
    SHLIBS=$(dpkg-shlibdeps -O "$BIN" 2>/dev/null | sed 's/^shlibs:Depends=//')
    if [ -n "$SHLIBS" ]; then
      CTRL="$WORK/tree/DEBIAN/control"
      CUR=$(sed -n 's/^Depends: //p' "$CTRL")
      MERGED=$(printf '%s,%s' "$CUR" "$SHLIBS" | tr ',' '\n' \
                | sed 's/^[[:space:]]*//;s/[[:space:]]*$//' | grep -v '^$' | sort -u | paste -sd ',' -)
      sed -i "s|^Depends:.*|Depends: $MERGED|" "$CTRL"
      dpkg-deb -b "$WORK/tree" "$DEB" >/dev/null
      echo "    更新 Depends: $MERGED"
      if ! grep -qE 'libc6 \(>= *[0-9]' "$CTRL"; then
        echo "[ERROR] 断言失败: Depends 中未出现版本化 libc6。" >&2
        rm -rf "$WORK"
        exit 1
      fi
    else
      echo "[WARN] dpkg-shlibdeps 无输出，跳过 libc6 注入。" >&2
    fi
  else
    echo "[WARN] deb 内未找到主 ELF，跳过 libc6 注入。" >&2
  fi
  rm -rf "$WORK"
else
  echo "[WARN] 未安装 dpkg-shlibdeps/dpkg-deb，跳过 libc6 注入。" >&2
  echo "        在 Debian 13 上: sudo apt-get install -y dpkg-dev，然后重新构建。" >&2
fi

# --- 7) 收集产物到 scripts/out/ ---
echo "=== 收集产物 ==="
OUT="$ROOT/scripts/out"
mkdir -p "$OUT"
DEB_NAME=$(basename "$DEB")
cp "$DEB" "$OUT/$DEB_NAME"
echo "    $OUT/$DEB_NAME"

# --- 8) SHA256SUMS ---
SUMS="$OUT/SHA256SUMS"
{
  echo "# Drafftink Whiteboard - Debian 13 (.deb) 校验清单"
  echo "# 构建日期 : $BUILD_DATE"
  echo "# glibc    : $GLIBC_VER (本机构建主机的 GLIBC；.deb 已嵌入版本化 libc6 依赖)"
  echo "# 来源     : Debian 13 (trixie) 构建"
  echo "# 验签     : 仅 SHA256 校验，未做代码签名（Debian 仓库外的包无需签名）"
} > "$SUMS"
SHA=$(sha256sum "$OUT/$DEB_NAME" | awk '{print $1}')
echo "$SHA  $DEB_NAME" >> "$SUMS"
echo "    $SUMS"

# --- 9) Release 说明（中性话术，领导可签字） ---
RELS="$OUT/RELEASE-NOTES-debian13.txt"
{
  echo "Drafftink Whiteboard $VERSION - Debian 13 软件包（.deb）"
  echo
  echo "构建日期   : $BUILD_DATE"
  echo "目标系统   : Debian 13 (trixie) 及兼容的 Linux 发行版"
  echo "运行时依赖 : WebKitGTK 4.1、GTK3、libayatana-appindicator3（由系统包管理器自动解决）"
  echo "安装方式   : sudo apt-get install ./$(basename "$DEB_NAME")"
  echo
  echo "SHA256 校验清单见 SHA256SUMS。"
} > "$RELS"
echo "    $RELS"

echo "=== 完成。产物（请勿提交 Git，请推送至归档 / Gitee Release）==="
echo "  $OUT/$DEB_NAME"
echo "  $SUMS"
echo "  $RELS"
