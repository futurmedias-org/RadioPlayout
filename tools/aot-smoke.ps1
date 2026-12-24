<#
  Smoke Native AOT du poste Avalonia (docs/ux/poste-avalonia.md, « Native AOT ») : publie Radio.Client.Desktop en natif, verifie qu'il n'y a plus
  d'assembly .NET a cote de l'executable (aucun IL a decompiler) et que le poste demarre en demonstration quelques secondes.

  Le poste lance par ce script n'ecrit jamais dans le profil de l'utilisateur : il recoit un dossier de reglages isole (« --settings-dir » et
  RADIO_SETTINGS_DIR), vide a chaque passage, dans le dossier temporaire (ou celui donne par -SettingsDir).

  Usage : pwsh tools/aot-smoke.ps1 [-Rid win-x64] [-NoRun] [-SettingsDir <dossier>]
  Sous Windows, le lien natif demande les outils C++ de Visual Studio ; vswhere.exe est ajoute au PATH s'il manque.
#>
param(
    [string]$Rid = "win-x64",
    [switch]$NoRun,
    [string]$SettingsDir = ""
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$out = Join-Path ([System.IO.Path]::GetTempPath()) "radio-aot-$Rid"
$installer = "C:\Program Files (x86)\Microsoft Visual Studio\Installer"
if ($IsWindows -or $env:OS -eq "Windows_NT") { if (Test-Path $installer) { $env:PATH = "$installer;$env:PATH" } }

Write-Host "Publication AOT ($Rid) vers $out"
dotnet publish (Join-Path $root "src/Client/Radio.Client.Desktop") -c Release -r $Rid -p:PublishAot=true -p:NuGetAudit=false -o $out
if ($LASTEXITCODE -ne 0) { throw "publication AOT en echec ($LASTEXITCODE)" }

$exe = Get-ChildItem $out -Filter "Radio.Client.Desktop*" | Where-Object { $_.Extension -in ".exe", "" } | Select-Object -First 1
if (-not $exe) { throw "executable natif absent" }
$managed = Get-ChildItem $out -Filter "Radio.*.dll"
if ($managed) { throw "assemblies .NET publiees a cote de l'executable : $($managed.Name -join ', ')" }
Write-Host ("Executable natif : {0} ({1:N1} Mo)" -f $exe.Name, ($exe.Length / 1MB))

if (-not $NoRun) {
    # Dossier de reglages isole : jamais %LocalAppData%\RadioPlayout.
    if ([string]::IsNullOrWhiteSpace($SettingsDir)) { $SettingsDir = Join-Path ([System.IO.Path]::GetTempPath()) "radio-aot-settings" }
    if (Test-Path $SettingsDir) { Remove-Item -Recurse -Force $SettingsDir }
    New-Item -ItemType Directory -Force $SettingsDir | Out-Null
    $env:RADIO_SETTINGS_DIR = $SettingsDir
    Write-Host "Dossier des reglages isole : $SettingsDir"
    $p = Start-Process -FilePath $exe.FullName -ArgumentList @("--demo", "--settings-dir", "`"$SettingsDir`"") -PassThru
    Start-Sleep -Seconds 8
    if ($p.HasExited) { throw "le poste AOT s'est arrete (code $($p.ExitCode))" }
    $p.CloseMainWindow() | Out-Null
    Start-Sleep -Seconds 2
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    $written = Get-ChildItem $SettingsDir -Recurse -File | Measure-Object
    Write-Host ("Demarrage en demonstration : OK ({0} fichier(s) ecrit(s) dans le dossier isole)" -f $written.Count)
}
