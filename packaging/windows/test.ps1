# Installs anr_bin on a throw-away Windows, starts it, installs over it, and uninstalls it. Used by GitHub Actions only.
param([Parameter(Mandatory)][string]$Setup)
$ErrorActionPreference = "Stop"
$Setup = (Resolve-Path $Setup).Path
$dir = "$env:LOCALAPPDATA\Programs\anr_bin"
$key = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\anr_bin"
$menu = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\anr_bin.lnk"

function Check($condition, $what) { if (-not $condition) { throw "failed: $what" }; Write-Host "ok: $what" }
function Run($file, $arguments) { (Start-Process $file -ArgumentList $arguments -Wait -PassThru).ExitCode }
function Shoot($name) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $area = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $image = New-Object System.Drawing.Bitmap $area.Width, $area.Height
    [System.Drawing.Graphics]::FromImage($image).CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
    $image.Save("$PWD\$name.png")
}

# A Steam with one game.
$steam = "$env:RUNNER_TEMP\Steam"
$game = New-Item -ItemType Directory -Force "$steam\steamapps\common\Alpha"
Set-Content "$steam\steamapps\appmanifest_20.acf" "`"AppState`"`n{`n`"appid`" `"20`"`n`"name`" `"Alpha`"`n`"StateFlags`" `"4`"`n`"installdir`" `"Alpha`"`n}"
[IO.File]::WriteAllBytes("$game\Alpha.exe", [Text.Encoding]::ASCII.GetBytes("MZ d3d12.dll dxgi.dll".PadRight(3MB)))
New-Item -Force "HKCU:\Software\Valve\Steam" | Set-ItemProperty -Name SteamPath -Value $steam.Replace("\", "/")

Check ((Run $Setup "/S") -eq 0) "silent installation"
$version = (Get-ItemProperty $key).DisplayVersion
Check ((& "$dir\bin\anr_bin.exe" --version | Out-String).Trim() -eq "anr_bin $version") "the program says version $version"
Check (Test-Path $menu) "start menu shortcut"

$app = Start-Process $menu -PassThru
Start-Sleep 20
$app = Get-Process anr_bin
Check ($app.MainWindowTitle -eq "anr_bin") "the window is open"
Shoot "window"
$library = Get-ChildItem "$env:LOCALAPPDATA\anr-manager" -Recurse -Filter library.json | Get-Content -Raw | ConvertFrom-Json
Check (@($library.games).Count -eq 1 -and $library.games[0].name -eq "Alpha") "the Steam game was found once"
Check ([bool](Get-ChildItem "$env:LOCALAPPDATA\anr-manager" -Recurse -Filter releases.json)) "the list of releases was read"
Get-Content "$env:LOCALAPPDATA\anr-manager\logs\*"

Check ((Run $Setup "/S") -ne 0) "no installation while the program runs"
Check ($app.CloseMainWindow() -and $app.WaitForExit(15000)) "the window closes"
Set-Content "$dir\mine.txt" "of the user"
Check ((Run $Setup "/S") -eq 0) "installation over the old one"
Check ((& "$dir\bin\anr_bin.exe" --version | Out-String).Trim() -eq "anr_bin $version") "it still works"

$null = Run "$dir\uninstall.exe" "/S"
foreach ($i in 1..30) { if (Test-Path "$dir\uninstall.exe") { Start-Sleep 1 } }
Check ((Get-ChildItem $dir -Recurse).Name -eq "mine.txt") "only the user's own file is left"
Check (-not (Test-Path $key) -and -not (Test-Path $menu)) "no traces in the registry and the start menu"
Check (Test-Path "$env:LOCALAPPDATA\anr-manager\logs") "the user's data stays"
