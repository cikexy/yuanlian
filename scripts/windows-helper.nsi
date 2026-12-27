Unicode true
!include "LogicLib.nsh"
Name "远联系统助手"
RequestExecutionLevel admin
OutFile "${HELPER_OUT}"
Icon "${ICON_PATH}"
UninstallIcon "${ICON_PATH}"
InstallDir "$PROGRAMFILES64\YuanLianNetwork"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\YuanLianNetwork"
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Function .onInit
  MessageBox MB_YESNO|MB_ICONQUESTION "安装远联系统助手？$\r$\n此可选服务随 Windows 启动，仅通知远联网络可用状态和系统唤醒，不控制桌面。可在已安装的应用中单独卸载。" IDYES +2
  Abort
FunctionEnd

Section
  SetRegView 64
  StrCpy $INSTDIR "$PROGRAMFILES64\YuanLianNetwork"
  nsExec::Exec '"$SYSDIR\sc.exe" query YuanLianNetwork'
  Pop $0
  StrCmp $0 1060 +3
  MessageBox MB_ICONSTOP "助手已安装或无法查询服务。升级前请先在已安装的应用中卸载旧助手。"
  Abort
  SetOutPath "$INSTDIR"
  File /oname=NetworkHelper.exe "${HELPER_EXE}"
  nsExec::Exec '"$SYSDIR\sc.exe" create YuanLianNetwork binPath= "\"$INSTDIR\NetworkHelper.exe\"" start= auto obj= "NT AUTHORITY\LocalService" DisplayName= "远联系统助手"'
  Pop $0
  StrCmp $0 0 +4
  Delete "$INSTDIR\NetworkHelper.exe"
  MessageBox MB_ICONSTOP "无法创建系统助手服务，错误码 $0。"
  Abort
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  WriteRegStr HKLM "${KEY}" "DisplayName" "远联系统助手"
  WriteRegStr HKLM "${KEY}" "DisplayIcon" "$INSTDIR\NetworkHelper.exe"
  WriteRegStr HKLM "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  nsExec::Exec '"$SYSDIR\sc.exe" description YuanLianNetwork "向远联提示网络可用状态和系统唤醒，仅帮助恢复中继连接。"'
  Pop $0
  nsExec::Exec '"$SYSDIR\sc.exe" start YuanLianNetwork'
  Pop $0
  StrCmp $0 0 +2
  MessageBox MB_ICONEXCLAMATION "服务已安装，启动时返回 $0，请在 Windows 服务中检查。"
SectionEnd

Section "Uninstall"
  SetRegView 64
  StrCpy $INSTDIR "$PROGRAMFILES64\YuanLianNetwork"
  nsExec::Exec '"$SYSDIR\sc.exe" stop YuanLianNetwork'
  Pop $0
  nsExec::Exec '"$SYSDIR\sc.exe" delete YuanLianNetwork'
  Pop $0
  StrCmp $0 0 +4
  StrCmp $0 1060 +3
  MessageBox MB_ICONSTOP "服务删除失败，错误码 $0。"
  Abort
  Delete /REBOOTOK "$INSTDIR\NetworkHelper.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${KEY}"
SectionEnd
