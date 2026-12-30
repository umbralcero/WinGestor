# WinGestor

Aplicación nativa de Windows, toda en Rust, para ver, actualizar e instalar programas y módulos de varias
fuentes: winget, registro de Windows, Microsoft Store, pip (Python global y venvs de proyectos),
npm global y módulos de PowerShell Gallery. Cuatro programas en `src/`: Ventana (`WinGestor.exe`), Motor, Agente y
Servicio. Objetivo: mantener
**todo actualizado sin molestar** (solo lo seguro, el resto se propone).

Si existe `CLAUDE.local.md` (no se sube a GitHub), léelo también: tiene las notas del equipo de cada persona.

## Publicar cada versión

**Tras cualquier cambio en el programa**:

1. Sube la versión en el archivo `VERSION` de la raíz (semver: parche para arreglos, menor para funciones nuevas).
2. Compila y prueba la versión de desarrollo.
3. Ejecuta `.\compilar.ps1`: compila los cuatro .exe, genera `dist\WinGestor-<versión>.msi` con WiX 5
   (`installer/`) y lo instala con `msiexec /qn` (por usuario, sin administrador). `-Abrir` abre la ventana;
   `-SoloCompilar` no instala.
4. Comprueba la versión instalada.

## Antivirus

WinGestor actualiza programas, cierra aplicaciones y lanza instaladores, y algunos antivirus lo detectan por ese
comportamiento. Se distribuye como MSI, los scripts de PowerShell son archivos .ps1 legibles y los .exe van sin
comprimir ni ofuscar. Los instaladores publicados no están firmados.

## Instalación (MSI) y primer inicio

- `installer/Package.wxs` (WiX **5**, licencia MS-RL): por usuario en
  `%LOCALAPPDATA%\Programs\WinGestor`, acceso directo, entrada Run del agente si `AGENTE=1` (se recuerda en
  `HKCU\Software\WinGestor\Agente`), `RELANZARAGENTE=1`/`ABRIRVENTANA=1` para la autoactualización.
- La primera vez que se abre: `src/WinGestor.Ventana/src/inicio.rs` = requisitos (orden `requisitos` del motor, `requisitos.rs`) (winget, pwsh 7, módulo Microsoft.WinGet.Client,
  Python/Node opcionales) + modo (con/sin agente). `configuracion.rs` aplica la elección.
- Si `Agente=1` pero falta la entrada Run (o apunta a un .exe que no existe), la ventana principal avisa
  (`configuracion::falta_agente`) con «Volver a ponerlo» / «Ya no lo quiero». **Nunca** se restaura sola.
- Al arrancar, el motor llama a `procesos::refrescar_path()`: si lo lanza msiexec, el PATH no trae WindowsApps
  (winget y pwsh de la Store).
- Autoactualización (`app.rs` del motor): última Release de GitHub (`WINGESTOR_GITHUB_REPOSITORY` al
  compilar; vacía = desactivado), descarga `WinGestor-x.y.z.msi`, comprueba el SHA-256 (`digest` de GitHub) y lo instala con msiexec.
  Si hay otra instalación en marcha (mutex `Global\_MSIExecute`), espera su turno. El icono no se cierra antes: lo cierra (WM_CLOSE) y lo relanza el MSI.

## Modos del ejecutable

