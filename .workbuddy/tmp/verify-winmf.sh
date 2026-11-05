#!/bin/bash
# Windows mfvideosrc 适配验证：WSL 侧全量（Linux gst 测试 + Windows 交叉 check）
set -u
export PATH="$HOME/.cargo/bin:$PATH"
cd ~/projects/drafftink-camera/src-tauri || exit 1

echo "=== [1/4] cargo test（gst 默认开，Linux 管线路径回归） ==="
cargo test 2>&1 | tail -15
echo "test_exit=${PIPESTATUS[0]}"

echo "=== [2/4] cargo clippy --all-targets ==="
cargo clippy --all-targets 2>&1 | tail -5
echo "clippy_exit=${PIPESTATUS[0]}"

echo "=== [3/4] cargo check --no-default-features ==="
cargo check --no-default-features 2>&1 | tail -3
echo "nodefault_exit=${PIPESTATUS[0]}"

echo "=== [4/4] cargo xwin check（x86_64-pc-windows-msvc, no-default-features） ==="
cargo xwin check --target x86_64-pc-windows-msvc --no-default-features 2>&1 | tail -3
echo "xwin_exit=${PIPESTATUS[0]}"

echo "=== ALL DONE ==="
