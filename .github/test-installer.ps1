# Installs Vitrine, opens it, updates it, removes it, and checks that the library survives.
# Then it updates the last release the way Vitrine updates itself.
# For a throwaway machine such as a CI runner: it uses the real install and data folders.
param(
  [Parameter(Mandatory)] [string] $Setup,
  [Parameter(Mandatory)] [string] $Last,
  [Parameter(Mandatory)] [string] $Exe,
  [Parameter(Mandatory)] [string] $Picture
)
$ErrorActionPreference = 'Stop'
$quiet = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
$app = "$env:LOCALAPPDATA\Programs\Vitrine"
$data = "$env:LOCALAPPDATA\Vitrine"
if ((Test-Path $app) -or (Test-Path $data)) { throw 'Vitrine is already on this machine, so the test was not run.' }

function Invoke-Quietly([string] $File, [string[]] $With = $quiet) {
  $p = Start-Process $File -ArgumentList $With -PassThru
  if (-not $p.WaitForExit(120000)) { throw "$File did not finish." }
  if ($p.ExitCode) { throw "$File failed with code $($p.ExitCode)." }
}

function Wait-Window($p) {
  foreach ($i in 1..30) {
    Start-Sleep 1
    $p.Refresh()
    if ($p.HasExited) { Show-Errors; throw "Vitrine closed by itself with code $($p.ExitCode)." }
    if ($p.MainWindowHandle -ne 0) { return $p }
  }
  Show-Errors
  throw 'Vitrine did not open a window.'
}

function Open-Vitrine { Wait-Window (Start-Process "$app\vitrine.exe" -PassThru) }

function Close-Vitrine($p) {
  [void] $p.CloseMainWindow()
  if (-not $p.WaitForExit(20000)) { throw 'Vitrine did not close when asked.' }
  if ((Test-Path "$data\errors.log") -and (Select-String -Quiet 'crash:|fatal:' "$data\errors.log")) { Show-Errors; throw 'Vitrine recorded a crash.' }
}

function Assert-Updated($old) {
  if (-not $old.HasExited) { throw 'The update left the old copy running.' }
  if ((Get-FileHash "$app\vitrine.exe").Hash -ne (Get-FileHash $Exe).Hash) { throw 'The installed program is not the one that was built.' }
  if (-not (Select-String -Quiet 'kept by the installer test' "$data\mpv-config\mpv.conf")) { throw 'The update changed the player config.' }
}

function Show-Errors { if (Test-Path "$data\errors.log") { Get-Content "$data\errors.log" | Out-Host } }

function Save-Picture {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $image = [System.Drawing.Bitmap]::new($b.Width, $b.Height)
  $g = [System.Drawing.Graphics]::FromImage($image)
  $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
  $image.Save($Picture)
  $g.Dispose(); $image.Dispose()
}

Write-Host 'Install'
Invoke-Quietly $Setup
if ((Get-FileHash "$app\vitrine.exe").Hash -ne (Get-FileHash $Exe).Hash) { throw 'The installed program is not the one that was built.' }

Write-Host 'Open'
$p = Open-Vitrine
Start-Sleep 5
Save-Picture
# What it costs when idle. Printed to be read, not to fail on.
$p.Refresh(); $before = $p.TotalProcessorTime.TotalSeconds
Start-Sleep 20
$p.Refresh()
if ($p.HasExited) { Show-Errors; throw 'Vitrine closed by itself.' }
'Idle: {0:N1}% of one core, {1:N0} MB' -f (($p.TotalProcessorTime.TotalSeconds - $before) / 20 * 100), ($p.WorkingSet64 / 1MB) | Write-Host
if (-not (Test-Path "$data\vitrine.db")) { throw 'No library was made.' }
Add-Content "$data\mpv-config\mpv.conf" '# kept by the installer test'

Write-Host 'Update while it is open'
Invoke-Quietly $Setup
Assert-Updated $p
Close-Vitrine (Open-Vitrine)

Write-Host 'Remove'
Invoke-Quietly "$app\unins000.exe"
foreach ($i in 1..10) { if (-not (Test-Path "$app\vitrine.exe")) { break }; Start-Sleep 1 }
if (Test-Path "$app\vitrine.exe") { throw 'The program is still there.' }
if (-not (Test-Path "$data\vitrine.db")) { throw 'Removing the program removed the library too.' }
Show-Errors

Write-Host 'Update the last release the way Vitrine does it'
Remove-Item $data -Recurse
Invoke-Quietly $Last
$old = Open-Vitrine
Start-Sleep 5
Add-Content "$data\mpv-config\mpv.conf" '# kept by the installer test'
# The arguments are those of app_update in src/system/update.rs. The installer closes the old Vitrine and opens the new one.
Invoke-Quietly $Setup '/SILENT', '/CLOSEAPPLICATIONS', '/UPDATE=1'
Assert-Updated $old
$new = $null
foreach ($i in 1..15) { $new = Get-Process vitrine -ErrorAction Ignore | Select-Object -First 1; if ($new) { break }; Start-Sleep 1 }
if (-not $new) { throw 'Vitrine did not open again after the update.' }
$new = Wait-Window $new
Start-Sleep 5
Close-Vitrine $new
Show-Errors
