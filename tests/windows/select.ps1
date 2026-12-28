# "Open file location" (Windows' search, browsers, editors): the folder opens
# in Swift with the file selected. Every way Swift can be set up.
. "$PSScriptRoot\common.ps1"
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class Loc {
  [DllImport("shell32.dll", CharSet=CharSet.Unicode)] static extern int SHParseDisplayName(string n, IntPtr b, out IntPtr p, uint i, out uint o);
  [DllImport("shell32.dll")] static extern int SHOpenFolderAndSelectItems(IntPtr f, uint n, IntPtr[] items, uint flags);
  [DllImport("shell32.dll")] static extern IntPtr ILFindLastID(IntPtr p);
  static IntPtr P(string s){ IntPtr p; uint o; int h=SHParseDisplayName(s,IntPtr.Zero,out p,0,out o); if(h!=0) throw new Exception(s+" "+h.ToString("X")); return p; }
  // As browsers do it: the folder and its items.
  public static string Items(string dir, params string[] f){ var a=new IntPtr[f.Length]; for(int i=0;i<f.Length;i++) a[i]=ILFindLastID(P(dir+"\\"+f[i]));
    var t=DateTime.Now; int h=SHOpenFolderAndSelectItems(P(dir),(uint)a.Length,a,0); return h.ToString("X")+" after "+(int)(DateTime.Now-t).TotalMilliseconds+" ms"; }
  [DllImport("shell32.dll")] static extern int SHGetKnownFolderIDList(ref Guid id, uint flags, IntPtr token, out IntPtr p);
  [DllImport("shell32.dll")] static extern IntPtr ILCombine(IntPtr a, IntPtr b);
  // Documents, Downloads… as Windows names them itself, with a folder inside or none.
  public static string Known(string id, uint flags, string path, string sub, string f){ var g=new Guid(id); IntPtr p; int k=SHGetKnownFolderIDList(ref g,flags,IntPtr.Zero,out p); if(k!=0) return "no such name "+k.ToString("X");
    if(sub!=""){ p=ILCombine(p,ILFindLastID(P(path+"\\"+sub))); path+="\\"+sub; } var a=new IntPtr[]{ILFindLastID(P(path+"\\"+f))};
    var t=DateTime.Now; int h=SHOpenFolderAndSelectItems(p,1,a,0); return h.ToString("X")+" after "+(int)(DateTime.Now-t).TotalMilliseconds+" ms"; }
  // The short way: only the file itself.
  public static string One(string file){ var t=DateTime.Now; int h=SHOpenFolderAndSelectItems(P(file),0,null,0); return h.ToString("X")+" after "+(int)(DateTime.Now-t).TotalMilliseconds+" ms"; }
}
"@
$cfg = Join-Path $env:RUNNER_TEMP "swiftcfg"; New-Item -ItemType Directory -Force $cfg | Out-Null; $env:SWIFT_CONFIG_DIR = $cfg
[Environment]::SetEnvironmentVariable("SWIFT_CONFIG_DIR", $cfg, "User")
$log = Join-Path $env:RUNNER_TEMP "select.log"; $env:SWIFT_SELECT_LOG = $log
$n = 0
# Made well before use: Explorer forgets a selection in a folder that is
# still changing.
foreach ($i in 1..5) { $d = Join-Path $env:RUNNER_TEMP "place $i"; New-Item -ItemType Directory -Force $d | Out-Null; 1..40 | ForEach-Object { "x" | Set-Content "$d\file $_.txt" } }
Start-Sleep 5
function Folder { $script:n++; Join-Path $env:RUNNER_TEMP "place $script:n" }
function Expect($name, $dir, $files, $how) {
  $sw = [Diagnostics.Stopwatch]::StartNew(); $st = ""; $ok = $false
  while ($sw.Elapsed.TotalSeconds -lt 10 -and -not $ok) { Start-Sleep -Milliseconds 300; $st = Ipc "state"
    $ok = $true; try { $s = @(($st | ConvertFrom-Json).selected | ForEach-Object { Split-Path $_ -Leaf }) } catch { $s = @() }
    if ($s.Count -ne $files.Count) { $ok = $false }; foreach ($f in $files) { if ($s -notcontains $f) { $ok = $false } } }
  Check $name $ok "$how | $st"; "    $how, seen after $([int]$sw.ElapsedMilliseconds) ms, $([W]::Tops())"
  if (Test-Path $log) { Get-Content $log | ForEach-Object { "    log: $_" }; Remove-Item $log }
  Shot ($name -replace '[^a-z0-9]+', '-')
}
function Close-Swift { $null = Ipc "quit"; Start-Sleep 2; Get-Process swift -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep 1 }