- Sin argumentos / `--tras-actualizar`: ventana principal (o el primer inicio si falta `FirstRunDone`).
- **Agente** = icono + comprobación (no hace nada, y se cierra, hasta que se termina el primer inicio: `FirstRunDone`):
  - `WinGestor.Agente.exe` (**Rust**, `src/WinGestor.Agente`, ~0,5 MB, ~2 MB privados; versión = la de `VERSION` vía
    `build.rs`; `cargo build --release --locked` desde su carpeta): icono junto al reloj (Shell_NotifyIcon, menú
    nativo), siempre en marcha. Cada 30 s mira en `agente-estado.json` si toca comprobar (no en pausa ni con
    `ocupado.rs` = UserFocus) y lanza `WinGestor.Motor.exe --comprobar [--completa] [--app]` (`trabajador::motor()`). El menú escribe
    `settings.json` (JSON genérico, conserva el resto) y la entrada Run (`"…\WinGestor.Agente.exe"`); lo que necesita
    ventanas lo abre con `WinGestor.exe --historial`/`--ajustes-ia`; el servicio lo instala
    `WinGestor.Motor.exe --instalar-servicio` (`instalar_servicio.rs`).
  - Canal: **tubería con nombre** `\\.\pipe\WinGestor.Agente.<sesión>` que crea el icono (`trabajador.rs`) y abre
    `canal.rs` del motor (han de cambiar a la vez): solo el usuario, sin red, `FIRST_PIPE_INSTANCE`, el icono solo
    acepta procesos que ha lanzado él (por PID) y el motor comprueba que el servidor es `WinGestor.Agente.exe` de su
    carpeta. JSON por línea: primero el saludo `{"Tipo":"hola","Version":N}` (versión del protocolo: `PROTOCOLO` en
    los dos; si no coincide, el icono cierra la conexión), luego eventos
    `{"Tipo":"estado"|"aviso",…}` y órdenes `{"Orden":"buscar"|"salir"|…}`. Pruebas del contrato: `cargo test`
    (leen el archivo del otro lado con `include_str!`), en «Compilar».
  - Avisos: notificaciones de Windows (`notificacion.rs`, WinRT) con el AUMID `umbralcero.WinGestor`, que el MSI pone
    en el acceso directo del menú Inicio; al pulsarlas se abre la ventana. Sin ese acceso directo, globo del icono.
  - `agente.log` lo escriben varios procesos: bloqueo con nombre `Local\WinGestor.Registro` (`registro.rs`).
    Los errores no capturados (pánicos) se anotan ahí.
  - Al compilar Rust, `compilar.ps1` pasa `--remap-path-prefix` para que los .exe no lleven rutas del equipo.
    Los procesos hijos se lanzan sin redirigir la entrada/salida estándar.
  - **Motor** `WinGestor.Motor.exe` (**Rust**, `src/WinGestor.Motor`, ~6 MB, ~7 MB privados; versión = la de `VERSION`
    vía `build.rs`; `cargo build --release --locked` desde su carpeta; pruebas: `cargo test`, `cargo clippy`,
    `cargo deny check`): **todo el trabajo de verdad**.
    `--comprobar` (`comprobacion.rs`; estado en `estado.rs`): busca (`catalogo.rs`, `fuentes/`), revisa con IA (`ia/`), aplica lo
    que permita `AutoApply` (`ajustes.rs`), se cierra al terminar; solo sigue abierto mientras haya programas esperando
    la ventanita (`dialogo.rs`, Win32 nativa, clase `WinGestor.Pregunta`). Programas abiertos: `abiertos.rs`. Canal con
    el icono: `canal.rs`. Tuberías con nombre: `tuberia.rs`. HTTP: `ureq` con el TLS de Windows (`http.rs`). Lee y escribe los mismos archivos
    que la app (`settings.json`, `agente-estado.json`, `fallos-recientes.json`, `ia-veredictos.json`, `ia-uso.jsonl`,
    `agente.log`) con los mismos nombres y formatos. Pruebas en desarrollo: `--probar-lista salida.txt`,
    `--probar-ventana salida.json` (la lista que recibe la ventana), `--probar-abiertos salida.txt [paquete] [--aviso]`,
    `--probar-dialogo salida.txt [n]` y `--probar-ia salida.txt <proveedor> [modelo] [paquete]` (no guardan nada).
    Si el icono se cierra de golpe, termina lo que hace y sale.
  - **La ventana usa el motor** (`motor.rs` de la ventana ↔ `ventana.rs` del motor, han de cambiar a la vez; `PROTOCOLO`
    en los dos, comprobado en `cargo test`): la ventana crea `\\.\pipe\WinGestor.Ventana.<guid>`
    (solo el usuario, `FirstPipeInstance`), lanza `WinGestor.Motor.exe --ventana <nombre>` (sin redirigir nada) y solo
    acepta ese PID; el motor comprueba que el servidor es `WinGestor.exe` de su carpeta. JSON por línea: saludo
    `{"Tipo":"hola","Version":N}`, órdenes `{"N":n,"Orden":"cargar"|"revisar"|"abiertos"|"cerrar"|"forzar"|"actualizar"|
    "anterior"|"desinstalar"|"buscar"|"instalar"|"ignorar"|"guardar-lista"|"leer-lista"|"app-buscar"|"app-instalar"|"probar-ia"|"requisitos",…}` y eventos
    `progreso`/`lista`/`fin` con el mismo `N`. Los paquetes se nombran por su índice en la última lista; `cargar` manda
    listas parciales mientras llegan las fuentes. Cada orden va en su hilo; al cerrarse la ventana, el motor acaba lo
    que hace y sale.
  - Aplicaciones abiertas: en el agente, la ventanita `dialogo.rs` (una casilla por aplicación; "Reiniciar… y
    actualizar", no el PC); en la ventana, «Cerrar y actualizar» / «Omitirlos». Al cerrarlas (`abiertos.rs`): primero el Gestor de reinicio de Windows (RmShutdown sin forzar, solo procesos
  principales; los auxiliares hacen que falle con 351): los navegadores guardan la sesión y cierran sin "¿cerrar
  pestañas?". Después, como con la X (3 min para contestar) y termina las que quedan junto al reloj sin ventana visible
  (Teams, Slack); las empaquetadas (MSIX) se reabren por `shell:AppsFolder\<AUMID>` porque su carpeta cambia.
  **Programas vinculados**: si una actualización falla, `abiertos.rs` busca también otros programas con DLL del
  paquete cargadas (de su carpeta o de compañeras en ProgramData/Archivos comunes, p. ej. la cámara virtual de OBS) y se pregunta si cerrarlos, reintentar y reabrirlos. Solo tras un fallo:
  los antivirus y las extensiones del Explorador (7-Zip) se cargan en casi todos los programas.
  El icono se cierra con WM_CLOSE (así lo pide el instalador, que no mata procesos) o con la señal `Local\WinGestor.Agente.Salir` (`compilar.ps1`).
