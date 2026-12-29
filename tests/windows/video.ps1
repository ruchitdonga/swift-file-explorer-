# A video in the Space preview, with Windows' own player.
. "$PSScriptRoot\common.ps1"
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Threading;
public static class M {
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, int x, int y, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int t, uint f);
  public static void Click(int x,int y){ SetCursorPos(x,y); Thread.Sleep(150); mouse_event(2,0,0,0,UIntPtr.Zero); Thread.Sleep(80); mouse_event(4,0,0,0,UIntPtr.Zero); Thread.Sleep(300); }
}
"@
"player: $((Get-WindowsFeature Server-Media-Foundation -ErrorAction SilentlyContinue).InstallState), mfplat $(Test-Path $env:WINDIR\System32\mfplat.dll)"
$cfg = Join-Path $env:RUNNER_TEMP "vidcfg"; New-Item -ItemType Directory -Force $cfg | Out-Null; $env:SWIFT_CONFIG_DIR = $cfg
$d = Join-Path $env:RUNNER_TEMP "vid"; New-Item -ItemType Directory -Force $d | Out-Null
Copy-Item tests\windows\clip.mp4 "$d\a film #1.mp4"; "x" | Set-Content "$d\broken.mp4"; "t" | Set-Content "$d\text.txt"
[IO.File]::WriteAllText("$cfg\settings.toml", "check_updates = false`nwindow_size = [900.0, 660.0]`n")
function Keys($k, $ms = 900) { [System.Windows.Forms.SendKeys]::SendWait($k); Start-Sleep -Milliseconds $ms }
# How many different colours the middle of the screen has, and a mark of it.
function Look { $b = New-Object Drawing.Bitmap 200, 120; [Drawing.Graphics]::FromImage($b).CopyFromScreen(400, 220, 0, 0, $b.Size); $c = @{}; $s = ""
  for ($x = 0; $x -lt 200; $x += 8) { for ($y = 0; $y -lt 120; $y += 8) { $p = $b.GetPixel($x, $y).ToArgb(); $c[$p] = 1; $s += "$p," } }; @($c.Count, $s) }
Start-Process $swift "`"$d`"" -RedirectStandardError "$bin\err.txt"; Start-Sleep 7
$st = Ipc "state"; $h = [int64]([regex]::Match($st, '"hwnd":(\d+)').Groups[1].Value)
$null = [M]::SetWindowPos([IntPtr]$h, [IntPtr]::Zero, 40, 10, 0, 0, 5); Start-Sleep 1
$null = Ipc "open $d\a film #1.mp4"; Start-Sleep 1; Keys " " 1500
# The first video on a fresh machine can take a while.
for ($i = 0; $i -lt 30; $i++) { if ((Look)[0] -gt 4) { break }; Start-Sleep -Milliseconds 500 }; "picture after about $(1.5 + $i / 2) s"; Shot "video"
$a = Look; Start-Sleep 1; $b = Look
Check "a picture is there" ($a[0] -gt 4) "$($a[0]) colours"
Check "and it moves" ($a[1] -ne $b[1]) "the same"
Keys "p" 700; $a = Look; Start-Sleep 1; $b = Look; Check "P pauses" ($a[1] -eq $b[1]) "still moving"; Shot "video-paused"
Keys "+{RIGHT}" 1200; $b = Look; Check "Shift+right jumps" ($a[1] -ne $b[1]) "the same"; Shot "video-jumped"
Keys "f" 2000; Keys "p" 4500; Shot "video-full"; Keys "{ESC}" 1500; Shot "video-back"
Keys "{ESC}" 1500; Shot "video-closed"; $a = Look; Start-Sleep 1; $b = Look; Check "closing stops it" ($a[1] -eq $b[1]) "something moves"
$null = Ipc "open $d\broken.mp4"; Start-Sleep 1; Keys " " 4000; Shot "video-broken"; Keys "{ESC}"
$st = Ipc "state"; Check "Swift goes on after a broken file" ($st -match "broken") "$st"
Get-Content "$bin\err.txt" -ErrorAction SilentlyContinue
$p = Get-Process swift; "memory: $([math]::Round($p.PrivateMemorySize64/1MB,1)) MB its own"
$null = Ipc "quit"
"$script:fail failed"; exit $script:fail
