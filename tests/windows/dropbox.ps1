# A small window of "another app": writes the files dropped on it to -Out,
# and hands out -Give when dragged from.
param([string]$Out, [string]$Give, [int]$X, [int]$Y)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$f = New-Object System.Windows.Forms.Form
$f.Text = "Drop box"; $f.StartPosition = "Manual"; $f.TopMost = $true; $f.AllowDrop = $true
$f.Location = New-Object Drawing.Point $X, $Y; $f.Size = New-Object Drawing.Size 220, 260
$f.Add_DragEnter({ $_.Effect = "Copy" })
$f.Add_DragDrop({ $_.Data.GetData("FileDrop") | Set-Content -Encoding UTF8 $Out })
$f.Add_MouseDown({
  $d = New-Object System.Windows.Forms.DataObject
  $l = New-Object Collections.Specialized.StringCollection; $null = $l.Add($Give); $d.SetFileDropList($l)
  $null = $f.DoDragDrop($d, "Copy")
})
[System.Windows.Forms.Application]::Run($f)
