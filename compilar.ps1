<#
.SYNOPSIS
    Genera el instalador MSI de WinGestor y actualiza con él la copia instalada.

.DESCRIPTION
    1. Compila los tres programas de WinGestor, en Rust: WinGestor.exe (la ventana,
       src/WinGestor.Ventana), WinGestor.Agente.exe (el icono junto al reloj, src/WinGestor.Agente) y
       WinGestor.Motor.exe (el que hace el trabajo, src/WinGestor.Motor). La versión está en el archivo VERSION.
    2. Genera dist\WinGestor-<versión>.msi con WiX 5 (carpeta installer/). Es el archivo que se sube a las
       Releases de GitHub.
    3. Salvo con -SoloCompilar, lo instala con msiexec en silencio (por usuario, sin administrador). El MSI
       recuerda si el agente arranca con Windows.
    4. El servicio de Windows (src/WinGestor.Servicio, en Rust, con la misma versión) se compila a
       dist\WinGestor.Servicio-<versión>.msi y va también dentro del MSI de la aplicación. Solo se instala con
       -ConServicio: es para todo el equipo, así que sale UN aviso de UAC.

.EXAMPLE
    .\compilar.ps1                 # genera los MSI y actualiza tu copia
    .\compilar.ps1 -Abrir          # y abre la ventana al terminar
    .\compilar.ps1 -SoloCompilar   # solo genera los MSI en dist\
    .\compilar.ps1 -ConServicio    # actualiza también el servicio (un aviso de UAC)
#>
param(
    [switch]$Abrir,
    [switch]$SoloCompilar,
    [switch]$ConServicio
)

$ErrorActionPreference = 'Stop'
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'

$instalador = Join-Path $PSScriptRoot 'installer\WinGestor.Installer.wixproj'
$version = (Get-Content (Join-Path $PSScriptRoot 'VERSION') -Raw).Trim()
$dist = Join-Path $PSScriptRoot 'dist'
$publish = Join-Path ([IO.Path]::GetTempPath()) "WinGestor-publicar-$([guid]::NewGuid().ToString('N'))\"

$instaladorServicio = Join-Path $PSScriptRoot 'installer\Servicio\WinGestor.Servicio.Installer.wixproj'
# cargo: el del PATH o el que instala rustup (en una sesión abierta antes de instalarlo no está en el PATH).
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
if (-not (Test-Path $cargo)) { throw 'No se encuentra cargo: instala Rust (https://rustup.rs) y las Build Tools de C++ de Visual Studio.' }
# Los .exe de Rust guardan las rutas de origen de las dependencias (mensajes de error internos): sin esto llevarían
# dentro la carpeta de cargo del usuario (C:\Users\<nombre>\.cargo). Se añade a los rustflags de .cargo/config.toml.
$carpetaCargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$sinRutasPersonales = "target.x86_64-pc-windows-msvc.rustflags=['--remap-path-prefix=$carpetaCargo=C:\cargo']"
$publishServicio = Join-Path ([IO.Path]::GetTempPath()) "WinGestor-servicio-$([guid]::NewGuid().ToString('N'))\"
New-Item -ItemType Directory -Force $dist | Out-Null

function Write-Sha256($archivo) {
    $hash = (Get-FileHash $archivo -Algorithm SHA256).Hash
    "$hash  $(Split-Path $archivo -Leaf)" | Set-Content "$archivo.sha256" -Encoding ascii
}

# Compila un programa desde su carpeta, para que se aplique .cargo/config.toml (runtime de C dentro del .exe).
function Build-Rust($nombre, $destino) {
    $carpeta = Join-Path $PSScriptRoot "src\WinGestor.$nombre"
    Push-Location $carpeta
    try {
        & $cargo build --release --locked --quiet --config $sinRutasPersonales
        if ($LASTEXITCODE -ne 0) { throw "La compilación de src\WinGestor.$nombre ha fallado." }
    } finally { Pop-Location }
    New-Item -ItemType Directory -Force (Split-Path $destino) | Out-Null
    Copy-Item (Join-Path $carpeta "target\release\wingestor-$($nombre.ToLower()).exe") $destino
}

Write-Host "Compilando el servicio $version (Rust)..."
# Sin repositorio de GitHub: la copia local no se autoactualiza (ni el servicio ni la aplicación).
$env:WINGESTOR_GITHUB_REPOSITORY = $null
Build-Rust 'Servicio' (Join-Path $publishServicio 'WinGestor.Servicio.exe')
dotnet build $instaladorServicio -c Release --nologo -v quiet "-p:Version=$version" "-p:PublishDir=$publishServicio"
if ($LASTEXITCODE -ne 0) { throw 'La generación del MSI del servicio ha fallado.' }
$msiServicio = Join-Path $dist "WinGestor.Servicio-$version.msi"
Copy-Item (Join-Path $PSScriptRoot 'installer\Servicio\bin\x64\Release\WinGestor.Servicio.msi') $msiServicio -Force
Remove-Item $publishServicio -Recurse -Force
Write-Sha256 $msiServicio

