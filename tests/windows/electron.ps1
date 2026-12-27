# Choosing files and folders in Swift for a real Electron app (what the
# Claude, Discord and Slack apps are built on), and restarting that app: it
# must be in front afterwards, never minimized or behind another window.
. "$PSScriptRoot\common.ps1"
$app = Join-Path $env:RUNNER_TEMP "electronapp"; Copy-Item "$PSScriptRoot\electron" $app -Recurse
Push-Location $app; npm install --no-audit --no-fund electron@latest 2>&1 | Select-Object -Last 3; if (-not (Test-Path node_modules\electron\dist\electron.exe)) { node node_modules\electron\install.js }; Pop-Location
$electron = "$app\node_modules\electron\dist\electron.exe"; "electron there: $(Test-Path $electron)"
$files = Join-Path $env:RUNNER_TEMP "pick files"; New-Item -ItemType Directory -Force "$files\sub" | Out-Null
"one" | Set-Content "$files\one.txt"; "two" | Set-Content "$files\sub\two.txt"
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
if (-not (Test-Path $run)) { New-Item -Force $run | Out-Null }
$cfg = Join-Path $env:RUNNER_TEMP "swiftcfg"; New-Item -ItemType Directory -Force $cfg | Out-Null; $env:SWIFT_CONFIG_DIR = $cfg
[IO.File]::WriteAllText("$cfg\settings.toml", "check_updates = false`nlast_folder = '$files'`n")
$o = "$bin\old"; New-Item -ItemType Directory -Force $o | Out-Null; Copy-Item "$bin\*.dll" $o
Invoke-WebRequest "https://github.com/ruchitdonga/swift-file-explorer-/releases/download/v0.10.1/swift-windows-x86_64.exe" -OutFile "$o\swift.exe" -UseBasicParsing
function Keys($k) { [System.Windows.Forms.SendKeys]::SendWait($k); Start-Sleep 1 }
function Go($who, $exe, $mode) {
  Get-Process swift, electron, notepad -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  $label = "$who-$mode"
  if ($exe) {
    Set-ItemProperty $run SwiftOpenDialogs "`"$exe`" --dialog-agent"; Set-ItemProperty $run SwiftExplorerCatch "`"$exe`" --explorer-agent"
    Start-Process $exe "--dialog-agent"; Start-Process $exe "--explorer-agent"
    Start-Process $exe "`"$files`""; Start-Sleep 4
  }
  Start-Process notepad; Start-Sleep 2
  # A new profile each time: the app remembers the last folder.
  $env:UP_DATA = Join-Path $env:RUNNER_TEMP "electrondata-$label"; $env:UP_MODE = $mode; $env:UP_OUT = Join-Path $env:RUNNER_TEMP "up-$label.txt"
  Start-Process $electron "`"$app`""; Start-Sleep 11
  $open = [W]::Tops(); Write-Host "INFO $label open:  $open"; Shot "el-$label-open"
  if ($mode -match "folder") {
    # A folder of its own: Windows remembers the last one, and Enter on the
    # folder it already shows does nothing.
    $sub = "$files\sub $label"; New-Item -ItemType Directory -Force $sub | Out-Null; "two" | Set-Content "$sub\two.txt"
    if ($open -match "^FRONT=[^>]*Swift") { Keys "^l"; Keys $sub; Keys "{ENTER}"; Keys "^{ENTER}" }
    else { Keys $sub; Keys "{ENTER}" }
    if (-not (Test-Path $env:UP_OUT)) { Keys "{ENTER}" } }
  elseif ($mode -ne "restart") { if ($open -match "^FRONT=[^>]*Swift") { Keys "^l"; Keys $files; Keys "{ENTER}"; Keys "one" } else { Keys "$files\one.txt" }; Keys "{ENTER}" }
  Start-Sleep 3; $script:tops = [W]::Tops()
  $script:got = if (Test-Path $env:UP_OUT) { Get-Content $env:UP_OUT } else { "NO ANSWER" }
  $ev = if (Test-Path "$env:UP_OUT.events") { (Get-Content "$env:UP_OUT.events") -join "," } else { "" }
  Write-Host "INFO $label after: $tops | got $got | events $ev"; Shot "el-$label"
}
foreach ($mode in "input", "parent", "loose", "inputfolder", "loosefolder", "restart") {
  Go "old" "$o\swift.exe" $mode
  Go "new" $swift $mode
  Check "$mode`: the app gets its answer" ($got -match "one.txt|two.txt|sub|restarted") $got
  Check "$mode`: the app is in front, not minimized" ($tops -match "^FRONT=ElectronApp" -and $tops -notmatch "\[min\]") $tops
  # Without Swift, to compare.
  if ($mode -in "loose", "inputfolder", "restart") { Go "none" $null $mode }
}
Get-Process swift, electron, notepad -ErrorAction SilentlyContinue | Stop-Process -Force
"$script:fail failed"; exit $script:fail
