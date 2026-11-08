@echo off
setlocal EnableDelayedExpansion
REM =====================================================================
REM  Win7 专属构建入口 —— 唯一允许携带 Win7 兼容手段的脚本。
REM
REM  【禁止越界】Win10/11 构建（cargo tauri build / CI win10-build /
REM  scripts\build-installers.bat win10）不得引用本脚本、cargo-win7.toml
REM  或 patches\ 目录中的任何东西。Win10 产物的链接输入保持原样。
REM
REM  【按引入者排序的修复阶梯】
REM   第 1 级 改因（统一 windows/webview2-com 版本、default-features=false）
REM           → 已证伪：wry 0.57.1 / webview2-com 0.39.1 硬钉 windows="0.62"；
REM             tauri-runtime-wry 2.12.3 硬钉 wry="0.57.0"，降级会毁掉 M1.5 主干；
REM             且 windows-core 0.62.2 的 CoTaskMem* / CoCreateFreeThreadedMarshaler
REM             是 imp/bindings.rs、imp/marshaler.rs 中的无条件核心绑定，
REM             不在任何 feature 后面，关 default-features 甩不掉。
REM   第 2 级 改链接输入（本脚本启用，见 cargo-win7.toml）                    ◀ 当前停靠
REM           [patch.crates-io] windows-link：把经典 COM 符号的 raw-dylib
REM           导入名从 combase.dll 改回 Win7 已存在的 ole32.dll。
REM           RUSTFLAGS --cfg windows_slim_errors：裁掉 windows-result 的
REM           IErrorInfo 路径，消除 api-ms-win-core-winrt-error-l1-1-0.dll 导入。
REM   第 3 级 YY-Thunks 插桩：最后手段。只有当第 2 级实机验证仍报缺失符号时
REM           才考虑，且**只允许写在本脚本内**（oldwin / oldwin-targets
REM           只在 win7 target 分支注入），绝不进入 Win10 构建脚本。
REM           当前不启用。
REM
REM  【明确不做】不往程序目录塞自制 combase.dll、不伪造 API set 映射、
REM  不要求老师/机房安装 KB2670838 之类任何系统补丁。
REM
REM  用法：scripts\win7\build-win7.bat
REM  可用环境变量覆盖：
REM    WIN7_TOOLCHAIN   默认 nightly（需 rustup component add rust-src --toolchain <T>）
REM    WIN7_TARGET      默认 x86_64-win7-windows-msvc
REM    WIN7_EXTRA_ARGS  追加给 cargo build 的参数，如 --no-default-features --features hid
REM =====================================================================

set "HERE=%~dp0"
for %%I in ("%HERE%..\..") do set "REPO=%%~fI"
set "CFG=%HERE%cargo-win7.toml"
set "PATCH_MANIFEST=%HERE%patches\windows-link\Cargo.toml"

if not exist "%CFG%" (
  echo [ERROR] 缺少 Win7 配置：%CFG%
  exit /b 1
)
if not exist "%PATCH_MANIFEST%" (
  echo [ERROR] 缺少链接输入 patch：%PATCH_MANIFEST%
  exit /b 1
)

set "TOOLCHAIN=nightly"
if defined WIN7_TOOLCHAIN set "TOOLCHAIN=%WIN7_TOOLCHAIN%"
set "TARGET=x86_64-win7-windows-msvc"
if defined WIN7_TARGET set "TARGET=%WIN7_TARGET%"
set "EXTRA=%WIN7_EXTRA_ARGS%"
set "OUT_EXE=%REPO%\target\%TARGET%\release\drafftink-whiteboard.exe"

REM ---- Win7 专属编译开关（两个都是编译期改因，不插桩、不塞 DLL、不装补丁）----
REM  1) --cfg windows_slim_errors：裁掉 windows-result 的 IErrorInfo 路径，
REM     消除 api-ms-win-core-winrt-error-l1-1-0.dll 导入。
REM  2) -C target-feature=+crt-static：静态链接 CRT。真实 release 链接实测：
REM     VCRUNTIME140.dll 导入消失，但 7 个 api-ms-win-crt-* 仍在 —— UCRT 在
REM     Windows 上无法静态链接（libucrt.lib 仅为导入库，API set 转发器必须是 DLL）。
REM     ⇒ 主 exe 已不需要 VC++ 运行库提供的 VCRUNTIME，但 UCRT 这一层仍在。
REM     不要再去找「双签名 vc_redist」：微软现在只发纯 SHA-2 单签名版（实测本机
REM     14.51.36247.0 为 sha256RSA），且裸 Win7 SP1 上装 vc_redist 会因内部
REM     KB2999226 MSU 报 0x800b0001，须先打 KB4474419/KB4490628 —— 审批链，禁止。
REM     这也是开发文档 §12.3 原本就写过的 rustflags，此处落地。
set "WIN7_RUSTFLAGS=--cfg windows_slim_errors -C target-feature=+crt-static"
if defined RUSTFLAGS (
  set "RUSTFLAGS=!RUSTFLAGS! !WIN7_RUSTFLAGS!"
) else (
  set "RUSTFLAGS=!WIN7_RUSTFLAGS!"
)

