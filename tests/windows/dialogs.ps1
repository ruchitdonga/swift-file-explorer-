# Save and Select Folder dialogs through Swift, on real Windows dialogs:
# first with made-up answers, then with the real picker window.
. "$PSScriptRoot\common.ps1"
$files = Join-Path $env:RUNNER_TEMP "save here"; New-Item -ItemType Directory -Force $files, "$files\inner" | Out-Null
"old" | Set-Content "$files\there.txt"; "p" | Set-Content "$files\pic.png"
$pick = Join-Path $env:RUNNER_TEMP "pick.txt"
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"; if (-not (Test-Path $run)) { New-Item -Force $run | Out-Null }
$cfg = Join-Path $env:RUNNER_TEMP "dlgcfg"; New-Item -ItemType Directory -Force $cfg | Out-Null; $env:SWIFT_CONFIG_DIR = $cfg
[IO.File]::WriteAllText("$cfg\settings.toml", "check_updates = false`n")
$out = Join-Path $env:RUNNER_TEMP "out.txt"
function Procs($flag) { @(Get-CimInstance Win32_Process -Filter "Name like 'swift%'" | Where-Object { $_.CommandLine -match $flag }) }
function Ask($kind) {
  Remove-Item $out, "$out.front" -ErrorAction SilentlyContinue
  # The folder dialog of today comes with the newer PowerShell only.
  $ps = if ($kind -eq "folder") { "pwsh" } else { "powershell" }
  $script:p = Start-Process $ps -PassThru -ArgumentList "-Sta -NoProfile -ExecutionPolicy Bypass -File `"$root\tests\windows\dialog.ps1`" -Kind $kind -Out `"$out`" -Dir `"$files`""
}
function Answer($secs = 20) {
  for ($i = 0; $i -lt $secs * 4 -and -not (Test-Path $out); $i++) { Start-Sleep -Milliseconds 250 }
  Start-Sleep -Milliseconds 200
  if (Test-Path $out) { (Get-Content $out) -join "|" } else { $script:n++; Shot "open-$script:n"; [Console]::WriteLine(([W]::Dump() -join "`n")); [W]::CloseDialogs() | Out-Null; Start-Sleep 1; [W]::CloseDialogs() | Out-Null; "STILL OPEN" }
  if (-not $p.HasExited) { Start-Sleep 1; Stop-Process $p -Force -ErrorAction SilentlyContinue }
}
function WaitFor($what, $secs = 15) { for ($i = 0; $i -lt $secs * 4; $i++) { if ([W]::Dump()[0] -match $what) { return $true }; Start-Sleep -Milliseconds 250 }; $false }
function Keys($k, $ms = 900) { [System.Windows.Forms.SendKeys]::SendWait($k); Start-Sleep -Milliseconds $ms }

# What the dialogs look like inside, for the record.
foreach ($k in "save", "folder") { Ask $k; Start-Sleep 6; "== $k"; [W]::Dump(); Shot "windows-$k"; $null = Answer 0 }

$env:SWIFT_FAKE_PICK = $pick
Set-ItemProperty $run SwiftOpenDialogs "`"$swift`" --dialog-agent"
Start-Process $swift "--dialog-agent"; Start-Sleep 2
function Fake($lines) { [IO.File]::WriteAllLines($pick, [string[]]@($lines)) }

Fake @("|type 0", "$files\new.txt"); Ask "save"; $r = Answer; Check "save a new file" ($r -eq "1 $files\new.txt") "$r"
Fake @("|type 1", "$files\page.html"); Ask "save"; $r = Answer; Check "save as another type" ($r -eq "2 $files\page.html") "$r"
Fake @(); Ask "save"; $r = Answer; Check "cancel in Swift cancels Save" ($r -eq "CANCEL") "$r"
Fake "$files\inner"; Ask "folder"; $r = Answer; Check "choose a folder" ($r -eq "$files\inner") "$r"
Fake "|windows"; Ask "save"; Start-Sleep 6; Check "Windows' dialog on request" ([W]::Dump() -match "dialog visible=True") "not shown"; $r = Answer 0

# A file that exists: Windows' own question decides.
Fake @("|type 0", "$files\there.txt"); Ask "save"
Check "asked before replacing" (WaitFor "#32770") "$([W]::Dump()[0])"; Start-Sleep 1; Shot "replace"
Keys "n" 200; Start-Sleep 1; Check "No: nothing is answered yet" (-not (Test-Path $out)) "answered"
Check "and the choice comes back" (WaitFor "#32770") "$([W]::Dump()[0])"; Start-Sleep 1; Keys "y"
$r = Answer; Check "Yes: the file is handed over" ($r -eq "1 $files\there.txt") "$r"

# The real window, in the dialog's folder, with its name and types.
Remove-Item Env:SWIFT_FAKE_PICK
Stop-Process -Id @(Procs "--dialog-agent")[0].ProcessId -Force; Start-Process $swift "--dialog-agent"; Start-Sleep 2
Ask "save"; $ok = WaitFor "Swift" 25; Start-Sleep 5; Shot "swift-save"
Check "Swift opens for Save" $ok "$([W]::Dump()[0])"
Keys "typed name"; Shot "swift-save-typed"; Keys "{ENTER}" 1500
$r = Answer; Check "typed name, Enter" ($r -eq "1 $files\typed name.txt") "$r"
Ask "folder"; $ok = WaitFor "Swift" 25; Start-Sleep 5; Shot "swift-folder"; Check "Swift opens for folders" $ok "$([W]::Dump()[0])"
$null = [W]::Dump(); Get-Process swift | ? { $_.MainWindowTitle -match "folder" } | % { $null = $_.CloseMainWindow() }
$r = Answer; Check "closing the window cancels" ($r -eq "CANCEL") "$r"
Ask "filter"; $ok = WaitFor "Swift" 25; Start-Sleep 5; Shot "swift-open"; Check "Swift opens for Open" $ok "$([W]::Dump()[0])"
Keys "pic"; Keys "{ENTER}" 1500; $r = Answer; Check "typed, Enter" ($r -eq "$files\pic.png") "$r"
$m = @(Procs "--dialog-agent")[0]; "dialog helper: $([math]::Round($m.WorkingSetSize/1MB,1)) MB in use, $([math]::Round($m.PrivatePageCount/1MB,1)) MB its own, $($m.UserModeTime/10000 + $m.KernelModeTime/10000) ms of processor time"

Remove-ItemProperty $run SwiftOpenDialogs -ErrorAction SilentlyContinue; Start-Sleep 7
Check "the helper quits when switched off" (@(Procs "-agent").Count -eq 0) "still there"
"$script:fail failed"; exit $script:fail
