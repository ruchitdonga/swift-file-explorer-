# Everyday use of the real Swift window on Windows, with keys and mouse:
# files, clipboard, Recycle Bin, Windows' own menu, dragging to and from
# another app, a network drive and Win+E.
. "$PSScriptRoot\common.ps1"
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Threading; using System.Text;
public static class M {
  [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, int x, int y, uint d, UIntPtr e);
  [DllImport("user32.dll")] static extern void keybd_event(byte k, byte s, uint f, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int t, uint f);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr p, IntPtr a, string c, string t);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  static void B(uint f){ mouse_event(f,0,0,0,UIntPtr.Zero); Thread.Sleep(80); }
  public static void Click(int x,int y){ SetCursorPos(x,y); Thread.Sleep(150); B(2); B(4); Thread.Sleep(300); }
  public static void Drag(int x,int y,int u,int v){ SetCursorPos(x,y); Thread.Sleep(200); B(2);
    for(int i=1;i<=30;i++){ SetCursorPos(x+(u-x)*i/30,y+(v-y)*i/30); mouse_event(1,0,0,0,UIntPtr.Zero); Thread.Sleep(40);} Thread.Sleep(700); B(4); Thread.Sleep(900); }
  // Moves in the input stream, in order with the buttons, as a real mouse does.
  [DllImport("user32.dll")] static extern int GetSystemMetrics(int i);
  static void Move(int x,int y){ int w=GetSystemMetrics(0), h=GetSystemMetrics(1); mouse_event(0x8001,(x*65536+w-1)/w,(y*65536+h-1)/h,0,UIntPtr.Zero); }
  public static void Press(int x,int y,int dx,int hold){ Move(x,y); mouse_event(2,0,0,0,UIntPtr.Zero); Thread.Sleep(hold/2);
    for(int i=1;i<=4;i++){ Move(x+dx*i/4,y); Thread.Sleep(15);} Thread.Sleep(hold/2); mouse_event(4,0,0,0,UIntPtr.Zero); Thread.Sleep(900); }
  public static void WinE(){ keybd_event(0x5B,0,0,UIntPtr.Zero); keybd_event(0x45,0,0,UIntPtr.Zero); Thread.Sleep(60); keybd_event(0x45,0,2,UIntPtr.Zero); keybd_event(0x5B,0,2,UIntPtr.Zero); }
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L,T,Rt,B; }
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r);
  public static int[] Rect(long h){ R r; GetWindowRect((IntPtr)h, out r); return new int[]{r.L,r.T,r.Rt,r.B}; }
  public static bool Visible(long h){ return IsWindowVisible((IntPtr)h); }
  public static bool MenuOpen(){ IntPtr h=IntPtr.Zero; while((h=FindWindowEx(IntPtr.Zero,h,"#32768",null))!=IntPtr.Zero) if(IsWindowVisible(h)) return true; return false; }
}
"@
$cfg = Join-Path $env:RUNNER_TEMP "daycfg"; New-Item -ItemType Directory -Force $cfg | Out-Null; $env:SWIFT_CONFIG_DIR = $cfg
$d = Join-Path $env:RUNNER_TEMP "day"; New-Item -ItemType Directory -Force $d, "$d-other" | Out-Null
"a" | Set-Content "$d\alpha.txt"; "b" | Set-Content "$d\beta.txt"; "o" | Set-Content "$d-other\outside.txt"; "g" | Set-Content "$d-other\given.txt"
[IO.File]::WriteAllText("$cfg\settings.toml", "check_updates = false`nanimations = false`nwindow_size = [760.0, 700.0]`n")
function Keys($k, $ms = 900) { [System.Windows.Forms.SendKeys]::SendWait($k); Start-Sleep -Milliseconds $ms }
function Sel($p) { $null = Ipc "open $p"; Start-Sleep -Milliseconds 1200 }
Start-Process $swift "`"$d`"" -RedirectStandardError "$bin\err.txt"; Start-Sleep 7
$st = Ipc "state"; $h = [int64]([regex]::Match($st, '"hwnd":(\d+)').Groups[1].Value)
$null = [M]::SetWindowPos([IntPtr]$h, [IntPtr]::Zero, 100, 6, 0, 0, 5); Start-Sleep 1 # clear of the taskbar
$wr = [M]::Rect($h); $x0 = $wr[0]; $y0 = $wr[1]; "row: window at $wr"; Shot "day-start"
Check "Swift knows its own window" (($wr[2] - $wr[0]) -gt 400) "$wr"
# The middle of the name in row $i of the list.
function Row($i) { @(($x0 + 290), ($y0 + 175 + 34 * $i)) }

Sel "$d\alpha.txt"; Keys "^c"
$c = [System.Windows.Forms.Clipboard]::GetFileDropList(); Check "copied files reach other apps" ($c -contains "$d\alpha.txt") "$c"
Keys "^v" 1500; Check "paste a copy next to it" ((Get-ChildItem $d -Filter "alpha*").Count -eq 2) "$((Get-ChildItem $d).Name)"
Sel "$d\alpha.txt"; Keys "{F2}"; Keys "^a"; Keys "renamed.txt"; Keys "{ENTER}" 1500
Check "rename" ((Test-Path "$d\renamed.txt") -and -not (Test-Path "$d\alpha.txt")) "$((Get-ChildItem $d).Name)"
Keys "^z" 1500; Check "undo rename" (Test-Path "$d\alpha.txt") "$((Get-ChildItem $d).Name)"
$l = New-Object Collections.Specialized.StringCollection; $null = $l.Add("$d-other\outside.txt"); [System.Windows.Forms.Clipboard]::SetFileDropList($l)
Keys "^v" 1500; Check "paste files copied in another app" ((Test-Path "$d\outside.txt") -and (Test-Path "$d-other\outside.txt")) "$((Get-ChildItem $d).Name)"
Keys "^+n" 1200; Keys "Made here"; Keys "{ENTER}" 1200; Check "new folder" (Test-Path "$d\Made here") "$((Get-ChildItem $d).Name)"

Sel "$d\beta.txt"; Keys "{DEL}" 2500
$rb = (New-Object -ComObject Shell.Application).Namespace(10)
Check "delete goes to the Recycle Bin" (-not (Test-Path "$d\beta.txt") -and @($rb.Items() | ? { $_.Name -like "beta*" }).Count -ge 1) "$(@($rb.Items() | % { $_.Name }))"
Keys "^z" 2500; Check "undo brings it back" ((Test-Path "$d\beta.txt") -and (Get-Content "$d\beta.txt") -eq "b") "$((Get-ChildItem $d).Name)"

Sel "$d\beta.txt"; Keys "+{F10}" 4000; Check "Windows' own menu opens" ([M]::MenuOpen()) "no menu"; Shot "day-menu"
# A second Esc only while the menu is open: Swift itself would unselect.
Keys "{ESC}" 800; if ([M]::MenuOpen()) { Keys "{ESC}" 500 }; Check "and closes" (-not [M]::MenuOpen()) "still open"
$st = Ipc "state"; Check "Swift answers after the menu" ($st -match "beta") "$st"
Sel "$d\beta.txt"; Keys "%{ENTER}" 3000; Shot "day-properties"; [W]::Dump() | ? { $_ -match "ropert|front" }; Keys "{ESC}"

# Closing tabs with the mouse. Tabs are 214 apart; the x of tab $i:
function TabX($i) { @(($x0 + 203 + 214 * $i), ($y0 + 23)) }
function Folder { [regex]::Match((Ipc "state"), '"folder":"([^"]*)"').Groups[1].Value }
$null = Ipc "open $d"; $null = Ipc "newtab $d-other\given.txt"; Start-Sleep 2; Shot "day-tabs"
Check "two tabs, a file selected" ((Folder) -like "*day-other") "$(Ipc 'state')"
[M]::Click(($x0 + 691), ($y0 + 624)); $st = Ipc "state"; Check "the floating bar's x clears the selection" ($st -match '"selected":\[\]') "$st"; Shot "day-barclosed"
$t = TabX 1; [M]::Click($t[0], $t[1]); Start-Sleep 1; Check "then the tab closes" ((Folder) -like "*day") "$(Ipc 'state')"; Shot "day-tabclosed"
foreach ($c in @(@("a quick click", 0, 10), @("a click that moves a little", 9, 60), @("a long press", 0, 1400))) {
  $null = Ipc "newtab $d-other"; Start-Sleep 1; [Windows.Forms.Cursor]::Position = New-Object Drawing.Point ($x0 + 400), ($y0 + 400); Start-Sleep -Milliseconds 400
  $t = TabX 1; [M]::Press($t[0], $t[1], $c[1], $c[2]); Check "$($c[0]) closes the tab" ((Folder) -like "*day") "$(Ipc 'state')"
}

# To and from another app with the mouse. Rows sit right of the sidebar.
$out = Join-Path $env:RUNNER_TEMP "dropped.txt"; Remove-Item $out -ErrorAction SilentlyContinue
$box = Start-Process powershell -PassThru -ArgumentList "-Sta -NoProfile -ExecutionPolicy Bypass -File `"$root\tests\windows\dropbox.ps1`" -Out `"$out`" -Give `"$d-other\given.txt`" -X 800 -Y 200"
Start-Sleep 4; $null = Ipc "open $d"; Start-Sleep 1
# Rows: the folder "Made here", alpha (2), alpha, beta, outside.
$r = Row 2; [M]::Click($r[0], $r[1]); $st = Ipc "state"; "row: $st"
[M]::Drag($r[0], $r[1], 900, 330); Shot "day-dragout"
Check "drag out to another app" ((Test-Path $out) -and (Get-Content $out) -like "$d\*") "$(Get-Content $out -ErrorAction SilentlyContinue)"
Check "the dragged file is still here" ((Get-ChildItem $d).Count -ge 5) "$((Get-ChildItem $d).Name)"
$r = Row 7; [M]::Drag(900, 330, $r[0], $r[1]); Start-Sleep 1; Shot "day-dragin"
Check "drag in from another app" ((Test-Path "$d\given.txt") -and (Test-Path "$d-other\given.txt")) "$((Get-ChildItem $d).Name)"
Remove-Item "$d\given.txt" -ErrorAction SilentlyContinue; "g" | Set-Content "$d-other\given.txt"; Start-Sleep 2
$r = Row 0; [M]::Drag(900, 330, $r[0], $r[1]); Start-Sleep 1; Shot "day-dragfolder"
Check "drop on a folder goes into that folder" ((Test-Path "$d\Made here\given.txt") -and -not (Test-Path "$d\given.txt")) "$((Get-ChildItem $d -Recurse).FullName)"
$n = (Get-ChildItem $d -Recurse).Count; $r = Row 2; [M]::Drag($r[0], $r[1], $r[0], $r[1] + 170); Start-Sleep 1
Check "a drag inside the same folder changes nothing" ((Get-ChildItem $d -Recurse).Count -eq $n) "$((Get-ChildItem $d -Recurse).FullName)"
$r = Row 2; [M]::Drag($r[0], $r[1], ($x0 + 290), ($y0 + 175)); Start-Sleep 1
Check "drag onto a folder moves it there" ((Test-Path "$d\Made here\alpha.txt") -and -not (Test-Path "$d\alpha.txt")) "$((Get-ChildItem $d -Recurse).FullName)"
Stop-Process $box -Force -ErrorAction SilentlyContinue

# Cleaning memory: an idle app that holds 300 MB, first skipped, then cleaned.
Copy-Item "$env:WINDIR\System32\WindowsPowerShell\v1.0\powershell.exe" "$bin\hog app.exe"
$hog = Start-Process "$bin\hog app.exe" -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile -Command "$b = New-Object byte[] 300MB; for ($i = 0; $i -lt $b.Length; $i += 4096) { $b[$i] = 1 }; Start-Sleep 300; $b.Length"'
for ($i = 0; $i -lt 40; $i++) { Start-Sleep 1; $hog.Refresh(); if ($hog.WorkingSet64 -gt 330MB) { break } }
$full = $hog.WorkingSet64
$p = Start-Process $swift "--clean-memory 1 `"HOG app.exe`"" -PassThru -Wait; $hog.Refresh()
Check "a skipped app keeps its memory" ($p.ExitCode -eq 0x4000 -and $hog.WorkingSet64 -gt 300MB) "exit $($p.ExitCode), $full -> $($hog.WorkingSet64)"
$p = Start-Process $swift "--clean-memory 1" -PassThru -Wait; $hog.Refresh()
Check "an idle app gives memory back" ($p.ExitCode -eq 0x4000 -and $hog.WorkingSet64 -lt 100MB -and -not $hog.HasExited) "exit $($p.ExitCode), $full -> $($hog.WorkingSet64)"
foreach ($a in 2, 4, 8, 16, 32, 64, 128) { $p = Start-Process $swift "--clean-memory $a" -PassThru -Wait; Check "memory area $a cleans" ($p.ExitCode -eq 0x4000) ("exit 0x{0:X}" -f $p.ExitCode) }
$null = Ipc "open $d"; Start-Sleep 1; Keys "^k" 800; Keys "go to memory" 800; Keys "{ENTER}" 3500; Shot "day-memory"
Keys "^k" 800; Keys "clean memory now" 800; Keys "{ENTER}" 9000; Shot "day-memory-cleaned"
$st = Ipc "state"; Check "Swift answers after cleaning" ($st -match '"app":"swift"') "$st"
Stop-Process $hog -Force -ErrorAction SilentlyContinue