Write-Host "Compilando WinGestor $version (Rust)..."
# La huella del MSI del servicio queda grabada en el motor: la comprueba antes de lanzarlo con UAC.
$env:WINGESTOR_SERVICIO_SHA256 = (Get-FileHash $msiServicio -Algorithm SHA256).Hash
Build-Rust 'Ventana' (Join-Path $publish 'WinGestor.exe')
Build-Rust 'Agente' (Join-Path $publish 'WinGestor.Agente.exe')
Build-Rust 'Motor' (Join-Path $publish 'WinGestor.Motor.exe')
$env:WINGESTOR_SERVICIO_SHA256 = $null

Write-Host 'Generando el instalador MSI...'
dotnet build $instalador -c Release --nologo -v quiet "-p:Version=$version" "-p:PublishDir=$publish" "-p:ServicioMsi=$msiServicio"
if ($LASTEXITCODE -ne 0) { throw 'La generación del MSI ha fallado.' }

$msi = Join-Path $dist "WinGestor-$version.msi"
Copy-Item (Join-Path $PSScriptRoot 'installer\bin\Release\WinGestor.msi') $msi -Force
Remove-Item $publish -Recurse -Force
Write-Sha256 $msi
Write-Host ("Instaladores: {0} ({1:N1} MB) y {2} ({3:N1} MB)" -f $msi, ((Get-Item $msi).Length / 1MB),
    $msiServicio, ((Get-Item $msiServicio).Length / 1MB)) -ForegroundColor Green

if ($SoloCompilar) { exit 0 }

# Cerrar la copia instalada si está abierta (el agente se cierra con su señal y cierra su comprobación; la
# ventana, como con la X).
$exe = Join-Path $env:LOCALAPPDATA 'Programs\WinGestor\WinGestor.exe'
$carpetaInstalada = Split-Path $exe
$abiertos = Get-Process WinGestor, WinGestor.Agente, WinGestor.Motor -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and (Split-Path $_.Path) -eq $carpetaInstalada }
if ($abiertos) {
    $senal = $null
    if ([Threading.EventWaitHandle]::TryOpenExisting('Local\WinGestor.Agente.Salir', [ref]$senal)) { $senal.Set() | Out-Null; $senal.Dispose() }
    $abiertos | ForEach-Object { $_.CloseMainWindow() | Out-Null }
    $abiertos | Wait-Process -Timeout 15 -ErrorAction SilentlyContinue
}

Write-Host 'Instalando (msiexec en silencio, sin administrador)...'
$registro = Join-Path ([IO.Path]::GetTempPath()) "WinGestor-msiexec-$version.log"
$argumentos = @('/i', "`"$msi`"", '/qn', '/l*v', "`"$registro`"", 'RELANZARAGENTE=1') + $(if ($Abrir) { 'ABRIRVENTANA=1' })
$proceso = Start-Process msiexec.exe -ArgumentList $argumentos -Wait -PassThru
if ($proceso.ExitCode -notin 0, 3010) { throw "msiexec ha fallado (código $($proceso.ExitCode)); registro: $registro" }

Write-Host "WinGestor $((Get-Item $exe).VersionInfo.ProductVersion) instalado en $exe" -ForegroundColor Green

# Servicio: solo si se pide (es para todo el equipo: un aviso de UAC).
$exeServicio = Join-Path $env:ProgramFiles 'WinGestor Servicio\WinGestor.Servicio.exe'
$instalado = if (Test-Path $exeServicio) { (Get-Item $exeServicio).VersionInfo.ProductVersion } else { $null }
if ($instalado -eq $version) {
    Write-Host "Servicio $instalado ya instalado." -ForegroundColor Green
    exit 0
}
if (-not $ConServicio) {
    if ($instalado) { Write-Host "El servicio instalado es el $instalado; para ponerlo al día: .\compilar.ps1 -ConServicio" }
    exit 0
}

Write-Host "Instalando el servicio $version (acepta el aviso de permisos de Windows)..."
$registroServicio = Join-Path ([IO.Path]::GetTempPath()) "WinGestor-servicio-msiexec-$version.log"
$proceso = Start-Process msiexec.exe -Verb RunAs -Wait -PassThru `
    -ArgumentList @('/i', "`"$msiServicio`"", '/qn', '/l*v', "`"$registroServicio`"")
if ($proceso.ExitCode -notin 0, 3010) { throw "msiexec del servicio ha fallado (código $($proceso.ExitCode)); registro: $registroServicio" }
Write-Host "Servicio $((Get-Item $exeServicio).VersionInfo.ProductVersion) instalado: $((Get-Service WinGestor).Status)" -ForegroundColor Green
