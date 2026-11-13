@echo off
setlocal
REM =====================================================================
REM  Drafftink Whiteboard installer build (NSIS only; WiX/MSI retired)
REM  Builds -setup.exe from a precompiled cargo release exe.
REM  Win7 ONLY. Win10/11 uses Tauri's own NSIS bundler with system Evergreen
REM  (offlineInstaller); this script bundles the 109 fixed runtime and must NOT
REM  be used for the Win10 package.
REM
REM  Usage:
REM    build-installers.bat <ARCH> <BIN_DIR> [WEBVIEW_DIR] [VERSION] [ARCHIVE_DIR] [VCREDIST] [UCRT_DIR]
REM      ARCH         win7 only; Win10 must use the Tauri NSIS bundler
REM      BIN_DIR      cargo target dir, e.g.
REM                     ..\src-tauri\target\x86_64-win7-windows-msvc\release
REM      WEBVIEW_DIR  Optional. Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64 dir.
REM                   If omitted, the script copies it from ARCHIVE_DIR into
REM                   src-tauri\ (which is git-ignored) and uses that.
REM      VERSION      Optional. Default 0.1.0
REM      ARCHIVE_DIR  Optional. Internal archive holding the WebView2 109 runtime
REM                   (and, for upload, the produced installers). Default ..\..\archive
REM      VCREDIST     Optional, win7 only, DEFAULT OFF. vc_redist.x64.exe path.
REM                   No auto-lookup. Not required: the main exe uses +crt-static.
REM                   Never ask the target machine to install any update package.
REM      UCRT_DIR     win7 only. Source is discovered via %WindowsSdkDir% only
REM                   (no hardcoded drive / no fallback archive path).
REM                   The 41 DLL whitelist lives in scripts\win7\ucrt-files.txt;
REM                   every item must pass signtool verify /pa or the build stops.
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

