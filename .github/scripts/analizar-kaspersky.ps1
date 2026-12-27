<#
Envía instaladores a Kaspersky Threat Intelligence Portal (opentip.kaspersky.com) y espera el resultado.
Termina con error solo si Kaspersky los da por peligrosos. Si no hay clave (KASPERSKY_TOKEN), ha caducado o el servicio
no responde, avisa y sigue: un fallo ajeno no impide publicar.
API: https://opentip.kaspersky.com/Help/Doc_data/en-US/SubmitFileAPI.htm y GetFileReport.htm
#>
param(
    [Parameter(Mandatory)] [string[]] $Archivos,
    [string] $Api = 'https://opentip.kaspersky.com/api/v1',
    [int] $EsperaSegundos = 600,
    [int] $CadaSegundos = 20
)
$ErrorActionPreference = 'Stop'

function Resumen([string] $linea) {
    Write-Host $linea
    if ($env:GITHUB_STEP_SUMMARY) { $linea >> $env:GITHUB_STEP_SUMMARY }
}

function Contar($grupos, [string] $zona) {
    [int]($grupos | Where-Object Zone -eq $zona | Measure-Object Count -Sum).Sum
}

if (-not $env:KASPERSKY_TOKEN) {
    Write-Host '::notice::Sin KASPERSKY_TOKEN: no se analiza con Kaspersky.'
    exit 0
}
$cabeceras = @{ 'x-api-key' = $env:KASPERSKY_TOKEN }
$peligrosos = @()

Resumen '| Archivo | Kaspersky | Detecciones | Actividades sospechosas (altas / medias / bajas) | Informe |'
Resumen '|---|---|---|---|---|'
foreach ($ruta in $Archivos) {
    $archivo = Get-Item $ruta
    $sha = (Get-FileHash $archivo.FullName -Algorithm SHA256).Hash
    $informe = "[ver](https://opentip.kaspersky.com/$sha/)"
    try {
        $nombre = [uri]::EscapeDataString($archivo.Name)
        $r = Invoke-RestMethod "$Api/scan/file?filename=$nombre" -Method Post -Headers $cabeceras `
            -ContentType 'application/octet-stream' -InFile $archivo.FullName -TimeoutSec 300
        # El envío da un resultado básico; el de ejecutarlo tarda unos minutos.
        $limite = (Get-Date).AddSeconds($EsperaSegundos)
        do {
            Start-Sleep $CadaSegundos
            $nuevo = Invoke-RestMethod "$Api/getresult/file?request=$sha" -Method Post -Headers $cabeceras -TimeoutSec 60
            if ($nuevo.Zone) { $r = $nuevo }
        } while ($nuevo.Status -ne 'complete' -and (Get-Date) -lt $limite)
    }
    catch {
        $codigo = [int]$_.Exception.Response.StatusCode
        $motivo = switch ($codigo) {
            401 { 'la clave KASPERSKY_TOKEN no vale o ha caducado (dura un año como mucho)' }
            403 { 'se ha agotado el cupo de análisis o la cuenta no tiene permiso' }
            0 { 'no responde' }
            default { "error $codigo" }
        }
        Write-Host "::warning::Kaspersky no ha terminado de analizar $($archivo.Name): $motivo."
        # Con el resultado del envío, aunque falte el análisis completo, se puede decidir.
        if (-not $r) {
            Resumen "| $($archivo.Name) | sin analizar: $motivo | | | |"
            continue
        }
    }

    $dinamico = $r.DynamicAnalysisResults
    $nombres = @($r.DetectionsInfo.DetectionName | Where-Object { $_ })
    $malo = $r.Zone -in 'Red', 'Yellow' -or $nombres -or $r.DynamicDetections -or
        (Contar $dinamico.Detections 'Red') -or (Contar $dinamico.Detections 'Yellow') -or
        (Contar $dinamico.ExtractedFiles 'Red')
    if ($malo) { $peligrosos += $archivo.Name }

    $estado = "$($malo ? '❌' : '✅') $($r.FileGeneralInfo.FileStatus)"
    if (-not $dinamico) { $estado += ' (sin el análisis de ejecutarlo)' }
    $sospechosas = if ($dinamico) {
        ('Red', 'Yellow', 'Grey' | ForEach-Object { Contar $dinamico.SuspiciousActivities $_ }) -join ' / '
    }
    Resumen "| $($archivo.Name) | $estado | $($nombres -join ', ') | $sospechosas | $informe |"
    $r = $null
}

if ($peligrosos) { throw "Kaspersky da por peligroso: $($peligrosos -join ', ')." }
