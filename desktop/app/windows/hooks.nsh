; 게시판 데이터(%LOCALAPPDATA%\AINoto)는 제거 화면에서 데이터 삭제를 고르고 한 번 더 확인했을 때만 지운다.
; Tauri 템플릿이 직접 지우는 것은 앱 식별자 폴더(화면 캐시)뿐이다.

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "게시판 데이터까지 지울까요?$\n$\n글·회원·첨부 파일과 이 PC 의 백업, 설정 파일(.env)이 모두 사라지고 되돌릴 수 없습니다.$\n$LOCALAPPDATA\AINoto$\n$\n'아니요'를 누르면 앱만 제거하고 데이터는 남깁니다." /SD IDYES IDYES ainoto_delete_data
      StrCpy $DeleteAppDataCheckboxState 0
    ainoto_delete_data:
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    SetShellVarContext current
    RMDir /r "$LOCALAPPDATA\AINoto"
    ${If} ${FileExists} "$LOCALAPPDATA\AINoto\*.*"
      MessageBox MB_OK|MB_ICONEXCLAMATION "일부 데이터를 지우지 못했습니다. 아래 폴더를 직접 지워 주세요.$\n$LOCALAPPDATA\AINoto" /SD IDOK
    ${EndIf}
  ${EndIf}
!macroend
