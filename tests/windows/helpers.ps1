# Swift's background helpers against real Windows dialogs. Uses its own
# folder; the registry values it sets are the ones the switches in Settings
# set, on the throwaway test machine.
. "$PSScriptRoot\common.ps1"
$files = Join-Path $env:RUNNER_TEMP "pick files"; New-Item -ItemType Directory -Force $files | Out-Null
"one" | Set-Content "$files\one.txt"; "two" | Set-Content "$files\two two.txt"; "p" | Set-Content "$files\pic.png"
$pick = Join-Path $env:RUNNER_TEMP "pick.txt"; $env:SWIFT_FAKE_PICK = $pick
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
if (-not (Test-Path $run)) { New-Item -Force $run | Out-Null }
function Dialog($kind, $picked, $secs = 20) {
  [IO.File]::WriteAllLines($pick, [string[]]@($picked))
  $out = Join-Path $env:RUNNER_TEMP "out-$kind.txt"; Remove-Item $out -ErrorAction SilentlyContinue
  $p = Start-Process powershell -PassThru -ArgumentList "-Sta -NoProfile -ExecutionPolicy Bypass -File `"$root\tests\windows\dialog.ps1`" -Kind $kind -Out `"$out`""
  for ($i = 0; $i -lt $secs * 2 -and -not (Test-Path $out); $i++) { Start-Sleep -Milliseconds 500 }
  $script:open = $false
  if (-not (Test-Path $out)) { $script:open = $true; Shot "dialog-$kind"; $script:dump = [W]::Dump(); [W]::CloseDialogs() | Out-Null; Start-Sleep 1 }
  $r = if (Test-Path $out) { (Get-Content $out) -join "|" } else { "STILL OPEN" }
  if (-not $p.HasExited) { Stop-Process $p -Force -ErrorAction SilentlyContinue }
  $r
}
function Procs($flag) { @(Get-CimInstance Win32_Process -Filter "Name like 'swift%'" | Where-Object { $_.CommandLine -match $flag }) }

Set-ItemProperty $run SwiftOpenDialogs "`"$swift`" --dialog-agent"
Start-Process $swift "--dialog-agent"; Start-Sleep 2
Check "dialog helper runs" (@(Procs "--dialog-agent").Count -eq 1) "not running"

$r = Dialog "single" "$files\one.txt"; Check "one file" ($r -eq "$files\one.txt") "$r"; if ($open) { $dump }
$r = Dialog "multi" @("$files\one.txt", "$files\two two.txt"); Check "two files" ($r -eq "$files\one.txt|$files\two two.txt" -or $r -eq "$files\two two.txt|$files\one.txt") "$r"; if ($open) { $dump }
$r = Dialog "filter" "$files\pic.png"; Check "with a type filter" ($r -eq "$files\pic.png") "$r"; if ($open) { $dump }
$r = Dialog "cancelled" @(); Check "cancel in Swift cancels" ($r -eq "CANCEL") "$r"; if ($open) { $dump }
# Save and folder dialogs: dialogs.ps1.

[IO.File]::WriteAllLines($pick, [string[]]@("$files\one.txt", "$files\two two.txt"))
$out = Join-Path $env:RUNNER_TEMP "chrome.txt"; node tests/windows/chrome.mjs $out
$r = Get-Content $out; Check "Chrome upload" ($r -match "one.txt" -and $r -match "two two.txt") "$r"
if ($r -notmatch "one.txt") { Shot "chrome"; [W]::Dump(); [W]::CloseDialogs() | Out-Null }

# An update: the running file is renamed to .old and a new one put there.
$old = @(Procs "--dialog-agent")[0].ProcessId
Rename-Item $swift "swift.exe.old"; Copy-Item "$bin\swift.exe.old" $swift; (Get-Item $swift).LastWriteTime = Get-Date
Start-Sleep 9
$now = @(Procs "--dialog-agent")
Check "helper restarts after an update" ($now.Count -eq 1 -and $now[0].ProcessId -ne $old) "old $old now $($now.ProcessId)"
$r = Dialog "single" "$files\one.txt"; Check "still works after the update" ($r -eq "$files\one.txt") "$r"

# From here on: the real Swift window (software OpenGL next to swift.exe).
Remove-Item Env:SWIFT_FAKE_PICK
$cfg = Join-Path $env:RUNNER_TEMP "swiftcfg"; New-Item -ItemType Directory -Force $cfg | Out-Null; $env:SWIFT_CONFIG_DIR = $cfg
$fwd = $files.Replace("\", "/")
[IO.File]::WriteAllText("$cfg\settings.toml", "last_folder = `"$fwd`"`n")

# Moving over from 0.9.0: its helper keeps the old program running.
Get-Process swift* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
Remove-Item "$bin\swift.exe.old" -Force -ErrorAction SilentlyContinue
Move-Item $swift "$bin\new.exe" -Force
Invoke-WebRequest "https://github.com/ruchitdonga/swift-file-explorer-/releases/download/v0.9.0/swift-windows-x86_64.exe" -OutFile $swift -UseBasicParsing
Start-Process $swift "--dialog-agent"; Start-Sleep 2
$old = @(Procs "--dialog-agent")[0].ProcessId
Rename-Item $swift "swift.exe.old"; Move-Item "$bin\new.exe" $swift; (Get-Item $swift).LastWriteTime = Get-Date
Start-Process $swift "`"$files`"" -RedirectStandardError "$bin\err.txt"; Start-Sleep 9; Shot "swift-main"; Get-Content "$bin\err.txt" -ErrorAction SilentlyContinue
$now = @(Procs "--dialog-agent")
Check "0.9.0 helper is replaced when the new Swift starts" ($old -and $now.Count -eq 1 -and $now[0].ProcessId -ne $old) "old $old now $($now.ProcessId)"
Check "old program file is gone" (-not (Test-Path "$bin\swift.exe.old")) "still there"
$st = Ipc "state"; Check "Swift's window runs" ($st -match '"app":"swift"' -or $st -match "folder") "$st"

