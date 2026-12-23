; Leaves the version of the WebView2 Runtime in $0, or nothing without one.
; Microsoft documents these keys for each machine and each user.
Function HasWebView2
  StrCpy $0 ""
  SetRegView 32
  ReadRegStr $1 HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  SetRegView 64
  ${If} $1 != ""
  ${AndIf} $1 != "0.0.0.0"
    StrCpy $0 $1
  ${EndIf}
  ${If} $0 == ""
    ReadRegStr $1 HKCU "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
    ${If} $1 != ""
    ${AndIf} $1 != "0.0.0.0"
      StrCpy $0 $1
    ${EndIf}
  ${EndIf}
FunctionEnd

Function EnsureWebView2
  Call HasWebView2
  ${If} $0 != ""
    DetailPrint "Microsoft WebView2 Runtime $0 is installed"
    Return
  ${EndIf}
  DetailPrint "Installing the Microsoft WebView2 Runtime"
  InitPluginsDir
  StrCpy $2 "$PLUGINSDIR\MicrosoftEdgeWebview2Setup.exe"
@get@  ExecWait '"$2" /silent /install' $1
  Delete $2
  Call HasWebView2
  ${If} $0 == ""
    DetailPrint "The WebView2 Runtime installer exited with code $1 and the runtime is still missing"
    MessageBox MB_OK|MB_ICONEXCLAMATION "The Microsoft WebView2 Runtime could not be installed (exit code $1). Install it from https://developer.microsoft.com/microsoft-edge/webview2/ before starting ${APPNAME}." /SD IDOK
  ${Else}
    DetailPrint "Microsoft WebView2 Runtime $0 installed"
  ${EndIf}
FunctionEnd
