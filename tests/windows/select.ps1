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
  // The short way: only the file itself.
  public static string One(string file){ var t=DateTime.Now; int h=SHOpenFolderAndSelectItems(P(file),0,null,0); return h.ToString("X")+" after "+(int)(DateTime.Now-t).TotalMilliseconds+" ms"; }
}
"@
$cfg = Join-Path $env:RUNNER_TEMP "swiftcfg"; New-Item -ItemType Directory -Force $cfg | Out-Null; $env:SWIFT_CONFIG_DIR = $cfg
[Environment]::SetEnvironmentVariable("SWIFT_CONFIG_DIR", $cfg, "User")
$log = Join-Path $env:RUNNER_TEMP "select.log"; $env:SWIFT_SELECT_LOG = $log
$n = 0
function Folder { $script:n++; $d = Join-Path $env:RUNNER_TEMP "place $script:n"; New-Item -ItemType Directory -Force $d | Out-Null; 1..40 | ForEach-Object { "x" | Set-Content "$d\file $_.txt" }; $d }
function Expect($name, $dir, $files, $how) {
  $sw = [Diagnostics.Stopwatch]::StartNew(); $st = ""; $ok = $false
  while ($sw.Elapsed.TotalSeconds -lt 25 -and -not $ok) { Start-Sleep -Milliseconds 300; $st = Ipc "state"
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
$d = Folder; Start-Process explorer.exe "/select,`"$d\file 5.txt`""; Start-Sleep 5
"explorer /select without the helper: $([W]::Tops())"; $sh = New-Object -ComObject Shell.Application; @($sh.Windows()) | ForEach-Object { try { $_.Quit() } catch {} }; Close-Swift
# A folder opened normally stays without a selection, and nothing is left in Windows' list.
$d = Folder; Start-Process $d; Start-Sleep 9; $st = Ipc "state"
Check "plain folder" ($st -match "place $n" -and $st -match '"selected":\[\]') $st
Check "not listed any more" ($sh.Windows().Count -eq 0) "$($sh.Windows().Count) windows"
if (Test-Path $log) { Get-Content $log | ForEach-Object { "    log: $_" }; Remove-Item $log }; Close-Swift

# 2. Default file manager and the helper for apps that call Explorer.
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"; if (-not (Test-Path $run)) { New-Item -Force $run | Out-Null }
Set-ItemProperty $run SwiftExplorerCatch "`"$swift`" --explorer-agent"; Start-Process $swift "--explorer-agent"; Start-Sleep 2
$d = Folder; $r = [Loc]::Items($d, "file 7.txt"); Expect "both one file" $d @("file 7.txt") $r; Close-Swift
$d = Folder; Start-Process explorer.exe "/select,`"$d\file 5.txt`""; Expect "both explorer select" $d @("file 5.txt") ""; Close-Swift

# 3. Only the helper.
foreach ($t in "Directory", "Drive") { Remove-ItemProperty "HKCU:\Software\Classes\$t\shell" "(default)" -ErrorAction SilentlyContinue; Remove-Item -Recurse -Force "HKCU:\Software\Classes\$t\shell\SwiftOpen" }
$d = Folder; $r = [Loc]::Items($d, "file 7.txt"); Expect "helper one file" $d @("file 7.txt") $r
$d = Folder; $r = [Loc]::One("$d\file 12.txt"); Expect "helper only the file" $d @("file 12.txt") $r
$d = Folder; $r = [Loc]::Items($d, "file 31.txt"); Expect "helper with Swift open" $d @("file 31.txt") $r
Remove-ItemProperty $run SwiftExplorerCatch -ErrorAction SilentlyContinue
"$script:fail failed"; exit $script:fail