# Explorer opens a drive with "C:\": the backslash swallows the quote.
$null = Ipc "quit"; Start-Sleep 3
Start-Process $swift '"C:\"'; Start-Sleep 6; $st = Ipc "state"
Check "opening a drive" ($st -match '"C:(\\\\|/)"') "$st"; Shot "drive"

# The real picker: type a name, press Enter. Another window lies behind the
# program that asks, and must not come to the front afterwards.
$decoy = Start-Process notepad -PassThru
# A cold start can be slow: opening late, it would cover the picker.
for ($i = 0; $i -lt 60 -and -not ([W]::Dump() -match "Notepad"); $i++) { Start-Sleep -Milliseconds 500 }
Start-Sleep 2
function Pick($label) {
  $out = Join-Path $env:RUNNER_TEMP "out-real.txt"; Remove-Item $out, "$out.front" -ErrorAction SilentlyContinue
  Start-Process powershell -ArgumentList "-Sta -NoProfile -ExecutionPolicy Bypass -File `"$root\tests\windows\dialog.ps1`" -Kind single -Out `"$out`""
  Start-Sleep 12; Shot "picker$label"; $script:front = [W]::Dump()[0]
  [System.Windows.Forms.SendKeys]::SendWait("one"); Start-Sleep 1; [System.Windows.Forms.SendKeys]::SendWait("{ENTER}")
  for ($i = 0; $i -lt 20 -and -not (Test-Path $out); $i++) { Start-Sleep -Milliseconds 500 }
  $script:back = if (Test-Path "$out.front") { Get-Content "$out.front" } else { "?" }
  if (Test-Path $out) { (Get-Content $out) -join "|" } else { "NO ANSWER" }
}
$r = Pick ""
Check "picker opens in front" ($front -match "Swift") $front
Check "picking in the real Swift window" ($r -eq "$files\one.txt") "$r"; if ($r -eq "NO ANSWER") { Shot "picker-after"; [W]::Dump(); [W]::CloseDialogs() | Out-Null }
Check "then back to the program that asked" ($back -eq "True") "$back $([W]::Dump()[0])"

Stop-Process $decoy -Force -ErrorAction SilentlyContinue

