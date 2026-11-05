@echo off
setlocal
REM =====================================================================
REM  Drafftink Whiteboard installer build (WiX v3 + NSIS)
REM  Builds .msi and -setup.exe from a precompiled cargo release exe.
REM  Two platforms (win7 / win10) share this script; BIN_DIR selects binary.
REM
REM  Usage:
REM    build-installers.bat <ARCH> <BIN_DIR> [WEBVIEW_DIR] [VERSION] [ARCHIVE_DIR]
REM      ARCH         win7 or win10 (used only for the output filename)
REM      BIN_DIR      cargo target dir, e.g.
REM                     ..\src-tauri\target\x86_64-win7-windows-msvc\release
REM      WEBVIEW_DIR  Optional. Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64 dir.
REM                   If omitted, the script copies it from ARCHIVE_DIR into
REM                   src-tauri\ (which is git-ignored) and uses that.
REM      VERSION      Optional. Default 0.1.0
REM      ARCHIVE_DIR  Optional. Internal archive holding the WebView2 109 runtime
REM                   (and, for upload, the produced installers). Default ..\..\archive
REM
REM  Large artifacts (WebView2 CAB, .msi, -setup.exe, .wsl, rootfs.tar.gz)
REM  are NOT committed to Git. They live in the internal archive / Gitee
REM  Release. This script only stages the 109 runtime from ARCHIVE_DIR into
REM  src-tauri\ for local packaging; it never adds them to Git.
REM =====================================================================

set "ARCH=%~1"
set "BIN_DIR="
if not "%~2"=="" set "BIN_DIR=%~f2"
set "WEBVIEW_DIR="
if not "%~3"=="" set "WEBVIEW_DIR=%~f3"
set "VERSION=%~4"
if "%VERSION%"=="" set "VERSION=0.1.0"
set "ARCHIVE_DIR="
if not "%~5"=="" set "ARCHIVE_DIR=%~f5"

if "%ARCH%"=="" goto :usage
if "%BIN_DIR%"=="" goto :usage

set "MAIN_EXE=drafftink-whiteboard.exe"
if not exist "%BIN_DIR%\%MAIN_EXE%" (
  echo [ERROR] Cannot find %BIN_DIR%\%MAIN_EXE%. Compile the binary first.
  exit /b 1
)

set "ROOT=%~dp0"
for %%I in ("%ROOT%..") do set "REPO=%%~fI"
set "OUT_DIR=%ROOT%out"
set "ICON_DIR=%REPO%\src-tauri\icons"
set "SRC_TAURI=%REPO%\src-tauri"
set "RT_NAME=Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64"
set "RT_DEST=%SRC_TAURI%\%RT_NAME%"
if not exist "%OUT_DIR%" mkdir "%OUT_DIR%"

REM ---- Locate WebView2 109 runtime: use staged copy in src-tauri if present, ----
REM ---- otherwise copy it from ARCHIVE_DIR into src-tauri (git-ignored).      ----
if "%WEBVIEW_DIR%"=="" (
  if exist "%RT_DEST%\" (
    set "WEBVIEW_DIR=%RT_DEST%"
  ) else (
    if "%ARCHIVE_DIR%"=="" for %%I in ("%ROOT%..\..\archive") do set "ARCHIVE_DIR=%%~fI"
    if not exist "%ARCHIVE_DIR%\%RT_NAME%" (
      echo [ERROR] WebView2 runtime not found at:
      echo           %ARCHIVE_DIR%\%RT_NAME%
      echo         and it is not staged in src-tauri either. Either pass
      echo         WEBVIEW_DIR, or place the extracted runtime under the archive dir.
      exit /b 1
    )
    echo [INFO] Staging WebView2 109 runtime from archive into src-tauri ^(git-ignored^)...
    xcopy /E /I /Y "%ARCHIVE_DIR%\%RT_NAME%" "%RT_DEST%" >nul
    set "WEBVIEW_DIR=%RT_DEST%"
  )
)

REM ---- Tauri bundles WiX v3 and NSIS under %LOCALAPPDATA%\tauri ----
set "WIX=%LOCALAPPDATA%\tauri\WixTools314"
set "NSIS=%LOCALAPPDATA%\tauri\NSIS"
if not exist "%WIX%\light.exe" (
  echo [ERROR] WiX tools not found at %WIX%. Run a Tauri build once to fetch them.
  exit /b 1
)
if not exist "%NSIS%\makensis.exe" (
  echo [ERROR] NSIS not found at %NSIS%. Run a Tauri build once to fetch them.
  exit /b 1
)

echo ============================================================
echo  Building installer: Drafftink Whiteboard %VERSION%  [%ARCH%]
echo  Binary    : %BIN_DIR%
echo  WebView2  : %WEBVIEW_DIR%
echo  Output    : %OUT_DIR%
echo ============================================================

echo [1/2] WiX v3 -^> MSI
"%WIX%\heat.exe" dir "%WEBVIEW_DIR%" -gg -sfrag -sreg -srd -suid -nologo -o "%OUT_DIR%\webview.wxs" -cg WebView2Components -dr WebView2RuntimeDir -var var.WebView2Dir
if errorlevel 1 exit /b 1