# A network drive (this machine's own share).
net use Z: \\localhost\C$ 2>&1 | Out-Null
if (Test-Path Z:\) {
  $null = Ipc "open Z:\Windows"; Start-Sleep 4; $st = Ipc "state"; Check "open a network drive" ($st -match 'Z:') "$st"; Shot "day-network"
  $null = Ipc "open \\localhost\C$\Windows"; Start-Sleep 3; $st = Ipc "state"; Check "open a network path" ($st -match 'localhost') "$st"
} else { Check "network drive made for the test" $false "net use failed" }
net use Z: /delete /y 2>&1 | Out-Null

# Win+E, set up the way the switch in Settings does it.
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"; if (-not (Test-Path $run)) { New-Item -Force $run | Out-Null }
$adv = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced"
Set-ItemProperty $run SwiftWinE "`"$swift`" --win-e-agent"; Set-ItemProperty $adv DisabledHotkeys "E"
Get-Process explorer | Stop-Process -Force; Start-Sleep 5
if (-not (Get-Process explorer -ErrorAction SilentlyContinue)) { Start-Process explorer.exe; Start-Sleep 5 }
Start-Process $swift "--win-e-agent"; Start-Sleep 7
$null = Ipc "open $d"; Start-Sleep 1; [M]::WinE(); Start-Sleep 3
$st = Ipc "state"; $front = [W]::Dump()[0]; Check "Win+E opens Swift" ($front -match "Swift" -and $st -match '"folder":null') "$front $st"; Shot "day-wine"
Remove-ItemProperty $run SwiftWinE; Remove-ItemProperty $adv DisabledHotkeys
$null = Ipc "quit"; Get-Content "$bin\err.txt" -ErrorAction SilentlyContinue

# Automatic cleaning: the watcher looks every 20 seconds.
Start-Sleep 3; Add-Content "$cfg\settings.toml" ""; $t = [IO.File]::ReadAllText("$cfg\settings.toml")
[IO.File]::WriteAllText("$cfg\settings.toml", ($t -replace 'memory_auto_below = \d+', 'memory_auto_below = 99'))
$hog = Start-Process "$bin\hog app.exe" -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile -Command "$b = New-Object byte[] 300MB; for ($i = 0; $i -lt $b.Length; $i += 4096) { $b[$i] = 1 }; Start-Sleep 300; $b.Length"'
for ($i = 0; $i -lt 40; $i++) { Start-Sleep 1; $hog.Refresh(); if ($hog.WorkingSet64 -gt 330MB) { break } }
$full = $hog.WorkingSet64; Start-Sleep 2
Start-Process $swift "`"$d`""; for ($i = 0; $i -lt 45; $i++) { Start-Sleep 1; $hog.Refresh(); if ($hog.WorkingSet64 -lt 100MB) { break } }
Start-Sleep 2; Shot "day-memory-auto"
Check "automatic cleaning" ($full -gt 300MB -and $hog.WorkingSet64 -lt 100MB) "$full -> $($hog.WorkingSet64) after $i s; $(Select-String memory_auto "$cfg\settings.toml")"
Stop-Process $hog -Force -ErrorAction SilentlyContinue; $null = Ipc "quit"
# The download manager, with a link given to the open Swift as the browser helper does.
$web = Join-Path $env:RUNNER_TEMP "web"; $got = Join-Path $env:RUNNER_TEMP "got"; New-Item -ItemType Directory -Force $web,$got | Out-Null
$bytes = New-Object byte[] 30000000; (New-Object Random 7).NextBytes($bytes); [IO.File]::WriteAllBytes("$web\big file.bin", $bytes)
$py = Start-Process python "-m http.server 8791 --bind 127.0.0.1 --directory `"$web`"" -PassThru -WindowStyle Hidden
Get-Process swift -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
[IO.File]::WriteAllText("$cfg\settings.toml", "check_updates = false`ndownloads = true`ntorrents_ask = false`ndownloads_dir = '$got'`n")
$sw = Start-Process $swift "`"$d`"" -PassThru; Start-Sleep 5
$r = Ipc "download http://127.0.0.1:8791/big%20file.bin"; Check "Swift takes a link" ($r -match '"ok":true') $r
$f = "$got\big file.bin"; for ($i = 0; $i -lt 20 -and -not (Test-Path $f); $i++) { Start-Sleep -Milliseconds 500 }
Start-Sleep 1; $same = (Test-Path $f) -and (Get-FileHash $f).Hash -eq (Get-FileHash "$web\big file.bin").Hash
Check "the whole file arrives" $same "$(Get-ChildItem $got | Out-String) $(Get-Content "$cfg\downloads.json" -Raw)"
$z = "$(Get-Content -LiteralPath $f -Stream Zone.Identifier -ErrorAction SilentlyContinue)"; Check "marked as from the internet" ($z -match "ZoneId=3") $z
Shot "downloads"
# A torrent from a sharer on this machine.
$tor = Join-Path $env:RUNNER_TEMP "t.torrent"
$seed = Start-Process python "`"$PSScriptRoot\seed.py`" `"$tor`" 1500" -PassThru -WindowStyle Hidden -RedirectStandardOutput "$tor.txt"
for ($i = 0; $i -lt 20 -and -not (Test-Path "$tor.magnet"); $i++) { Start-Sleep -Milliseconds 500 }
Start-Sleep 1; $m = Get-Content "$tor.magnet" -Raw; $r = Ipc "download $m"; Check "Swift takes a magnet link" ($r -match '"ok":true') $r
Start-Sleep 4; $eng = Get-CimInstance Win32_Process -Filter "Name='swift.exe'" | Where-Object CommandLine -match "--torrent-engine"
$mem = if ($eng) { [math]::Round((Get-Process -Id $eng.ProcessId).PrivateMemorySize64 / 1MB, 1) } else { 0 }
Check "the torrent engine is its own process" ($null -ne $eng) "uses $mem MB"; Write-Host "INFO torrent engine: $mem MB private"; Shot "torrent"
$f = "$got\Test_ pack\sub\film.bin"; for ($i = 0; $i -lt 60 -and (Get-Content "$cfg\downloads.json" -Raw) -notmatch "Test_ pack`",\s*`"total`": \d+,\s*`"state`": `"Done"; $i++) { Start-Sleep -Milliseconds 500 }
$want = (Get-Content "$tor.txt" -Raw).Trim().Split(" ")[-1]; $same = (Test-Path $f) -and (Get-FileHash $f).Hash -eq $want
Check "the whole torrent arrives" $same "$(Get-ChildItem $got -Recurse | Out-String) $(Get-Content "$cfg\downloads.json" -Raw)"
$z = "$(Get-Content -LiteralPath $f -Stream Zone.Identifier -ErrorAction SilentlyContinue)"; Check "torrent files marked as from the internet" ($z -match "ZoneId=3") $z
Start-Sleep 4; $eng = Get-CimInstance Win32_Process -Filter "Name='swift.exe'" | Where-Object CommandLine -match "--torrent-engine"
Check "the engine ends with the last torrent" ($null -eq $eng); Shot "torrent-done"; Stop-Process $seed.Id
$null = Ipc "quit"; $null = $sw.WaitForExit(8000); Stop-Process $py.Id

