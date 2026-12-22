VIAddVersionKey "CompanyName" "yhxglsa2016"
VIAddVersionKey "Comments" "适用于 Windows 的 TeamSpeak 语音状态悬浮窗"

; Earlier Chinese-only installers saved 2052. Let interactive upgrades choose again.
!define MUI_LANGDLL_ALWAYSSHOW
!define MUI_LANGDLL_WINDOWTITLE "安装语言 / Installer Language"
!define MUI_LANGDLL_INFO "请选择语言 / Select a language"

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    Push $0
    ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "TeamSpeakOverlay"
    ; Match the complete command written by system/autostart.rs.
    ${If} $0 == '$\"$INSTDIR\${MAINBINARYNAME}.exe$\" --autostart'
      DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "TeamSpeakOverlay"
    ${EndIf}
    Pop $0

    ${If} $DeleteAppDataCheckboxState = 1
      SetShellVarContext current
      RmDir /r "$APPDATA\TeamSpeakOverlay"
    ${EndIf}
  ${EndIf}
!macroend