"%WIX%\candle.exe" -arch x64 -nologo -dBIN_DIR="%BIN_DIR%" -dICON_DIR="%ICON_DIR%" -dVERSION="%VERSION%" -dWebView2Dir="%WEBVIEW_DIR%" -ext WixUIExtension -o "%OUT_DIR%\DrafftinkWhiteboard.wixobj" "%ROOT%wix\DrafftinkWhiteboard.wxs"
if errorlevel 1 exit /b 1

"%WIX%\candle.exe" -arch x64 -nologo -dBIN_DIR="%BIN_DIR%" -dICON_DIR="%ICON_DIR%" -dVERSION="%VERSION%" -dWebView2Dir="%WEBVIEW_DIR%" -ext WixUIExtension -o "%OUT_DIR%\webview.wixobj" "%OUT_DIR%\webview.wxs"
if errorlevel 1 exit /b 1

"%WIX%\light.exe" -nologo -ext WixUIExtension "%OUT_DIR%\DrafftinkWhiteboard.wixobj" "%OUT_DIR%\webview.wixobj" -o "%OUT_DIR%\DrafftinkWhiteboard-%VERSION%-%ARCH%.msi"
if errorlevel 1 exit /b 1

echo [2/2] NSIS -^> setup.exe
"%NSIS%\makensis.exe" /NOCD /DBIN_DIR="%BIN_DIR%" /DWEBVIEW_DIR="%WEBVIEW_DIR%" /DVERSION="%VERSION%" /DARCH="%ARCH%" /DOUT_DIR="%OUT_DIR%" "%ROOT%nsis\DrafftinkWhiteboard.nsi"
if errorlevel 1 exit /b 1

REM ---- Compute SHA256 + build date, write manifest ----
set "MSI=%OUT_DIR%\DrafftinkWhiteboard-%VERSION%-%ARCH%.msi"
set "EXE=%OUT_DIR%\DrafftinkWhiteboard-%VERSION%-%ARCH%-setup.exe"
set "MANIFEST=%OUT_DIR%\manifest-%ARCH%.txt"

set "MSI_SHA="
for /f "skip=1 tokens=1" %%h in ('certutil -hashfile "%MSI%" SHA256') do if not "%%h"=="" if not defined MSI_SHA set "MSI_SHA=%%h"
set "EXE_SHA="
for /f "skip=1 tokens=1" %%h in ('certutil -hashfile "%EXE%" SHA256') do if not "%%h"=="" if not defined EXE_SHA set "EXE_SHA=%%h"

set "BUILD_DATE="
for /f "tokens=2 delims==" %%d in ('wmic os get localdatetime /value') do if not defined BUILD_DATE set "BUILD_DATE=%%d"
if defined BUILD_DATE set "BUILD_DATE=%BUILD_DATE:~0,4%-%BUILD_DATE:~4,2%-%BUILD_DATE:~6,2%"

set "PICKUP_BASE=UNSET (set env DRAFFTINK_PICKUP_BASE to your archive / Gitee Release URL)"
if defined DRAFFTINK_PICKUP_BASE set "PICKUP_BASE=%DRAFFTINK_PICKUP_BASE%"

echo ============================================================
echo  Writing manifest: %MANIFEST%
echo ============================================================
(
echo Drafftink Whiteboard installer manifest
echo arch        = %ARCH%
echo version     = %VERSION%
echo build_date  = %BUILD_DATE%
echo libc6       = n/a ^(windows build; fill via build.sh for .wsl / rootfs.tar.gz^)
echo pickup_base = %PICKUP_BASE%
echo.
echo file    = DrafftinkWhiteboard-%VERSION%-%ARCH%.msi
echo sha256  = %MSI_SHA%
echo local   = %MSI%
echo.
echo file    = DrafftinkWhiteboard-%VERSION%-%ARCH%-setup.exe
echo sha256  = %EXE_SHA%
echo local   = %EXE%
) > "%MANIFEST%"

echo ============================================================
echo  Done. Artifacts (DO NOT commit to Git; push to archive / Gitee Release):
echo    %MSI%
echo    %EXE%
echo    %MANIFEST%
echo  Upload these to the internal archive / Gitee Release. The 109 runtime
echo  and installers are git-ignored.
echo ============================================================
goto :eof

:usage
echo Usage: build-installers.bat ^<ARCH^> ^<BIN_DIR^> [WEBVIEW_DIR] [VERSION] [ARCHIVE_DIR]
echo   ARCH        = win7 or win10
echo   BIN_DIR     = cargo target dir, e.g. ..\src-tauri\target\x86_64-win7-windows-msvc\release
echo   WEBVIEW_DIR = Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64 dir (optional)
echo   VERSION     = default 0.1.0
echo   ARCHIVE_DIR = internal archive holding the 109 runtime (default ..\..\archive)
exit /b 1