REM ---- [patch] 会让 Cargo 改写共享 Cargo.lock；构建后无条件恢复，避免污染 Win10 ----
set "LOCKBAK=%TEMP%\drafftink-win7-Cargo.lock.bak"
if exist "%REPO%\Cargo.lock" copy /Y "%REPO%\Cargo.lock" "%LOCKBAK%" >nul

echo ============================================================
echo  Win7 build  toolchain = %TOOLCHAIN%  target = %TARGET%
echo  patch     = %CFG%
echo  rustflags = !RUSTFLAGS!
echo ============================================================

pushd "%REPO%"
cargo +%TOOLCHAIN% --config "%CFG%" build --release --target %TARGET% -Z build-std=std,alloc,core,panic_abort %EXTRA%
set "RC=!ERRORLEVEL!"
popd

REM 无论成败都恢复 lock —— Win10 构建看到的必须是未改动的 Cargo.lock
if exist "%LOCKBAK%" (
  copy /Y "%LOCKBAK%" "%REPO%\Cargo.lock" >nul
  del "%LOCKBAK%" >nul 2>&1
)
if not "!RC!"=="0" (
  echo [ERROR] Win7 构建失败，Cargo.lock 已恢复。
  exit /b !RC!
)

REM ---- 验收：主 exe 导入表不得再出现 Win8+ 专属 DLL ----
REM  硬失败项（实测已消失）：combase.dll（patch 改链接输入）、
REM                          api-ms-win-core-winrt-error-l1-1-0.dll（slim_errors 裁掉）。
REM  信息项（不作为失败）：api-ms-win-crt-*。
REM    实测：真实 Tauri 全栈 release 链接后，+crt-static 能消掉 VCRUNTIME140.dll，
REM    但 7 个 api-ms-win-crt-* 仍在（项目含 /MD 编译的原生 .lib，会带入 UCRT 导入）。
REM    UCRT 是 Win7 SP1 缺失的系统组件，不能靠「要求打 KB 补丁」解决（审批链）。
REM    ⇒ 处理方式见 build-installers.bat 的 UCRT 段，不在本脚本里塞任何 DLL。
if not exist "%OUT_EXE%" (
  echo [WARN] 未找到产物 %OUT_EXE%，跳过导入表自检。
  goto :done
)
echo [CHECK] 校验主 exe 导入表（纯读取，不修改产物）...
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "$p='%OUT_EXE%'; $b=[IO.File]::ReadAllBytes($p); $s=[Text.Encoding]::ASCII.GetString($b);" ^
  "$bad=@('combase.dll','api-ms-win-core-winrt-error-l1-1-0.dll');" ^
  "$found=@($bad | Where-Object { $s.Contains($_) });" ^
  "$crt=@([regex]::Matches($s,'api-ms-win-crt-[a-z0-9-]+\.dll') | ForEach-Object { $_.Value } | Sort-Object -Unique);" ^
  "if($found.Count -gt 0){ Write-Host ('[FAIL] 导入表仍含 Win8+ 专属 DLL: '+($found -join ', ')); exit 1 }" ^
  "else { Write-Host '[OK] combase.dll / winrt-error API set 均已从导入表消失';" ^
  "       if($s.Contains('ole32.dll')){ Write-Host '[OK] ole32.dll 导入存在' } else { Write-Host '[WARN] 未见 ole32.dll，请用 dumpbin /imports 复核' };" ^
  "       if($s.Contains('VCRUNTIME140.dll')){ Write-Host '[WARN] VCRUNTIME140.dll 仍在，+crt-static 未生效' } else { Write-Host '[OK] VCRUNTIME140.dll 已由 +crt-static 消除' };" ^
  "       Write-Host ('[INFO] UCRT 导入 '+$crt.Count+' 个（api-ms-win-crt-*）：+crt-static 无法消除，属已知边界，不判失败') }"
if errorlevel 1 (
  echo [FAIL] 第 2 级未奏效。请核对 link! 白名单与 --cfg windows_slim_errors 是否生效；
  echo        仍不通过时，才考虑在本脚本内启用第 3 级 YY-Thunks（严禁写入 Win10 脚本）。
  exit /b 1
)

:done
echo.
echo [OK] Win7 构建完成：%OUT_EXE%
echo      下一步：scripts\build-installers.bat win7 target\%TARGET%\release
echo.
echo      UCRT 运行库组件由安装包随程序目录部署（微软官方原件，逐个验签）。
echo      见 scripts\build-installers.bat 与 scripts\win7\ucrt-files.txt。
endlocal
