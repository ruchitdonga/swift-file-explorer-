# Shows one real Windows dialog and writes what it returned to -Out.
param([string]$Kind, [string]$Out, [string]$Dir)
Add-Type -AssemblyName System.Windows.Forms
$f = New-Object System.Windows.Forms.Form
$f.Text = "Notes - TestApp"; $f.Show()
if ($Kind -eq "save") {
  $d = New-Object System.Windows.Forms.SaveFileDialog
  $d.Filter = "Text (*.txt)|*.txt|Web page (*.htm;*.html)|*.htm;*.html|All files (*.*)|*.*"; $d.FileName = "draft.txt"
}
elseif ($Kind -eq "folder") { $d = New-Object System.Windows.Forms.FolderBrowserDialog; if ($Dir) { $d.SelectedPath = $Dir } }
else {
  $d = New-Object System.Windows.Forms.OpenFileDialog
  $d.Multiselect = ($Kind -eq "multi")
  if ($Kind -eq "filter") { $d.Filter = "Images (*.png;*.jpg)|*.png;*.jpg|Text (*.txt)|*.txt" }
}
if ($Dir -and $Kind -ne "folder") { $d.InitialDirectory = $Dir }
$r = $d.ShowDialog($f)
Add-Type 'using System; using System.Runtime.InteropServices; public static class F { [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow(); }'
for ($i = 0; $i -lt 15; $i++) { Start-Sleep -Milliseconds 100; [System.Windows.Forms.Application]::DoEvents() }
"$([F]::GetForegroundWindow() -eq $f.Handle)" | Set-Content "$Out.front"
$got = if ($Kind -eq "folder") { $d.SelectedPath } else { $d.FileNames }
if ($Kind -eq "save") { $got = "$($d.FilterIndex) $got" }
if ($r -eq "OK" -and $got) { $got | Set-Content -Encoding UTF8 $Out } else { "CANCEL" | Set-Content $Out }
