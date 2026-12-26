# WinGestor

**Español** · [English](README.en.md)

**Mantiene Windows al día sin romper nada ni molestarte.** Reúne en una sola lista los programas y módulos de
winget, Microsoft Store, pip, npm y PowerShell Gallery, aplica solo lo que es seguro y te propone el resto.

Está en español y en inglés: usa el idioma de Windows o el que elijas en el icono junto al reloj.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/ventana-oscuro.png">
  <img src="docs/ventana-claro.png" alt="Ventana de WinGestor: lista de programas y módulos con su versión, la disponible y si es seguro actualizar">
</picture>

*Captura con datos de ejemplo.*

- 🐍 **Python sin romper entornos**: actualiza cada entorno en conjunto y vuelve atrás si algo falla.
- 🛡️ **Seguridad a la vista**: señala las actualizaciones de pip y npm que corrigen vulnerabilidades conocidas.
- 🎮 **No molesta**: espera mientras juegas, presentas o tienes algo a pantalla completa.
- 🤖 **Revisión con IA, si la quieres**: una segunda opinión sobre cada actualización, también con Ollama en tu equipo.
- 🪶 **Ligero**: nativo, en Rust; el icono junto al reloj ocupa unos 2 MB de memoria.
- 🔓 **Gratis y de código abierto**, sin servidores propios ni datos de uso.

![Se pulsa «Actualizar todo», se confirma y WinGestor actualiza los programas y módulos uno tras otro](docs/actualizar-todo.gif)

*«Actualizar todo» en un Windows de prueba; la espera está acelerada.*

## Descargar