- `WinGestor.Motor.exe --ayudante <pid> <tubería> <sid>` (`ayudante.rs`): el motor de la ventana lo lanza al cargar la lista
  **solo si no responde el servicio** (**único aviso de UAC**); actualiza por tubería con nombre los winget de todo el equipo; solo acepta Ids de paquetes ya
  instalados; se cierra con la ventana. Usa el módulo de winget de `Program Files` (AllUsers), que instala si falta.
- **Servicio de Windows** `WinGestor` (**Rust**, `src/WinGestor.Servicio`, versión = la de `VERSION` vía `build.rs`, cuenta SYSTEM,
  ~2 MB; `cargo build --release --locked` **desde su carpeta** para que aplique `.cargo/config.toml`
  (CRT estático); hace falta rustup y las Build Tools de C++; pruebas: `cargo test`, `cargo clippy`, `--consola`):
  MSI para todo el equipo (`installer/Servicio`, `Program Files\WinGestor Servicio`), un UAC al instalarlo; el MSI de
  la app lo lleva dentro (`WinGestor.Servicio.msi`) y el menú del agente lo instala. Tubería `WinGestor.Servicio`
  (solo INTERACTIVE, nunca red), protocolo JSON por línea en PascalCase: `servicio.rs` (motor) y `src/protocolo.rs`
  (servicio) han de cambiar a la vez. Solo
  "version" y "actualizar <Id>": comprueba con `winget list` que ya está instalado (si SYSTEM no lo ve, es de usuario
  y la app lo actualiza como el usuario). winget.exe por su ruta en `WindowsApps`, funciona como SYSTEM
  (las bibliotecas de Visual C++ las toma del paquete `Microsoft.VCLibs.140.00.UWPDesktop`, que va con winget).
  Registro en `Program Files\WinGestor Servicio\registro\servicio.log` (solo pueden
  escribir ahí SYSTEM y los administradores). El cliente (`servicio.rs` del motor) comprueba que
  quien atiende la tubería está en la sesión 0. Si responde, la ventana no lanza el ayudante (cero UAC).
  Seguridad: la tubería se crea con `FirstPipeInstance` (si otro programa la creó antes, no se une) y como mucho
  10 conexiones; una sola operación a la vez (`BLOQUEO_WINGET`); winget en un objeto de trabajo
  (`procesos.rs`) para terminarlo con sus instaladores si se pasa de tiempo.
  La app solo lanza con UAC el `WinGestor.Servicio.msi` incluido si su SHA-256 coincide con
  `WINGESTOR_SERVICIO_SHA256` (grabado en el motor al compilar por `compilar.ps1`/`publicar.yml`) y lo mantiene abierto sin escritura mientras se instala.
  **Autoactualización** (`autoactualizacion.rs`): a los 10 min y cada 24 h mira la última Release de
  `WINGESTOR_GITHUB_REPOSITORY` (variable de entorno al compilar; vacía = desactivada), descarga `WinGestor.Servicio-x.y.z.msi` a una
  carpeta temporal de SYSTEM, comprueba el `digest` y lo instala con msiexec. Nunca instala un MSI que le pase la app.
  Un administrador la desactiva con `HKLM\SOFTWARE\WinGestor\Servicio\Autoactualizar` = 0 (DWORD).
  `compilar.ps1` solo lo reinstala con `-ConServicio` (UAC): úsalo si cambia el servicio o su protocolo.
