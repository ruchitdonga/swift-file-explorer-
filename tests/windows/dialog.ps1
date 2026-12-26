# Shows one real Windows dialog and writes what it returned to -Out.
param([string]$Kind, [string]$Out)
Add-Type -AssemblyName System.Windows.Forms
$f = New-Object System.Windows.Forms.Form
$f.Text = "Notes - TestApp"; $f.Show()
if ($Kind -eq "save") { $d = New-Object System.Windows.Forms.SaveFileDialog }
elseif ($Kind -eq "folder") { $d = New-Object System.Windows.Forms.FolderBrowserDialog }
else {
  $d = New-Object System.Windows.Forms.OpenFileDialog
  $d.Multiselect = ($Kind -eq "multi")
  if ($Kind -eq "filter") { $d.Filter = "Images (*.png;*.jpg)|*.png;*.jpg" }
}
$r = $d.ShowDialog($f)
Add-Type 'using System; using System.Runtime.InteropServices; public static class F { [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow(); }'
for ($i = 0; $i -lt 15; $i++) { Start-Sleep -Milliseconds 100; [System.Windows.Forms.Application]::DoEvents() }
"$([F]::GetForegroundWindow() -eq $f.Handle)" | Set-Content "$Out.front"
if ($r -eq "OK" -and $d.FileNames) { $d.FileNames | Set-Content -Encoding UTF8 $Out } else { "CANCEL" | Set-Content $Out }
