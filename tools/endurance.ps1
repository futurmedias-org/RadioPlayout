<#
Test d'endurance du serveur (long : a lancer avant une mise en production, pas pendant le developpement courant) :
lance `radio-server run` pendant N heures vers un mini Icecast local, echantillonne la memoire du processus toutes les
minutes et produit artifacts/endurance/endurance-<horodatage>.md avec la tendance (tas retenu apres GC complet, working set,
overruns audio, reconnexions, incidents).

Usage : powershell -File tools/endurance.ps1 -Station SOAK -Hours 24 [-DbPath C:\temp\soak.db] [-Port 8010]
Pre-requis : la station existe sur la base SQLite -DbPath, avec une programmation generee (program demo, program generate) et un encodeur
vers 127.0.0.1:<Port> (encoder add <station> soak --host 127.0.0.1 --port <Port> --mount /soak --password hackme).
#>
param(
    [string]$Station = "SOAK",
    [double]$Hours = 24,
    [string]$DbPath = "$env:TEMP\radio-endurance.db",
    [int]$Port = 8010,
    [int]$GcMinutes = 10
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$dll = Join-Path $root "src\Server\Radio.Server.Host\bin\Release\net8.0\radio-server.dll"
if (-not (Test-Path $dll)) { $dll = Join-Path $root "src\Server\Radio.Server.Host\bin\Debug\net8.0\radio-server.dll" }
$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$out = Join-Path $root "artifacts\endurance"
New-Item -ItemType Directory -Force $out | Out-Null
$log = Join-Path $out "endurance-$stamp.log"
$csv = Join-Path $out "endurance-$stamp.csv"
$md = Join-Path $out "endurance-$stamp.md"
$env:RADIO_DB_PROVIDER = "sqlite"
$env:RADIO_DB = "Data Source=$DbPath"

$listener = Start-Process dotnet -ArgumentList "`"$dll`" encoder listen --port $Port" -RedirectStandardOutput "$out\endurance-$stamp-listen.log" -NoNewWindow -PassThru
Start-Sleep 3
$minutes = [int]($Hours * 60)
$run = Start-Process dotnet -ArgumentList "`"$dll`" run $Station --minutes $minutes --gc-minutes $GcMinutes" -RedirectStandardOutput $log -NoNewWindow -PassThru
"utc,minutes,workingSetMB,privateMB,threads,handles" | Out-File $csv -Encoding ascii
$start = Get-Date
while (-not $run.HasExited) {
    Start-Sleep 60
    try {
        $p = Get-Process -Id $run.Id -ErrorAction Stop
        Add-Content $csv ("{0:u},{1},{2},{3},{4},{5}" -f (Get-Date).ToUniversalTime(), [int]((Get-Date) - $start).TotalMinutes, [int]($p.WorkingSet64 / 1MB), [int]($p.PrivateMemorySize64 / 1MB), $p.Threads.Count, $p.HandleCount)
    } catch { break }
}
Stop-Process -Id $listener.Id -Force -ErrorAction SilentlyContinue

$mem = Get-Content $log | Select-String "Memoire :" | ForEach-Object { $_.Line }
$incidents = (Get-Content $log | Select-String "Incident").Count
$reconnects = (Get-Content $log | Select-String "nouvel essai").Count
$first = $mem | Select-Object -First 1
$last = $mem | Select-Object -Last 1
@"
# Endurance $Station — $stamp

Durée demandée : $Hours h. Journal : ``$(Split-Path $log -Leaf)``, mémoire : ``$(Split-Path $csv -Leaf)``.

| Mesure | Début | Fin |
|---|---|---|
| Rapport mémoire | $first | $last |

- Rapports mémoire (tas retenu après GC complet, working set, GC, audio) : $($mem.Count)
- Incidents journalisés : $incidents
- Reconnexions d'encodeur : $reconnects

Critère : le tas retenu après GC complet ne doit pas croître sur la durée (± quelques Mo) et les overruns audio doivent rester à 0.
"@ | Out-File $md -Encoding utf8
Write-Output "Rapport : $md"