- WinGestor **nunca** lanza UAC al actualizar: sin servicio ni ayudante, los winget de todo el equipo no se tocan
  (en el agente quedan "para cuando abras WinGestor").

## Idiomas (español e inglés)

`src/WinGestor.Motor/src/idioma.rs`, compartido por los cuatro programas con `#[path]`. Cada texto lleva sus dos versiones
juntas: `t!("español", "English")` y, con datos, `tf!("Faltan {n}", "{n} missing")`; todo texto nuevo que se vea o se
anote en el registro va así. Idioma: `Language` de `settings.json` ("es", "en"; vacío = el de Windows), que se elige en el
menú del icono o en ⚙; el servicio usa el de Windows.
- **No se traduce** lo que se guarda, se compara o viaja entre programas: claves (`Fuente::nombre`; para mostrar,
  `Fuente::rotulo`), veredictos, nombres de órdenes, `ERROR_NO_INSTALADO`.
- `agente.log` puede tener apuntes en los dos idiomas: `Clase::de` (`historial.rs`) los clasifica por cómo empiezan, así que
  un apunte nuevo de esas clases ha de empezar igual que los que ya reconoce.
- A la IA se le pregunta en español; solo el motivo se pide en el idioma de la ventana (`formato_del_veredicto`).
- En las pruebas los textos salen en español; `idioma::en_ingles` prueba los ingleses.

## La ventana (`src/WinGestor.Ventana`)

Capa visual propia, sin bibliotecas de interfaz (todo MIT): Direct2D + DirectWrite sobre Mica, ~1 MB, ~24 MB privados.
Colores y medidas de Windows 11 (`tema.rs`), claro y oscuro (`--oscuro` lo fuerza al probar).
- `marco.rs`: lo común a todas las ventanas (barra de título, controles, tablas, preguntas, ratón, teclado). Cada ventana
  es una `Vista`: `principal.rs`, `historial.rs`, `ajustes_ia.rs`, `inicio.rs`. En cada pintada se apuntan las partes que
  se pueden pulsar (`Marco::partes`); el ratón, el tabulador y la accesibilidad trabajan sobre esa lista.
