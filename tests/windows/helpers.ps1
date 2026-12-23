# Swift's background helpers against real Windows dialogs. Uses its own
# folder; the registry values it sets are the ones the switches in Settings
# set, on the throwaway test machine.
$ErrorActionPreference = "Continue"
$root = (Get-Location).Path
$bin = Join-Path $env:RUNNER_TEMP "swiftbin"; New-Item -ItemType Directory -Force $bin | Out-Null
Copy-Item target\debug\swift.exe $bin\swift.exe -Force
$swift = "$bin\swift.exe"
$files = Join-Path $env:RUNNER_TEMP "pick files"; New-Item -ItemType Directory -Force $files | Out-Null
"one" | Set-Content "$files\one.txt"; "two" | Set-Content "$files\two two.txt"; "p" | Set-Content "$files\pic.png"
New-Item -ItemType Directory -Force shots | Out-Null
$pick = Join-Path $env:RUNNER_TEMP "pick.txt"; $env:SWIFT_FAKE_PICK = $pick
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
if (-not (Test-Path $run)) { New-Item -Force $run | Out-Null }
$script:fail = 0
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class W {
  delegate bool E(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(E e, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr p, E e, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern int GetDlgCtrlID(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  static string C(IntPtr h){var s=new StringBuilder(256);GetClassName(h,s,256);return s.ToString();}
  static string T(IntPtr h){var s=new StringBuilder(256);GetWindowText(h,s,256);return s.ToString();}
  public static List<string> Dump(){ var o=new List<string>(); o.Add("front: "+C(GetForegroundWindow())+" '"+T(GetForegroundWindow())+"'");
    EnumWindows((h,l)=>{ if(IsWindowVisible(h)&&T(h)!="") o.Add("  top "+h+" "+C(h)+" '"+T(h)+"'"); if(C(h)=="#32770"){ o.Add("dialog visible="+IsWindowVisible(h)+" '"+T(h)+"'"); EnumChildWindows(h,(c,m)=>{var k=C(c); if(k=="Edit"||k=="Button"||k.StartsWith("ComboBox")) o.Add("    "+k+" id=0x"+GetDlgCtrlID(c).ToString("X")+" '"+T(c)+"'"); return true;},IntPtr.Zero);} return true;},IntPtr.Zero); return o; }
  public static int CloseDialogs(){ int n=0; EnumWindows((h,l)=>{ if(C(h)=="#32770"&&IsWindowVisible(h)){n++; PostMessage(h,0x111,(IntPtr)2,IntPtr.Zero);} return true;},IntPtr.Zero); return n; }
}
"@
function Shot($n) { try { $b=[System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $i=New-Object Drawing.Bitmap $b.Width,$b.Height; [Drawing.Graphics]::FromImage($i).CopyFromScreen(0,0,0,0,$i.Size); $i.Save("$root\shots\$n.png")
  $s=New-Object Drawing.Bitmap $i,([int]($b.Width*0.75)),([int]($b.Height*0.75)); $m=New-Object IO.MemoryStream
  $c=[Drawing.Imaging.ImageCodecInfo]::GetImageEncoders()|?{$_.MimeType -eq "image/jpeg"}; $q=New-Object Drawing.Imaging.EncoderParameters 1
  $q.Param[0]=New-Object Drawing.Imaging.EncoderParameter ([Drawing.Imaging.Encoder]::Quality),([long]55); $s.Save($m,$c,$q)
  $t=[Convert]::ToBase64String($m.ToArray()); for($k=0;$k -lt $t.Length;$k+=4000){ [Console]::WriteLine("SHOT:${n}:"+$t.Substring($k,[Math]::Min(4000,$t.Length-$k))) } } catch { "shot failed: $_" } }
function Check($n, $ok, $info) { if ($ok) { "PASS  $n" } else { $script:fail++; "FAIL  $n : $info" } }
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
$null = Dialog "save" "$files\one.txt" 5; Check "Save dialog left alone" $open "it was taken over"
$null = Dialog "folder" "$files\one.txt" 5; Check "folder picker left alone" $open "it was taken over"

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
function Ipc($line) { try { $p = New-Object IO.Pipes.NamedPipeClientStream ".","swift-explorer","InOut"; $p.Connect(2000); $w = [Text.Encoding]::UTF8.GetBytes("$line`n"); $p.Write($w,0,$w.Length); $r = (New-Object IO.StreamReader $p).ReadToEnd(); $p.Dispose(); $r } catch { "no answer: $_" } }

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

# The real picker: type a name, press Enter.
$out = Join-Path $env:RUNNER_TEMP "out-real.txt"; Remove-Item $out -ErrorAction SilentlyContinue
Start-Process powershell -ArgumentList "-Sta -NoProfile -ExecutionPolicy Bypass -File `"$root\tests\windows\dialog.ps1`" -Kind single -Out `"$out`""
Start-Sleep 12; Shot "picker"; $front = [W]::Dump()[0]; $front
Check "picker opens in front" ($front -match "Swift") $front
[System.Windows.Forms.SendKeys]::SendWait("one"); Start-Sleep 1; [System.Windows.Forms.SendKeys]::SendWait("{ENTER}")
for ($i = 0; $i -lt 20 -and -not (Test-Path $out); $i++) { Start-Sleep -Milliseconds 500 }
$r = if (Test-Path $out) { (Get-Content $out) -join "|" } else { "NO ANSWER" }
Check "picking in the real Swift window" ($r -eq "$files\one.txt") "$r"; if ($r -eq "NO ANSWER") { Shot "picker-after"; [W]::Dump(); [W]::CloseDialogs() | Out-Null }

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

Remove-ItemProperty $run SwiftOpenDialogs, SwiftExplorerCatch -ErrorAction SilentlyContinue
Start-Sleep 7
Check "helpers quit when switched off" (@(Procs "-agent").Count -eq 0) "$(@(Procs '-agent').Count) left"
# Uninstalling removes the program folder.
$inst = "$env:LOCALAPPDATA\Programs\Swift"; New-Item -ItemType Directory -Force $inst | Out-Null
Copy-Item $swift "$inst\swift.exe"
Start-Process "$inst\swift.exe" "--uninstall" -WorkingDirectory $inst; Start-Sleep 3
[System.Windows.Forms.SendKeys]::SendWait("{ENTER}"); Start-Sleep 2; Shot "uninstall"
[System.Windows.Forms.SendKeys]::SendWait("{ENTER}"); Start-Sleep 12
Check "uninstall removes the folder" (-not (Test-Path $inst)) "$((Get-ChildItem $inst -ErrorAction SilentlyContinue).Name)"
"$script:fail failed"; exit $script:fail
