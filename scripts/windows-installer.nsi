; 远联 — Windows 安装包（NSIS 3 / Unicode）
;
; 每用户安装（不需要管理员权限）：默认安装到 %LOCALAPPDATA%\Programs\YuanLian，
; 创建开始菜单与可选的桌面快捷方式，注册“应用和功能”里的卸载项，并可选写入
; 当前用户的 Windows 启动项（HKCU\...\Run\YuanLian，与客户端设置页同一位置）。
;
; 由 scripts/build-dist.sh 调用：
;   makensis /DVERSION=0.10.0 /DSOURCE_EXE=... /DICON_PATH=... /DREADME_PATH=... \
;            /DOUT_FILE=... scripts/windows-installer.nsi

!include "MUI2.nsh"

Unicode true
ManifestDPIAware true
ManifestSupportedOS win10

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!ifndef SOURCE_EXE
  !define SOURCE_EXE "../client/target/x86_64-pc-windows-gnu/release/yuanlian.exe"
!endif
!ifndef ICON_PATH
  !define ICON_PATH "../client/assets/AppIcon.ico"
!endif
!ifndef README_PATH
  !define README_PATH "../packaging/README.txt"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "../dist/YuanLian-Setup-${VERSION}-x64.exe"
!endif

!define APP_NAME "远联"
!define APP_EXE "远联.exe"
!define APP_ID "YuanLian"
!define APP_PUBLISHER "YuanLian"
!define APP_URL "https://github.com/cikexy/yuanlian"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\YuanLian"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define START_MENU_DIR "$SMPROGRAMS\远联"

Name "${APP_NAME}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\YuanLian"
InstallDirRegKey HKCU "Software\YuanLian" "InstallDir"
RequestExecutionLevel user
ShowInstDetails show
ShowUninstDetails show
SetCompressor /SOLID lzma

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=2052 "ProductName" "远联"
VIAddVersionKey /LANG=2052 "FileDescription" "远联 安装包"
VIAddVersionKey /LANG=2052 "CompanyName" "YuanLian"
VIAddVersionKey /LANG=2052 "LegalCopyright" "Copyright (c) YuanLian"
VIAddVersionKey /LANG=2052 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=2052 "ProductVersion" "${VERSION}"

!define MUI_ICON "${ICON_PATH}"
!define MUI_UNICON "${ICON_PATH}"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "安装 远联 ${VERSION}"
!define MUI_WELCOMEPAGE_TEXT "远联是一个无需注册登录的跨平台远程桌面客户端：同一个程序既能接受别人的远程协助，也能远程控制另一台电脑。$\r$\n$\r$\n安装只需要当前用户权限，不会修改系统目录或其他用户。$\r$\n$\r$\n点击「下一步」继续。"
!define MUI_DIRECTORYPAGE_TEXT_TOP "请选择远联的安装位置。可以安装到任意当前用户有写入权限的文件夹；默认安装到当前用户的本地程序目录，不需要管理员权限。"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "立即启动 远联"
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\使用说明.txt"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "查看使用说明"
!define MUI_FINISHPAGE_LINK "访问 GitHub 仓库（cikexy/yuanlian）"
!define MUI_FINISHPAGE_LINK_LOCATION "https://github.com/cikexy/yuanlian"
!define MUI_FINISHPAGE_NOREBOOTSUPPORT

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

!include "LogicLib.nsh"

!macro CheckClosed
  check_running:
  FindWindow $0 "" "远联"
  StrCmp $0 0 0 running
  FindWindow $0 "" "远联 YuanLian"
  StrCmp $0 0 closed
  running:
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "请先退出远联（含托盘中的远联），然后重试。" /SD IDCANCEL IDRETRY check_running
  Abort
  closed:
!macroend

