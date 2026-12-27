# After choosing a file in Swift for another program (a real Chrome), that
# program must be in front again: not a window that lies behind it, and
# nothing minimized.
. "$PSScriptRoot\common.ps1"
$files = Join-Path $env:RUNNER_TEMP "pick files"; New-Item -ItemType Directory -Force "$files\sub" | Out-Null
"one" | Set-Content "$files\one.txt"; "two" | Set-Content "$files\sub\two.txt"
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
if (-not (Test-Path $run)) { New-Item -Force $run | Out-Null }
$cfg = Join-Path $env:RUNNER_TEMP "swiftcfg"; New-Item -ItemType Directory -Force $cfg | Out-Null; $env:SWIFT_CONFIG_DIR = $cfg
[IO.File]::WriteAllText("$cfg\settings.toml", "check_updates = false`nlast_folder = '$files'`n")
$o = "$bin\old"; New-Item -ItemType Directory -Force $o | Out-Null; Copy-Item "$bin\*.dll" $o
Invoke-WebRequest "https://github.com/ruchitdonga/swift-file-explorer-/releases/download/v0.10.1/swift-windows-x86_64.exe" -OutFile "$o\swift.exe" -UseBasicParsing
function Keys($k) { [System.Windows.Forms.SendKeys]::SendWait($k); Start-Sleep 1 }
function Upload($label, $exe, $mode, $cancel) {
  Get-Process swift, chrome, notepad, node -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  Set-ItemProperty $run SwiftOpenDialogs "`"$exe`" --dialog-agent"
  Start-Process $exe "--dialog-agent"
  Start-Process $exe "`"$files`""; Start-Sleep 5
  Start-Process notepad; Start-Sleep 2
  $out = Join-Path $env:RUNNER_TEMP "front-$label.txt"; Remove-Item $out -ErrorAction SilentlyContinue
  $n = Start-Process node "tests/windows/chrome.mjs `"$out`" hold $mode" -PassThru -WindowStyle Hidden
  Start-Sleep 16; Write-Host "INFO $label open:  $([W]::Tops())"; Shot "front-$label-open"
  if ($cancel) { Keys "%{F4}" } elseif ($mode -eq "folder") {
    if ([W]::Tops() -match "^FRONT=[^>]*Swift") { Keys "^l"; Keys "$files\sub{ENTER}"; Keys "^{ENTER}" } else { Keys "$files\sub{ENTER}"; Keys "{ENTER}" } }
  else { Keys "one"; Keys "{ENTER}" }
  foreach ($i in 1..4) { Start-Sleep -Milliseconds 900; $t = [W]::Tops(); Write-Host "INFO $label after: $t" }
  Shot "front-$label"; $script:got = if (Test-Path $out) { Get-Content $out } else { "" }; $script:tops = $t
}
Upload "old" "$o\swift.exe" ""
Upload "new" $swift ""
Check "Chrome gets the file" ($got -match "one.txt") $got
Check "and is in front again" ($tops -match "^FRONT=Upload") $tops
Check "nothing is minimized" ($tops -notmatch "\[min\]") $tops
Upload "cancel" $swift "" $true
Check "in front again after Cancel" ($tops -match "^FRONT=Upload" -and $tops -notmatch "\[min\]") $tops
Upload "folder-old" "$o\swift.exe" "folder"
Upload "folder" $swift "folder"
Check "a folder upload keeps Chrome in front" ($tops -match "^FRONT=Upload" -and $tops -notmatch "\[min\]") $tops

# Restart as after an update, with other windows open.
foreach ($exe in @($swift)) {
  Get-Process swift, chrome, node -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  Start-Process $exe "`"$files`""; Start-Sleep 6; $null = Ipc "newtab"; Start-Sleep 1
  Write-Host "INFO before restart: $([W]::Tops())"; $null = Ipc "restart"; $bad = ""; $last = ""
  # Nothing at all is in front for a moment while Windows hands over.
  foreach ($i in 1..60) { Start-Sleep -Milliseconds 100; $t = [W]::Tops(); if ($t -ne $last) { Write-Host "INFO restart $($i * 100) ms: $t"; $last = $t }; if ($t -notmatch "^FRONT=( >|[^>]*Swift)") { $bad = $t } }
  Write-Host "INFO after restart: $t"; Check "Swift stays in front while it restarts" (-not $bad) $bad
}
Get-Process swift, notepad -ErrorAction SilentlyContinue | Stop-Process -Force
"$script:fail failed"; exit $script:fail
