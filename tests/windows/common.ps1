# Shared by the Windows checks: a private copy of Swift, screenshots, window
# lists and Swift's own pipe.
$ErrorActionPreference = "Continue"
$root = (Get-Location).Path
$bin = Join-Path $env:RUNNER_TEMP "swiftbin"; New-Item -ItemType Directory -Force $bin | Out-Null
Copy-Item target\debug\swift.exe $bin\swift.exe -Force
$swift = "$bin\swift.exe"
New-Item -ItemType Directory -Force shots | Out-Null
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
  [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
  public static string Tops(){ var o=new List<string>(); o.Add("FRONT="+T(GetForegroundWindow())); EnumWindows((h,l)=>{ if(IsWindowVisible(h)&&T(h)!=""&&T(h)!="Program Manager"&&T(h)!="Windows Input Experience") o.Add((IsIconic(h)?"[min] ":"")+T(h)); return true;},IntPtr.Zero); return String.Join(" > ",o); }
  public static int CloseDialogs(){ int n=0; EnumWindows((h,l)=>{ if(C(h)=="#32770"&&IsWindowVisible(h)){n++; PostMessage(h,0x111,(IntPtr)2,IntPtr.Zero);} return true;},IntPtr.Zero); return n; }
}
"@
function Shot($n) { try { $b=[System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $i=New-Object Drawing.Bitmap $b.Width,$b.Height; [Drawing.Graphics]::FromImage($i).CopyFromScreen(0,0,0,0,$i.Size); $i.Save("$root\shots\$n.png")
  $s=New-Object Drawing.Bitmap $i,([int]($b.Width*0.75)),([int]($b.Height*0.75)); $m=New-Object IO.MemoryStream
  $c=[Drawing.Imaging.ImageCodecInfo]::GetImageEncoders()|?{$_.MimeType -eq "image/jpeg"}; $q=New-Object Drawing.Imaging.EncoderParameters 1
  $q.Param[0]=New-Object Drawing.Imaging.EncoderParameter ([Drawing.Imaging.Encoder]::Quality),([long]55); $s.Save($m,$c,$q)
  $t=[Convert]::ToBase64String($m.ToArray()); for($k=0;$k -lt $t.Length;$k+=4000){ [Console]::WriteLine("SHOT:${n}:"+$t.Substring($k,[Math]::Min(4000,$t.Length-$k))) } } catch { "shot failed: $_" } }
function Check($n, $ok, $info) { if ($ok) { "PASS  $n" } else { $script:fail++; "FAIL  $n : $info" } }
function Ipc($line) { try { $p = New-Object IO.Pipes.NamedPipeClientStream ".","swift-explorer","InOut"; $p.Connect(2000); $w = [Text.Encoding]::UTF8.GetBytes("$line`n"); $p.Write($w,0,$w.Length); $r = (New-Object IO.StreamReader $p).ReadToEnd(); $p.Dispose(); $r } catch { "no answer: $_" } }
