@echo off
REM =====================================================================
REM  Drafftink Whiteboard —— 安装包构建脚本（WiX v3 + NSIS）
REM  前提：已用 cargo 编译出 release exe（见下方用法）。
REM  本脚本只负责「把 exe + WebView2 固定运行时 打成 .msi 和 -setup.exe」，
REM  两个平台（win7 / win10）共用同一套脚本，靠 BIN_DIR 区分二进制。
REM
REM  用法：
REM    build-installers.bat <ARCH> <BIN_DIR> [WEBVIEW_DIR] [VERSION]
REM      ARCH         win7 或 win10（仅用于输出文件名；二进制由 BIN_DIR 决定）
REM      BIN_DIR      cargo 产物目录（绝对或相对均可，脚本会转绝对路径）
REM                    例： ..\src-tauri\target\x86_64-win7-windows-msvc\release
REM      WEBVIEW_DIR  Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64 目录
REM                    默认： ..\src-tauri\Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64
REM      VERSION      默认 0.1.0
REM
REM  示例（Win7 包）：
REM    scripts\build-installers.bat win7 ..\src-tauri\target\x86_64-win7-windows-msvc\release
REM =====================================================================

set "ARCH=%~1"
set "BIN_DIR=%~f2"
set "WEBVIEW_DIR=%~f3"
if "%WEBVIEW_DIR%"=="" set "WEBVIEW_DIR=%~dp0..\src-tauri\Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64"
set "VERSION=%~4"
if "%VERSION%"=="" set "VERSION=0.1.0"

set "ROOT=%~dp0"
set "OUT_DIR=%ROOT%out"
set "ICON_DIR=%ROOT%..\src-tauri\icons"
if not exist "%OUT_DIR%" mkdir "%OUT_DIR%"

if "%ARCH%"=="" goto :usage
if "%BIN_DIR%"=="" goto :usage
if not exist "%BIN_DIR%\%MAIN_EXE%" (
  echo [错误] 找不到 %BIN_DIR%\drafftink-whiteboard.exe，请先编译。
  exit /b 1
)

REM Tauri 自动下载到 %LOCALAPPDATA%\tauri 的 WiX v3 与 NSIS
set "WIX=%LOCALAPPDATA%\tauri\WixTools314"
set "NSIS=%LOCALAPPDATA%\tauri\NSIS"

echo ============================================================
echo  构建安装包：Drafftink Whiteboard %VERSION%  [%ARCH%]
echo  二进制 ： %BIN_DIR%
echo  WebView2： %WEBVIEW_DIR%
echo ============================================================

echo [1/2] WiX v3 -^> MSI
"%WIX%\heat.exe" dir "%WEBVIEW_DIR%" -gg -sfrag -sreg -srd -suid -nologo ^
  -o "%OUT_DIR%\webview.wxs" -cg WebView2Components -dr WebView2RuntimeDir -var var.WebView2Dir
if errorlevel 1 exit /b 1

"%WIX%\candle.exe" -arch x64 -nologo ^
  -dBIN_DIR="%BIN_DIR%" -DICON_DIR="%ICON_DIR%" -DVERSION="%VERSION%" -dWebView2Dir="%WEBVIEW_DIR%" ^
  -ext WixUIExtension ^
  "%ROOT%wix\DrafftinkWhiteboard.wxs" "%OUT_DIR%\webview.wxs" -o "%OUT_DIR%\"
if errorlevel 1 exit /b 1

"%WIX%\light.exe" -nologo -ext WixUIExtension ^
  "%OUT_DIR%\DrafftinkWhiteboard.wixobj" "%OUT_DIR%\webview.wixobj" ^
  -o "%OUT_DIR%\DrafftinkWhiteboard-%VERSION%-%ARCH%.msi"
if errorlevel 1 exit /b 1

echo [2/2] NSIS -^> setup.exe
"%NSIS%\makensis.exe" /NOCD /DBIN_DIR="%BIN_DIR%" /DWEBVIEW_DIR="%WEBVIEW_DIR%" ^
  /DVERSION="%VERSION%" /DARCH="%ARCH%" /DOUT_DIR="%OUT_DIR%" ^
  "%ROOT%nsis\DrafftinkWhiteboard.nsi"
if errorlevel 1 exit /b 1

echo ============================================================
echo  完成。产物：
echo    %OUT_DIR%\DrafftinkWhiteboard-%VERSION%-%ARCH%.msi
echo    %OUT_DIR%\DrafftinkWhiteboard-%VERSION%-%ARCH%-setup.exe
echo ============================================================
goto :eof

:usage
echo 用法：build-installers.bat ^<ARCH^> ^<BIN_DIR^> [WEBVIEW_DIR] [VERSION]
echo   ARCH = win7 或 win10
echo   BIN_DIR = cargo 产物目录，例如 ..\src-tauri\target\x86_64-win7-windows-msvc\release
exit /b 1