# 1. Swift is the default file manager (what the switch in Settings writes).
foreach ($t in "Directory", "Drive") {
  New-Item -Force "HKCU:\Software\Classes\$t\shell\SwiftOpen\command" | Out-Null
  Set-ItemProperty "HKCU:\Software\Classes\$t\shell\SwiftOpen\command" "(default)" "`"$swift`" `"%1`""
  Set-ItemProperty "HKCU:\Software\Classes\$t\shell" "(default)" "SwiftOpen"
}
$d = Folder; $r = [Loc]::Items($d, "file 7.txt"); Expect "default one file" $d @("file 7.txt") $r; Close-Swift
$d = Folder; $r = [Loc]::Items($d, "file 3.txt", "file 9.txt"); Expect "default two files" $d @("file 3.txt", "file 9.txt") $r; Close-Swift
$d = Folder; $r = [Loc]::One("$d\file 12.txt"); Expect "default only the file" $d @("file 12.txt") $r; Close-Swift
# Documents and Downloads have more than one identity in Windows, and so do
# the folders inside them. Our own files, removed again below.
$mine = "swift select test"; $made = @()
foreach ($k in @("Personal", "FDD39AD0-238F-46AF-ADB4-6C85480369C7"), @("Downloads", "374DE290-123F-4565-9164-39C4925E467B")) { $kf, $id = $k
  $top = (New-Object -ComObject Shell.Application).Namespace("shell:$kf").Self.Path
  $f = "$top\$mine.txt"; $sub = "$top\$mine"; New-Item -ItemType Directory -Force $sub | Out-Null
  "x" | Set-Content $f; "x" | Set-Content "$sub\inner.txt"; $made += $f; $made += $sub; Start-Sleep 1
  $r = [Loc]::One($f); Expect "$kf by file" $top @("$mine.txt") $r; Close-Swift
  $r = [Loc]::Items($top, "$mine.txt"); Expect "$kf by folder" $top @("$mine.txt") $r; Close-Swift
  # 0: the usual name, 0x1000: the plain one.
  foreach ($flags in 0, 0x1000) {
    $r = [Loc]::Known($id, $flags, $top, "", "$mine.txt"); if ($r -match "no such") { "    $kf $flags $r"; continue }
    Expect "$kf named $flags" $top @("$mine.txt") $r; Close-Swift
    $r = [Loc]::Known($id, $flags, $top, $mine, "inner.txt"); Expect "$kf named $flags, folder inside" $sub @("inner.txt") $r; Close-Swift
  }
  $r = [Loc]::One("$sub\inner.txt"); Expect "$kf folder inside by file" $sub @("inner.txt") $r; Close-Swift
}
$made | ForEach-Object { Remove-Item -Recurse -Force $_ }
$sh = New-Object -ComObject Shell.Application
# A folder opened normally stays without a selection, and nothing is left in Windows' list.
$d = Folder; Start-Process $d; Start-Sleep 9; $st = Ipc "state"
Check "plain folder" ($st -match "place $n" -and $st -match '"selected":\[\]') $st
Check "not listed any more" ($sh.Windows().Count -eq 0) "$($sh.Windows().Count) windows"
if (Test-Path $log) { Get-Content $log | ForEach-Object { "    log: $_" }; Remove-Item $log }; Close-Swift

# 2. Default file manager and the helper for apps that call Explorer.
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"; if (-not (Test-Path $run)) { New-Item -Force $run | Out-Null }
Set-ItemProperty $run SwiftExplorerCatch "`"$swift`" --explorer-agent"; Start-Process $swift "--explorer-agent"; Start-Sleep 2
$d = Folder; $r = [Loc]::Items($d, "file 7.txt"); Expect "both one file" $d @("file 7.txt") $r; Close-Swift

# 3. Only the helper.
foreach ($t in "Directory", "Drive") { Remove-ItemProperty "HKCU:\Software\Classes\$t\shell" "(default)" -ErrorAction SilentlyContinue; Remove-Item -Recurse -Force "HKCU:\Software\Classes\$t\shell\SwiftOpen" }
# The helper passes on what Explorer selected, and on these test machines
# Explorer itself often selects nothing: so look at that first. (helpers.ps1
# checks the helper too.)
Get-CimInstance Win32_Process -Filter "Name='swift.exe'" | Where-Object { $_.CommandLine -match "--explorer-agent" } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Start-Process explorer.exe "C:\Windows"; Start-Sleep 5
function Alone($dir, $file) { $null = [Loc]::Items($dir, $file); Start-Sleep 2; $c = 0
  foreach ($w in @($sh.Windows())) { try { if ($w.Document.Folder.Self.Path -eq $dir) { $c = $w.Document.SelectedItems().Count; $w.Quit() } } catch {} }; Start-Sleep 1; $c }
$few = @(); foreach ($i in 1..6) { $d = Join-Path $env:RUNNER_TEMP "few $i"; New-Item -ItemType Directory -Force $d | Out-Null; 1..3 | ForEach-Object { "x" | Set-Content "$d\file $_.txt" }; $few += $d }; Start-Sleep 4
$alone = @(0..2 | ForEach-Object { Alone $few[$_] "file 2.txt" }); "Explorer itself selected: $($alone -join ' ')"
if ($alone -contains 0) { "NOTE  helper not checked here: Explorer itself doesn't select files on this machine" } else {
  Start-Process $swift "--explorer-agent"; Start-Sleep 2
  $r = [Loc]::Items($few[3], "file 2.txt"); Expect "helper one file" $few[3] @("file 2.txt") $r
  $r = [Loc]::One("$($few[4])\file 3.txt"); Expect "helper only the file" $few[4] @("file 3.txt") $r
  Start-Process explorer.exe "/select,`"$($few[5])\file 2.txt`""; Expect "helper explorer select" $few[5] @("file 2.txt") ""
}
Remove-ItemProperty $run SwiftExplorerCatch -ErrorAction SilentlyContinue
"$script:fail failed"; exit $script:fail