- `accesible.rs`: UI Automation (lectores de pantalla). Cada parte tiene una `Zona` única: si se repite, un lector entra en
  bucle (los textos sueltos, con `Marco::aviso`, que los numera). Los campos secretos no se pueden leer.
- `tareas.rs`: lo que hacen los botones, en hilos; hablan con la ventana por `recado.rs`. Se prueban con un puente simulado.
- `recursos/iconos.ttf`: solo los iconos usados de Fluent System Icons (MIT); al añadir uno hay que regenerarla.
- Comparte por `#[path]` archivos del agente (`ajustes.rs`) y del motor (`registro.rs`, `tuberia.rs`, `util.rs`): no pasar
  `cargo fmt` desde aquí, que los reformatea.
- Probar sin tocar la copia instalada: `probar.ps1`.

## Revisión con IA (opcional)

`src/WinGestor.Motor/src/ia/` (los ajustes, en `configuracion.rs` y `ajustes_ia.rs` de la ventana): la IA da un veredicto (segura / revisar / no) sobre cada actualización (`ReviewAll`, por defecto) o
solo sobre las versiones mayores. Con `ReviewAll` **el agente no aplica nada que la IA no dé por seguro**; lo que aún
no ha revisado espera a la siguiente hora (25 por comprobación, 40 min como mucho). Si la IA no responde a nada
(`ReviewResult.Unavailable`), esa comprobación usa las reglas de siempre. "no" nunca se aplica solo, ni con "Todo".
- **A fondo** (`DeepReview`, solo Claude Code): dos sesiones `claude -p --restricted --permission-prompts none` que
  **nunca tienen a la vez red y archivos** (una página maliciosa no puede sacar nada del equipo):
  1. Investigación: solo `WebSearch,WebFetch`, en una carpeta temporal vacía → informe de cambios.
  2. Inspección del código: solo `Read,Grep,Glob`, confinadas por `--restricted` a las carpetas del código → veredicto.
     Venv: la carpeta del proyecto. Paquetes globales (pip, npm, PowerShell): `ScriptFolders` (settings.json) más
     las carpetas que contienen proyectos con venv (p. ej. `C:\Codigo`; nunca la raíz ni el perfil entero).
     Programas (winget, Store): sin fase 2, el veredicto sale del informe.
- **Rápida** (resto de proveedores): una pregunta sin herramientas con lo que reúne `datos.rs` (notas de GitHub
  Releases o CHANGELOG vía PyPI/npm, `winget show`, dependientes y líneas de los proyectos venv).

Proveedores (`proveedores.rs`): Claude Code (sesión del usuario; modelo `opus`/`sonnet`/vacío), API de Anthropic (SDK
oficial `anthropic` con su TLS `native-tls`, `claude-opus-5-5` por defecto, con `fallbacks` del servidor; clave cifrada con DPAPI en
`clave-anthropic.bin`), compatible con OpenAI (p. ej. Ollama en `localhost:11434/v1`). Veredictos en
`%LOCALAPPDATA%\WinGestor\ia-veredictos.json` por paquete+entorno+versiones (`Deep`: los rápidos se repiten a fondo).
Ventana: "Revisar con IA" (resumen y botón "Actualizar las N seguras") y ⚙ (`ajustes_ia.rs`).
El botón «Probar» de los ajustes usa la orden `probar-ia` del motor. A Claude Code le pasa las instrucciones por la
entrada estándar **desde un archivo temporal** (`procesos::ejecutar_con_entrada`), no por una tubería.

## Protecciones de actualización

