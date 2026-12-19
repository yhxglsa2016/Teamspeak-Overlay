VIAddVersionKey "CompanyName" "yhxglsa2016"
VIAddVersionKey "Comments" "适用于 Windows 的 TeamSpeak 语音状态悬浮窗"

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
