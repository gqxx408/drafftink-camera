; Drafftink Whiteboard —— NSIS 安装包脚本（Unicode，SimpChinese）。
; 只打包「主程序 exe + WebView2 固定运行时文件夹 + 图标 + 快捷方式」。
;
; 由 makensis 注入的 /D 变量：
;   BIN_DIR       含 drafftink-whiteboard.exe 的目录（cargo 产物目录）
;   WEBVIEW_DIR   Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64 目录
;   VERSION       版本号（默认 0.1.0）
;   ARCH          win7 / win10（仅用于输出文件名区分；二进制由 BIN_DIR 决定）
;   OUT_DIR       安装包输出目录
;
; 用法示例：
;   makensis /DBIN_DIR="..\src-tauri\target\x86_64-win7-windows-msvc\release" ^
;            /DWEBVIEW_DIR="..\src-tauri\Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64" ^
;            /DVERSION=0.1.0 /DARCH=win7 /DOUT_DIR=out DrafftinkWhiteboard.nsi

Unicode true
SetCompressor /SOLID lzma

!define PRODUCT_NAME   "Drafftink Whiteboard"
!define PUBLISHER      "Drafftink"
!define MAIN_EXE       "drafftink-whiteboard.exe"
!define WEBVIEW_FOLDER "Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64"
!define GUID          "66CEE304-58DE-4B7F-A1A3-FF85DA435F67"
!define UNINST_KEY    "Software\Microsoft\Windows\CurrentVersion\Uninstall\{${GUID}}"

!ifndef VERSION
  !define VERSION "0.1.0"
!endif
!ifndef ARCH
  !define ARCH "win10"
!endif
!ifndef OUT_DIR
  !define OUT_DIR "out"
!endif

Name "${PRODUCT_NAME}"
OutFile "${OUT_DIR}\${PRODUCT_NAME}-${VERSION}-${ARCH}-setup.exe"
InstallDir "$PROGRAMFILES64\${PRODUCT_NAME}"
RequestExecutionLevel admin          ; 全机房部署：按每台机器（per-machine）安装

!include "MUI2.nsh"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Section "Main" SEC_MAIN
  SetOutPath "$INSTDIR"
  File "${BIN_DIR}\${MAIN_EXE}"

  ; WebView2 固定运行时（离线分发，不依赖系统 WebView2）
  SetOutPath "$INSTDIR\${WEBVIEW_FOLDER}"
  File /r "${WEBVIEW_DIR}\*.*"

  ; 快捷方式
  SetOutPath "$INSTDIR"
  CreateDirectory "$SMPROGRAMS\${PRODUCT_NAME}"
  CreateShortcut "$SMPROGRAMS\${PRODUCT_NAME}\${PRODUCT_NAME}.lnk" "$INSTDIR\${MAIN_EXE}"
  CreateShortcut "$DESKTOP\${PRODUCT_NAME}.lnk" "$INSTDIR\${MAIN_EXE}"

  ; 控制面板 / 卸载信息
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayName"     "${PRODUCT_NAME}"
  WriteRegStr HKLM "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayVersion"  "${VERSION}"
  WriteRegStr HKLM "${UNINST_KEY}" "Publisher"       "${PUBLISHER}"
  WriteRegStr HKLM "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoRepair" 1
  WriteUninstaller "$INSTDIR\uninstall.exe"
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\${MAIN_EXE}"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$SMPROGRAMS\${PRODUCT_NAME}\${PRODUCT_NAME}.lnk"
  Delete "$DESKTOP\${PRODUCT_NAME}.lnk"
  RMDir /r "$INSTDIR\${WEBVIEW_FOLDER}"
  RMDir "$SMPROGRAMS\${PRODUCT_NAME}"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${UNINST_KEY}"
SectionEnd