**[⬇️ Descargar WinGestor para Windows](../../releases/latest)**: en «Assets», elige `WinGestor-x.y.z.msi` y ábrelo.
Al terminar se abre WinGestor; después lo tienes en el menú Inicio. Funciona en Windows 10 (2004 o posterior) y Windows 11, sin permisos de administrador. Los detalles están en
[Instalación](#instalación).

> [!IMPORTANT]
> **Los instaladores no están firmados.** Al abrirlos, Windows puede mostrar «Windows protegió su PC»
> (SmartScreen): pulsa **Más información** → **Ejecutar de todas formas**. Descárgalos solo de esta página; cada
> versión indica la huella SHA-256 de sus archivos para que puedas comprobarlos.

## Qué hace

- **Una lista para todo**: winget (y msstore), programas del registro de Windows que winget no reconoce,
  apps de Microsoft Store, módulos de Python (pip) del Python global y de los entornos virtuales de tus
  proyectos, paquetes globales de npm y módulos de PowerShell Gallery.
- **Cada actualización con su estado**: ✅ segura, ⚠️ versión mayor, ⛔ bloqueada (otro paquete exige la
  versión actual), 🔶 parcial (sube hasta la versión más nueva compatible) o 🛡️ corrige vulnerabilidades conocidas
  (consulta [OSV.dev](https://osv.dev)). Las bloqueadas nunca se aplican; las versiones mayores, solo si tú quieres.
- **Python sin romper entornos**: calcula con pip un plan conjunto de todo el entorno, lo instala en una
  sola orden, comprueba los archivos de cada paquete y ejecuta `pip check`. Si algo falla, vuelve a las versiones anteriores. Las builds de PyTorch con CUDA se
  actualizan desde el índice de PyTorch para no perder la aceleración por GPU.
- **Programas abiertos**: si un programa que hay que actualizar está abierto, pregunta si reiniciarlo
  (guarda la sesión de los navegadores y lo vuelve a abrir al terminar). Si la actualización falla porque
  otros programas usan sus archivos (p. ej. la cámara virtual de OBS cargada en una app de vídeo), te
  propone reiniciarlos también y reintentar.
- **Volver atrás**: durante 30 días puedes reinstalar la versión anterior de un programa de winget que
  WinGestor haya actualizado; esa versión ya no se vuelve a aplicar sola.
- **Historial**: qué se actualizó, qué falló y por qué, con filtros y buscador.
- **Ignorar actualizaciones**: sáltate una versión concreta o todas las de un programa o módulo. Siguen en la lista con
  el estado 🔕, pero ni se proponen ni se aplican. En pip, un módulo ignorado puede subir si otro que actualizas lo exige.
- **Buscar e instalar** paquetes de winget.
- **Llevarte tus programas a otro equipo**: «Guardar mi lista» anota en un archivo los programas de winget que tienes, y
  «Abrir una lista» selecciona los que faltan para instalarlos. Es el formato de `winget export`, así que también sirve
  con `winget import`. No incluye los módulos de pip, npm y PowerShell.

## WinGestor o UniGetUI

[UniGetUI](https://github.com/Devolutions/UniGetUI) también es gratis y de código abierto, tiene muchos más usuarios y años
de recorrido, y sirve para más cosas. Son programas con prioridades distintas:

**Te conviene más UniGetUI si…**

- usas Scoop, Chocolatey, Cargo, .NET Tool, uv, Bun o vcpkg, que WinGestor no admite;
- quieres copias de seguridad automáticas de tu lista de paquetes, también en la nube, o con sus opciones de instalación;
- necesitas elegir cómo se instala cada paquete, manejarlo desde la línea de órdenes o usarlo en macOS o Linux;
- prefieres un proyecto consolidado, con una empresa detrás.

**Te conviene más WinGestor si…**

- quieres dejarlo solo: separa lo seguro de las versiones mayores, que nunca aplica por su cuenta, y espera
  mientras juegas o presentas;
- programas en Python: actualiza cada entorno en conjunto, también los de tus proyectos, y vuelve atrás si algo falla;
- quieres ver qué actualizaciones de pip y npm corrigen vulnerabilidades conocidas;
- quieres una segunda opinión de una IA antes de actualizar, incluso con Ollama en tu equipo;
- prefieres algo pequeño y nativo: el icono ocupa unos 2 MB de memoria.

Datos de UniGetUI según su documentación, en diciembre de 2026. Si algo ha cambiado o no es exacto,
[dilo](../../issues).

## Instalación

Descarga `WinGestor-x.y.z.msi` de [Releases](../../releases) y ábrelo. Se instala **solo para tu usuario**
(en `%LOCALAPPDATA%\Programs\WinGestor`), sin permisos de administrador. Es un programa nativo, escrito
en Rust. Se desinstala desde «Aplicaciones instaladas».

La primera vez que abres WinGestor:

1. **Comprueba los requisitos** (Windows 10 2004 o posterior, winget, PowerShell 7 y el módulo
   `Microsoft.WinGet.Client`) e instala los que falten. Python y Node.js son opcionales: sin ellos
   simplemente no aparecen esas fuentes.
2. Te deja elegir **solo la aplicación** o **aplicación + actualizaciones automáticas** (el agente), y si quieres
   consultar las vulnerabilidades conocidas (ver [Datos y privacidad](#datos-y-privacidad-privacy-policy)).

WinGestor busca versiones nuevas de sí mismo en las Releases de este repositorio y se actualiza solo,
comprobando antes la huella SHA-256 del instalador descargado. Se puede desactivar en el menú del agente.

### El agente (opcional)

Un icono junto al reloj que comprueba cada hora y aplica lo que permitas (por defecto, todo menos las versiones
mayores; en su menú puedes dejarlo en solo las seguras). No hace nada hasta que lo eliges en el primer inicio.
El icono es un programa muy pequeño (unos 2 MB de memoria); el que comprueba y actualiza solo está abierto
mientras trabaja.

- Si un programa está abierto, te pregunta antes de reiniciarlo; puedes dejarlo para más tarde.
- **No molesta**: mientras juegas, presentas o tienes algo a pantalla completa, espera.
- Los avisos salen en el centro de notificaciones de Windows como «WinGestor» (respetan «No molestar»); al
  pulsarlos se abre la ventana.
- Lo que no puede aplicar solo (versiones mayores, programas de todo el equipo sin el servicio) queda
  propuesto para cuando abras la ventana.

### Programas instalados para todo el equipo

Actualizar un programa instalado para todos los usuarios necesita permisos de administrador. WinGestor
**nunca** muestra avisos de UAC por su cuenta al actualizar. Hay dos formas de hacerlo:

- **El servicio de Windows «WinGestor» (recomendado)**: se instala una vez desde el menú del agente, con un
  único aviso de UAC, en `Program Files\WinGestor Servicio`. A partir de ahí actualiza esos programas sin
  preguntar, también desde el agente. Antes de actualizar crea un punto de restauración de Windows (como
  mucho uno al día; si tienes la Protección del sistema desactivada no la activa).
- **Sin el servicio**: al abrir la ventana, Windows pide permiso una vez para un ayudante que vive mientras
  la ventana esté abierta. Si no lo aceptas, esos programas simplemente no se actualizan.

Qué acepta el servicio, por seguridad:

- Solo actualizar paquetes de winget **ya instalados** en el equipo, con identificadores validados: no
  instala nada nuevo ni ejecuta órdenes. Una operación a la vez.
- Solo escucha a usuarios que han iniciado sesión en este equipo (nunca por red), por una tubería con
  nombre que ningún otro programa puede suplantar.
- Se actualiza él mismo solo desde las Releases de este repositorio, comprobando la huella del instalador.
  Nunca instala un archivo que le pase la aplicación. Un administrador puede desactivarlo con el valor DWORD
  `Autoactualizar` = 0 en `HKLM\SOFTWARE\WinGestor\Servicio`.
- Se desinstala desde «Aplicaciones instaladas», aparte de la aplicación.
- Su registro está en `Program Files\WinGestor Servicio\registro`.

El código está en [`src/WinGestor.Servicio`](src/WinGestor.Servicio), en Rust: un único .exe de unos 2 MB,
con el mismo protocolo que la aplicación (`src/WinGestor.Motor/src/servicio.rs`).

## Revisión con IA (opcional)

Si la activas (botón ⚙ junto a «Revisar con IA»), una IA revisa cada actualización antes de aplicarla y da
un veredicto: **segura**, **revisar** o **no**. Con ella activada, el agente solo aplica lo que la IA da
por seguro; «no» nunca se aplica solo. La IA **nunca puede ejecutar ni cambiar nada**: solo lee y opina.

Proveedores:

- **Claude Code** (tu sesión de [Claude Code](https://claude.com/claude-code), sin clave). Permite la
  revisión **a fondo**: una sesión busca en la web qué cambia la versión nueva y otra, **sin acceso a la
  red**, lee cómo usan ese paquete tus proyectos. Ninguna de las dos tiene a la vez red y archivos.
- **API de Anthropic** (tu clave, guardada cifrada para tu usuario de Windows).
- **Compatible con OpenAI**, p. ej. [Ollama](https://ollama.com) en tu propio equipo.

Cuesta lo que cueste el proveedor que elijas: en ⚙ ves el consumo (tokens y coste estimado) y puedes poner
un límite de revisiones al día. Para los programas se usa por defecto un modelo más barato.

## Datos y privacidad (privacy policy)

WinGestor no tiene servidores propios ni envía datos de uso a nadie. Se conecta a:

- **Los repositorios de cada gestor de paquetes** (winget, Microsoft Store, PyPI, npm, PowerShell Gallery y
  download.pytorch.org), a través de esas mismas herramientas, para saber qué versiones hay y descargarlas.
- **[OSV.dev](https://osv.dev)** (de Google), para saber qué actualizaciones de pip y npm corrigen
  vulnerabilidades. Se envían los nombres y versiones de los módulos que tienen una actualización, nada más. Se
  elige en el primer inicio y se cambia en el menú del icono o en ⚙ ([su política](https://policies.google.com/privacy)).
- **La API de GitHub** (`api.github.com`), para buscar versiones nuevas de WinGestor y del servicio, y las
  notas de cada versión de los paquetes que se revisan con IA. Instalar solo las versiones nuevas de WinGestor se
  desactiva en el menú del icono ([su política](https://docs.github.com/site-policy/privacy-policies)).
- **Solo si activas la IA**, el proveedor que elijas recibe el nombre y las versiones del paquete, sus notas
  de cambios y, para los módulos de Python y npm, **fragmentos del código de tus proyectos** que usan ese
  paquete. Con Ollama en tu equipo, nada sale de él.

La configuración, las cachés y el registro se guardan solo en tu equipo, en `%LOCALAPPDATA%\WinGestor`.

## Antivirus

WinGestor hace cosas que algunos antivirus miran con lupa: actualiza programas, cierra aplicaciones y
lanza instaladores. Para que se pueda comprobar qué hace:

- se distribuye como MSI;
- los scripts de PowerShell que lanza son archivos `.ps1` legibles;
- los ejecutables no están comprimidos ni ofuscados.

Si tu antivirus lo bloquea, [abre un issue](../../issues) con el nombre de la detección.

## Política de firma de código (code signing policy)

Los instaladores publicados en [Releases](../../releases) se compilan con GitHub Actions a partir del código
de este repositorio (`.github/workflows/publicar.yml`). **No están firmados**; cada versión
indica la huella SHA-256 de sus archivos.

- Autores y revisores del código (committers and reviewers): [umbralcero](https://github.com/umbralcero)
- Aprobación de cada versión (approvers): [umbralcero](https://github.com/umbralcero)
- Privacidad (privacy policy): [Datos y privacidad](#datos-y-privacidad-privacy-policy)

Solo se publican versiones compiladas desde este repositorio, nunca binarios de terceros.

## Ayuda y opiniones

Para dudas, ideas u opiniones, escribe en [Discussions](../../discussions). Si algo falla,
[abre un issue](../../issues/new/choose).

## Seguridad

Para informar de una vulnerabilidad, mira [SECURITY.md](SECURITY.md). No abras un issue público.

## Para programadores: compilar desde el código

Solo hace falta si quieres modificar WinGestor o comprobar cómo se genera. Para usarlo basta con
[el instalador](#descargar).

WinGestor son cuatro programas en Rust, cada uno en su carpeta:

| Carpeta | Programa | Qué hace |
|---|---|---|
| `src/WinGestor.Ventana` | `WinGestor.exe` | La ventana. Solo muestra y pregunta. |
| `src/WinGestor.Motor` | `WinGestor.Motor.exe` | Todo el trabajo: buscar, revisar, actualizar. |
| `src/WinGestor.Agente` | `WinGestor.Agente.exe` | El icono junto al reloj. |
| `src/WinGestor.Servicio` | `WinGestor.Servicio.exe` | El servicio de Windows (opcional). |

Necesitas [Rust](https://rustup.rs) con las herramientas de compilación de C++ de Visual Studio (Build Tools). Para
generar los instaladores con [WiX 5](https://wixtoolset.org), además, el
[SDK de .NET](https://dotnet.microsoft.com/download) (WiX se descarga solo al compilar).

Pruebas: `cargo test` en cada carpeta. GitHub las ejecuta en cada cambio, junto con `cargo deny check`
(vulnerabilidades conocidas y licencias de las dependencias).

```powershell
git clone https://github.com/umbralcero/WinGestor.git
cd WinGestor
.\compilar.ps1 -SoloCompilar   # genera dist\WinGestor-x.y.z.msi y dist\WinGestor.Servicio-x.y.z.msi
```

Sin `-SoloCompilar`, además lo instala. Para desarrollo:
`src\WinGestor.Ventana\probar.ps1` compila la ventana y el motor y los abre sin tocar la copia instalada.

## Licencia

[MIT](LICENSE)
