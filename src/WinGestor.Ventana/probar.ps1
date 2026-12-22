<# Compila la ventana y el motor y los abre juntos desde target\prueba (no toca la copia instalada). El .exe se llama
   WinGestor.exe porque el motor solo acepta órdenes del WinGestor.exe de su misma carpeta. #>
param([switch]$SinAbrir)
$ErrorActionPreference = 'Stop'
$destino = Join-Path $PSScriptRoot 'target\prueba'
foreach ($carpeta in $PSScriptRoot, (Join-Path $PSScriptRoot '..\WinGestor.Motor')) {
    Push-Location $carpeta
    try {
        cargo build --release --locked
        if ($LASTEXITCODE -ne 0) { throw "No se pudo compilar $carpeta" }
    } finally { Pop-Location }
}
New-Item -ItemType Directory -Force $destino | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'target\release\wingestor-ventana.exe') (Join-Path $destino 'WinGestor.exe') -Force
Copy-Item (Join-Path $PSScriptRoot '..\WinGestor.Motor\target\release\wingestor-motor.exe') (Join-Path $destino 'WinGestor.Motor.exe') -Force
if (-not $SinAbrir) { Start-Process (Join-Path $destino 'WinGestor.exe') }