REM ---- Guard: Win10 must not be built with this script. -------------------
REM It always bundles the WebView2 109 fixed runtime (see the NSIS template),
REM which contradicts the Win10 policy: system Evergreen, nothing bundled.
REM ASCII text only: cmd parses .bat with the OEM code page.
if "%ARCH%"=="win10" (
  echo [ERROR] Win10 package must NOT use this script.
  echo         This script bundles the WebView2 109 fixed runtime, while Win10
  echo         uses the system Evergreen runtime with offlineInstaller fallback.
  echo(
  echo         Build it with Tauri's NSIS bundler instead:
  echo           cd src-tauri
  echo           cargo tauri build --bundles nsis
  echo         Output: target\release\bundle\nsis\*-setup.exe
  exit /b 1
)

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

REM ---- Tauri bundles NSIS under %LOCALAPPDATA%\tauri ----
set "NSIS=%LOCALAPPDATA%\tauri\NSIS"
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

REM =====================================================================
REM  Win7 deployment section (Win10 skips it entirely, via goto).
REM  Copy + verify + manifest ONLY. Compile logic lives in
REM  scripts\win7\build-win7.bat and is NOT touched here.
REM
REM  Source is fixed to the Windows SDK redistributable dir, discovered
REM  via %WindowsSdkDir% (no hardcoded drive letter).
REM  Whitelist: scripts\win7\ucrt-files.txt - 41 pure-ASCII entries.
REM  Copy item-by-item; NEVER copy the whole directory.
REM  Each item must pass signtool verify /pa, else exit /b 1.
REM  Copy only: no re-signing, no byte changes.
REM
REM  NOTE: all comments in this section are ASCII on purpose. cmd reads
REM  .bat with the OEM code page; UTF-8 Chinese in comments gets mangled
REM  into stray commands. The Chinese release wording lives in a separate
REM  UTF-8 file consumed by write-ucrt-manifest.ps1.
REM =====================================================================
set "UCRT_STAGE="
set "VCREDIST="
if not "%ARCH%"=="win7" goto :win7_ready

REM ---- Source: %WindowsSdkDir%Redist\ucrt\DLLs\x64 ----
if not defined WindowsSdkDir goto :ucrt_no_sdk
set "UCRT_SRC=%WindowsSdkDir%Redist\ucrt\DLLs\x64"
set "UCRT_LIST=%ROOT%win7\ucrt-files.txt"
if not exist "%UCRT_SRC%\ucrtbase.dll" goto :ucrt_no_src
if not exist "%UCRT_LIST%" goto :ucrt_no_list

REM ---- Locate signtool.exe: SDK version dir first, then PATH ----
set "SIGNTOOL="
if defined WindowsSDKVersion if exist "%WindowsSdkDir%bin\%WindowsSDKVersion%x64\signtool.exe" set "SIGNTOOL=%WindowsSdkDir%bin\%WindowsSDKVersion%x64\signtool.exe"
if not defined SIGNTOOL for /f "usebackq delims=" %%S in (`where signtool 2^>nul`) do if not defined SIGNTOOL set "SIGNTOOL=%%S"
if not defined SIGNTOOL goto :ucrt_no_signtool

REM ---- Stage dir (no spaces/parens) so makensis args stay intact ----
set "UCRT_STAGE=%OUT_DIR%\ucrt-win7"
if not exist "%UCRT_STAGE%" mkdir "%UCRT_STAGE%"
del /Q "%UCRT_STAGE%\*.dll" >nul 2>&1

echo [INFO] UCRT source : %UCRT_SRC%
echo [INFO] signtool    : %SIGNTOOL%
echo [1/3] Copy 41 whitelisted files and verify each with signtool verify /pa ...
set "UCRT_N=0"
for /f "usebackq delims=" %%F in ("%UCRT_LIST%") do (
  call :ucrt_copy_verify "%%F"
  if errorlevel 1 exit /b 1
)
if not "%UCRT_N%"=="41" goto :ucrt_bad_count
echo [OK] 41 files copied and signature-verified.

REM ---- SHA256SUMS + Release notes (41 hashes, SDK version, build date) ----
echo [2/3] Writing SHA256SUMS and Release notes ...
set "SDK_VER=%WindowsSDKVersion%"
if defined SDK_VER if "%SDK_VER:~-1%"=="\" set "SDK_VER=%SDK_VER:~0,-1%"
if not defined SDK_VER set "SDK_VER=unknown"
REM NOTE: do NOT pass -SdkDir on the command line. %WindowsSdkDir% ends with a
REM backslash, so "...\10\" plus the closing quote becomes an escaped quote and
REM swallows the following args. The .ps1 reads $env:WindowsSdkDir instead.
powershell -NoProfile -ExecutionPolicy Bypass -File "%ROOT%win7\write-ucrt-manifest.ps1" -Stage "%UCRT_STAGE%" -List "%UCRT_LIST%" -OutDir "%OUT_DIR%" -SdkVersion "%SDK_VER%" -Version "%VERSION%"
if errorlevel 1 goto :ucrt_manifest_fail
echo [3/3] Done.

REM ---- Optional runtime installer, OFF by default ----
if not "%~6"=="" if exist "%~f6" set "VCREDIST=%~f6"
goto :win7_ready

REM ---------------------------------------------------------------------
REM  Subroutine: copy one file and verify it. Copy only, never re-sign.
REM ---------------------------------------------------------------------
:ucrt_copy_verify
set "UCRT_FILE=%~1"
if not exist "%UCRT_SRC%\%UCRT_FILE%" goto :ucrt_missing_item
copy /B /Y "%UCRT_SRC%\%UCRT_FILE%" "%UCRT_STAGE%\%UCRT_FILE%" >nul
if errorlevel 1 goto :ucrt_copy_fail
"%SIGNTOOL%" verify /pa "%UCRT_STAGE%\%UCRT_FILE%" >nul 2>&1
if errorlevel 1 goto :ucrt_verify_fail
set /a UCRT_N+=1
exit /b 0

:ucrt_no_sdk
echo [ERROR] %%WindowsSdkDir%% is not defined.
echo         Run from "x64 Native Tools Command Prompt for VS", or set it manually.
exit /b 1
:ucrt_no_src
echo [ERROR] SDK UCRT dir not found: %UCRT_SRC%
exit /b 1
:ucrt_no_list
echo [ERROR] 41-item whitelist not found: %UCRT_LIST%
exit /b 1
:ucrt_no_signtool
echo [ERROR] signtool.exe not found. Use a VS developer prompt or add SDK bin\x64 to PATH.
exit /b 1
:ucrt_missing_item
echo [FAIL] SDK is missing whitelist item: %UCRT_FILE%
exit /b 1
:ucrt_copy_fail
echo [FAIL] Copy failed: %UCRT_FILE%
exit /b 1
:ucrt_verify_fail
echo [FAIL] signtool verify /pa failed: %UCRT_FILE%
echo        Build aborted. No re-signing, no skipping.
exit /b 1
:ucrt_bad_count
echo [FAIL] Whitelist count is not 41 (got %UCRT_N%). Build aborted.
exit /b 1
:ucrt_manifest_fail
echo [FAIL] Could not write SHA256SUMS / Release notes.
exit /b 1

:win7_ready

echo [1/1] NSIS -^> setup.exe
set "MAKENSIS_ARGS=/NOCD /DBIN_DIR="%BIN_DIR%" /DWEBVIEW_DIR="%WEBVIEW_DIR%" /DVERSION="%VERSION%" /DARCH="%ARCH%" /DOUT_DIR="%OUT_DIR%""
if not "%VCREDIST%"=="" set "MAKENSIS_ARGS=%MAKENSIS_ARGS% /DVCREDIST="%VCREDIST%""
if not "%UCRT_STAGE%"=="" set "MAKENSIS_ARGS=%MAKENSIS_ARGS% /DUCRT_DIR="%UCRT_STAGE%""
REM /INPUTCHARSET UTF8: the .nsi declares Unicode true but is UTF-8 without BOM.
REM Without this, makensis decodes as ACP and fails with "Bad text encoding".
"%NSIS%\makensis.exe" /INPUTCHARSET UTF8 %MAKENSIS_ARGS% "%ROOT%nsis\DrafftinkWhiteboard.nsi"
if errorlevel 1 exit /b 1

REM ---- Compute SHA256 + build date, write manifest ----
set "EXE=%OUT_DIR%\DrafftinkWhiteboard-%VERSION%-%ARCH%-setup.exe"
set "MANIFEST=%OUT_DIR%\manifest-%ARCH%.txt"

set "EXE_SHA="
for /f "skip=1 tokens=1" %%h in ('certutil -hashfile "%EXE%" SHA256') do if not "%%h"=="" if not defined EXE_SHA set "EXE_SHA=%%h"

REM NOTE: wmic was removed from Win10/11, so it always fails here and leaves
REM build_date empty. Use PowerShell Get-Date instead (ASCII comment on purpose:
REM cmd parses this .bat with the OEM code page).
set "BUILD_DATE="
for /f "usebackq delims=" %%d in (`powershell -NoProfile -Command "Get-Date -Format yyyy-MM-dd"`) do if not defined BUILD_DATE set "BUILD_DATE=%%d"
if not defined BUILD_DATE set "BUILD_DATE=unknown"

REM NOTE: keep parentheses out of this default value. The manifest is written by
REM a ( ... ) > file block; an unescaped ')' inside it closes the block early and
REM silently drops the output redirection, so the manifest never lands on disk.
REM ASCII comment on purpose (cmd parses this .bat with the OEM code page).
set "PICKUP_BASE=UNSET - set env DRAFFTINK_PICKUP_BASE to your archive or Gitee Release URL"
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
echo file    = DrafftinkWhiteboard-%VERSION%-%ARCH%-setup.exe
echo sha256  = %EXE_SHA%
echo local   = %EXE%
) > "%MANIFEST%"