# Closing with a cloud drive connected: a stand-in rclone that is slow to stop.
Start-Sleep 3; $fake = Join-Path $env:RUNNER_TEMP "fakerclone"; New-Item -ItemType Directory -Force $fake | Out-Null
'using System; using System.Threading; class P { static void Main(string[] a) { string c = a.Length > 0 ? a[0] : "";
  if (c == "version") Console.WriteLine("rclone v1.68.2"); else if (c == "listremotes") Console.WriteLine("gdrive:");
  else if (c == "about") Console.WriteLine("{\"total\":100000000000,\"used\":1000,\"free\":90000000000}");
  else if (c == "mount") Thread.Sleep(120000); else if (c == "rc") Thread.Sleep(2500); } }' | Set-Content "$fake\p.cs"
& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo "/out:$fake\rclone.exe" "$fake\p.cs"
$env:PATH = "$fake;$env:PATH"
# Swift looks for WinFsp before it mounts; an empty file is enough here.
New-Item -ItemType Directory -Force "$fake\WinFsp\bin" | Out-Null; "" | Set-Content "$fake\WinFsp\bin\winfsp-x64.dll"; ${env:ProgramFiles(x86)} = $fake
[IO.File]::WriteAllText("$cfg\settings.toml", "check_updates = false`nwindow_size = [760.0, 700.0]`n[gdrive]`nconfigured = true`nmount_at_startup = true`nletter = `"Q`"`n")
$sw = Start-Process $swift "`"$d`"" -PassThru
for ($i = 0; $i -lt 20; $i++) { Start-Sleep 1; if (@(Get-Process rclone -ErrorAction SilentlyContinue).Count -ge 1 -and $i -ge 8) { break } }
$n = @(Get-Process rclone -ErrorAction SilentlyContinue).Count
$h = [int64]([regex]::Match((Ipc "state"), '"hwnd":(\d+)').Groups[1].Value); $wr = [M]::Rect($h)
$t = [Diagnostics.Stopwatch]::StartNew(); [M]::Click(($wr[2] - 23), ($wr[1] + 21))
while ([M]::Visible($h) -and $t.ElapsedMilliseconds -lt 15000) { Start-Sleep -Milliseconds 10 }
$gone = $t.ElapsedMilliseconds; $left = -not $sw.HasExited; $null = $sw.WaitForExit(15000); $all = $t.ElapsedMilliseconds; Start-Sleep 1
"close: window gone after $gone ms (the click itself takes about 600), Swift ended after $all ms"
Check "closes at once with a cloud drive connected" ($n -ge 1 -and $gone -lt 1200) "$n rclone, $gone ms"
Check "and still disconnects it" ($left -and $all -gt 2000 -and $sw.HasExited -and @(Get-Process rclone -ErrorAction SilentlyContinue).Count -eq 0) "still running then: $left, ended $all ms, left: $(@(Get-Process rclone -ErrorAction SilentlyContinue).Count)"

"$script:fail failed"; exit $script:fail