- pip: plan conjunto por entorno (`pip install --dry-run --report`), instalación en una orden, comprobación de
  archivos de cada paquete (PySide6 y sus piezas comparten archivos y pip los borraba) con `--force-reinstall`,
  `pip check` y vuelta atrás si algo falla. torch/torchvision con CUDA desde un mini-índice de PyTorch.
- Versiones mayores (⚠️) y bloqueadas (⛔) no se aplican solas. Al automatizar la interfaz, **cancelar si la
  confirmación lista versiones mayores**. En winget solo cuentan como mayores si el primer número es menor de 50
  (`IsProgramMajorBump`: navegadores y versiones por fecha cambian el primero sin que signifique nada).
- Seguridad (🛡️): `osv.rs` consulta OSV.dev (pip y npm; solo nombres y versiones; se desactiva con
  `CheckVulnerabilities`, que se elige en el primer inicio, el menú del icono o ⚙) y marca lo
  que corrige vulnerabilidades: se revisa antes y la IA lo sabe.
- WinGestor no se gestiona a sí mismo desde la lista (`PROPIO` en `fuentes/winget.rs`): se actualiza con `app.rs`.
- Programas de winget: `versiones.rs` guarda la versión anterior 30 días y la ventana ofrece «Versión anterior»
  (`Install-WinGetPackage -Version -Force`, solo si ya está instalado; los de todo el equipo, con el ayudante).
  La versión de la que se vuelve atrás no se aplica sola.
- Ignoradas (🔕): `ignoradas.rs` guarda en `ignoradas.json` la versión que se salta de cada paquete (o `*`, todas; en pip,
  por entorno). `Paquete::tiene_actualizacion` es falso para ellas: ni la ventana ni el agente las aplican.
- Listas de programas: `lista.rs`, en el formato de `winget export` (solo winget y msstore, sin versiones). Al abrir una se
  validan los identificadores; los cuadros de archivo están en `archivos.rs` de la ventana.
- El servicio crea un punto de restauración (como mucho uno al día) antes de actualizar programas; si la Protección
  del sistema está desactivada no la activa, solo lo anota.
- El agente espera (ni ventanitas ni instaladores) mientras juegas, presentas o hay algo a pantalla completa
  (`ocupado.rs`, el criterio de Windows para las notificaciones). Los fallos recientes se guardan en
  `fallos-recientes.json` para preguntar por los programas vinculados también tras reiniciar el agente.
- IA: límite diario (`DailyLimit`, 60; «Revisar con IA» no se para por él) y modelo más barato para programas
  (`ProgramModel`; automático: `sonnet` en Claude Code), que solo resumen notas sin leer código.
- Historial: `historial.rs` de la ventana (botón y menú del icono) sobre `agente.log`. Pruebas en desarrollo:
  `WinGestor.Motor.exe --probar-lista salida.txt` (estado de cada actualización).
- Límite de tiempo por orden: 10 min consultas, 1 h instalaciones (`procesos.rs`).

## GitHub (umbralcero/WinGestor)

Todo funciona **sin pagar nada**. `compilar.yml` compila y prueba en cada push/PR (incluye `cargo deny check`: vulnerabilidades de RustSec, licencias
y orígenes, `deny.toml` de cada crate); `publicar.yml` publica al crear una
etiqueta `vX.Y.Z` (= `VERSION`): MSI del servicio → firma → MSI de la app (con el del servicio dentro y su
huella) → firma → análisis de Kaspersky → `gh release create` con los dos MSI (`.signpath/artifact-configuration.xml`: `<msi-file>`). Los
pasos de firma (SignPath) solo se ejecutan si existen sus variables; sin ellas publica sin firmar y lo dice en las notas. El análisis (`.github/scripts/analizar-kaspersky.ps1`,
API de opentip.kaspersky.com, secreto `KASPERSKY_TOKEN`) impide publicar solo si hay detecciones; sin clave o sin respuesta,
avisa y sigue. `kaspersky.yml` lo repite a mano con una versión publicada. Acciones fijadas por hash. Commits con el correo noreply.