echo ============================================================
echo  Done. Artifact (DO NOT commit to Git; push to archive / Gitee Release):
echo    %EXE%
echo    %MANIFEST%
echo  Upload these to the internal archive / Gitee Release. The 109 runtime
echo  and installer are git-ignored.
echo ============================================================
goto :eof

:usage
echo Usage: build-installers.bat ^<ARCH^> ^<BIN_DIR^> [WEBVIEW_DIR] [VERSION] [ARCHIVE_DIR] [VCREDIST] [UCRT_DIR]
echo   ARCH        = win7 only
echo                 Win10: cd src-tauri, then cargo tauri build --bundles nsis
echo   BIN_DIR     = cargo target dir, e.g. ..\src-tauri\target\x86_64-win7-windows-msvc\release
echo   WEBVIEW_DIR = Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64 dir (optional)
echo   VERSION     = default 0.1.0
echo   ARCHIVE_DIR = internal archive holding the 109 runtime (default ..\..\archive)
echo   VCREDIST    = vc_redist.x64.exe; win7 only, DEFAULT OFF, no auto-lookup (optional)
echo   UCRT_DIR    = Windows Kits\10\Redist\ucrt\DLLs\x64; win7 required
echo                 (auto-detected from SDK or archive\ucrt if omitted)
echo                 41 Microsoft-signed DLLs; signature check fails = build refused
exit /b 1