# "Show in folder" from another app, with an Explorer window already open.
Start-Process explorer.exe "C:\Windows"; Start-Sleep 5
Set-ItemProperty $run SwiftExplorerCatch "`"$swift`" --explorer-agent"
Start-Process $swift "--explorer-agent"; Start-Sleep 2
$sh = New-Object -ComObject Shell.Application
$before = $sh.Windows().Count; "Explorer windows before: $before"
function ShowInFolder($n, $file) {
  Start-Process explorer.exe "/select,`"$file`""
  $st = ""
  for ($i = 0; $i -lt 24; $i++) { Start-Sleep -Milliseconds 500; $st = Ipc "state"; if ($st -match [regex]::Escape((Split-Path $file -Leaf))) { break } }
  Check "$n opens in Swift, file selected" ($st -match [regex]::Escape((Split-Path $file -Leaf))) "$st"
  Start-Sleep 1; Check "$n leaves other Explorer windows" ($sh.Windows().Count -eq $before) "$($sh.Windows().Count) windows, $before before"
}
ShowInFolder "Show in folder" "$files\two two.txt"
ShowInFolder "again" "$files\pic.png"
Shot "show-in-folder"; [W]::Dump()

# Quick search: Alt+Space over another program, twice, then open an app.
Set-ItemProperty $run SwiftQuickSearch "`"$swift`" --quick-agent --key=alt"
Start-Process $swift "--quick-agent"; Start-Sleep 3
function Keys($k) { [System.Windows.Forms.SendKeys]::SendWait($k) }
Keys "% "; Start-Sleep 4
Check "Alt+Space opens quick search" (@(Procs "--quick-search").Count -eq 1) "$([W]::Dump()[0])"
Shot "quick-bar"
Keys "calc"; Start-Sleep 4; Shot "quick-search"
Keys "% "; Start-Sleep 2
Check "Alt+Space again closes it" (@(Procs "--quick-search").Count -eq 0) "still open"
$pads = @(Get-Process notepad -ErrorAction SilentlyContinue).Count
Keys "% "; Start-Sleep 4; Keys "notepad"; Start-Sleep 3; Shot "quick-notepad"; Keys "{ENTER}"
# It fades at once, however long the app takes, and ends when that is there.
Start-Sleep 1; Shot "quick-gone"; $w = [Diagnostics.Stopwatch]::StartNew()
while ($w.Elapsed.TotalSeconds -lt 25 -and @(Procs "--quick-search").Count) { Start-Sleep -Milliseconds 300 }
"quick search ended after about $([math]::Round($w.Elapsed.TotalSeconds + 1, 1)) s"; Start-Sleep 3
Check "Enter starts the app" (@(Get-Process notepad -ErrorAction SilentlyContinue).Count -gt $pads) "$([W]::Dump()[0])"
Check "and closes the window" (@(Procs "--quick-search").Count -eq 0) "still open"
$m = @(Procs "--quick-agent")[0]; "quick search helper: $([math]::Round($m.WorkingSetSize/1MB,1)) MB in use, $([math]::Round($m.PrivatePageCount/1MB,1)) MB its own"
Check "the waiting helper is small" ($m.WorkingSetSize -lt 12MB) "$($m.WorkingSetSize)"
Get-Process notepad -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
# The same where see-through windows don't work: cut to its shape.
$env:SWIFT_NO_GLASS = "1"; Start-Process $swift "--quick-search"; Start-Sleep 4; Keys "calc"; Start-Sleep 3; Shot "quick-cut"; Keys "{ESC}"; Start-Sleep 2
Remove-Item Env:SWIFT_NO_GLASS; Check "Esc closes quick search" (@(Procs "--quick-search").Count -eq 0) "still open"

Remove-ItemProperty $run SwiftOpenDialogs, SwiftExplorerCatch, SwiftQuickSearch -ErrorAction SilentlyContinue
Start-Sleep 7
Check "helpers quit when switched off" (@(Procs "-agent").Count -eq 0) "$(@(Procs '-agent').Count) left"
# Uninstalling removes the program folder.
$inst = "$env:LOCALAPPDATA\Programs\Swift"; New-Item -ItemType Directory -Force $inst | Out-Null
Copy-Item $swift "$inst\swift.exe"
Start-Process "$inst\swift.exe" "--uninstall" -WorkingDirectory $inst; Start-Sleep 3
Shot "uninstall-ask"; (New-Object -ComObject WScript.Shell).AppActivate("Uninstall Swift") | Out-Null; Start-Sleep 1
[System.Windows.Forms.SendKeys]::SendWait("{ENTER}"); Start-Sleep 2; Shot "uninstall"
[System.Windows.Forms.SendKeys]::SendWait("{ENTER}"); Start-Sleep 12
Check "uninstall removes the folder" (-not (Test-Path $inst)) "$((Get-ChildItem $inst -ErrorAction SilentlyContinue).Name)"
"$script:fail failed"; exit $script:fail