Section "远联 主程序（必需）" SEC_MAIN
  SectionIn RO
  !insertmacro CheckClosed
  SetOutPath "$INSTDIR"
  SetOverwrite on
  File "/oname=${APP_EXE}" "${SOURCE_EXE}"
  !ifdef HELPER_SETUP
    File "/oname=远联系统助手安装.exe" "${HELPER_SETUP}"
  !endif
  ReadRegStr $0 HKCU "Software\YuanLian" "InstallDir"
  ${If} $0 != ""
    Delete "$DESKTOP\远联 YuanLian.lnk"
    Delete "$SMPROGRAMS\远联 YuanLian\远联 YuanLian.lnk"
    Delete "$SMPROGRAMS\远联 YuanLian\卸载 远联 YuanLian.lnk"
    RMDir "$SMPROGRAMS\远联 YuanLian"
    ${If} $0 == $INSTDIR
      Delete "$INSTDIR\yuanlian.exe"
    ${EndIf}
  ${EndIf}
  File /oname=AppIcon.ico "${ICON_PATH}"
  File /oname=使用说明.txt "${README_PATH}"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Install location + Apps & Features entry.
  WriteRegStr HKCU "Software\YuanLian" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" 12000

  ; Start menu folder and shortcuts.
  CreateDirectory "${START_MENU_DIR}"
  CreateShortCut "${START_MENU_DIR}\远联.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  CreateShortCut "${START_MENU_DIR}\卸载 远联.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\${APP_EXE}" 0
SectionEnd

Section "创建桌面快捷方式" SEC_DESKTOP
  CreateShortCut "$DESKTOP\远联.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
SectionEnd

Section /o "登录 Windows 后启动到托盘" SEC_STARTUP
  WriteRegStr HKCU "${RUN_KEY}" "${APP_ID}" '"$INSTDIR\${APP_EXE}" --tray'
SectionEnd

Function .onInit
  ReadRegStr $0 HKCU "${RUN_KEY}" "${APP_ID}"
  ${If} $0 != ""
    SectionSetFlags ${SEC_STARTUP} ${SF_SELECTED}
  ${EndIf}
  ReadRegStr $0 HKCU "Software\YuanLian" "InstallDir"
  ${If} $0 != ""
    IfFileExists "$DESKTOP\远联 YuanLian.lnk" done
    IfFileExists "$DESKTOP\远联.lnk" done
    SectionSetFlags ${SEC_DESKTOP} 0
  ${EndIf}
  done:
FunctionEnd

Section "-StartupChoice"
  SectionGetFlags ${SEC_STARTUP} $0
  IntOp $0 $0 & ${SF_SELECTED}
  ${If} $0 == 0
    DeleteRegValue HKCU "${RUN_KEY}" "${APP_ID}"
  ${EndIf}
SectionEnd

LangString DESC_SEC_MAIN ${LANG_SIMPCHINESE} "远联主程序、使用说明和卸载程序。同一个客户端既可以接受远程协助，也可以远程控制其他电脑。"
LangString DESC_SEC_DESKTOP ${LANG_SIMPCHINESE} "在当前用户的桌面创建「远联」快捷方式。"
LangString DESC_SEC_STARTUP ${LANG_SIMPCHINESE} "登录 Windows 后自动在后台启动远联，方便随时接受远程协助。写入当前用户的启动项，与客户端「设置」中的开关等效。"
LangString DESC_SEC_MAIN ${LANG_ENGLISH} "YuanLian client, user guide and uninstaller."
LangString DESC_SEC_DESKTOP ${LANG_ENGLISH} "Create a desktop shortcut for YuanLian."
LangString DESC_SEC_STARTUP ${LANG_ENGLISH} "Start YuanLian automatically when you sign in to Windows."

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_MAIN} $(DESC_SEC_MAIN)
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_DESKTOP} $(DESC_SEC_DESKTOP)
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_STARTUP} $(DESC_SEC_STARTUP)
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Function un.onInit
  SetShellVarContext current
FunctionEnd

Section "Uninstall"
  !insertmacro CheckClosed

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\AppIcon.ico"
  Delete "$INSTDIR\远联系统助手安装.exe"
  Delete "$INSTDIR\使用说明.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  Delete "${START_MENU_DIR}\远联.lnk"
  Delete "${START_MENU_DIR}\卸载 远联.lnk"
  RMDir "${START_MENU_DIR}"
  Delete "$DESKTOP\远联.lnk"

  DeleteRegValue HKCU "${RUN_KEY}" "${APP_ID}"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "Software\YuanLian"

  ; %APPDATA%\yuanlian\remote holds config.json / history.json and is kept on
  ; purpose so reinstalling keeps saved devices and remembered passwords.
  MessageBox MB_OK|MB_ICONINFORMATION "远联已卸载。若安装了可选的远联系统助手，可在系统设置中单独卸载。$\r$\n$\r$\n本机的设置、设备列表和已记住的验证码仍保留在用户 AppData 目录中，重新安装后会自动恢复。" /SD IDOK
SectionEnd

Function .onInstSuccess
  ; Let Explorer refresh shortcut icons that were just written.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, i 0, i 0)'
FunctionEnd
