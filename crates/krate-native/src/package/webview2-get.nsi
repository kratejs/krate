  NSISdl::download "https://go.microsoft.com/fwlink/p/?LinkId=2124703" $2
  Pop $1
  ${If} $1 != "success"
    ; It cannot follow every redirect of Microsoft; PowerShell can.
    nsExec::ExecToLog 'powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; (New-Object Net.WebClient).DownloadFile(\"https://go.microsoft.com/fwlink/p/?LinkId=2124703\", \"$2\")"'
    Pop $1
  ${EndIf}
  ${IfNot} ${FileExists} $2
    MessageBox MB_OK|MB_ICONEXCLAMATION "${APPNAME} needs the Microsoft WebView2 Runtime and it could not be downloaded. Install it from https://developer.microsoft.com/microsoft-edge/webview2/ before starting ${APPNAME}." /SD IDOK
    Return
  ${EndIf}
