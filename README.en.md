# WinGestor

[Español](README.md) · **English**

**Keeps Windows up to date without breaking things or getting in your way.** It brings programs and modules from
winget, the Microsoft Store, pip, npm and the PowerShell Gallery into a single list, applies only what is safe and
leaves the rest for you to decide.

The application speaks English and Spanish: it uses the language of Windows, or the one you choose from its icon next to
the clock.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/window-dark.png">
  <img src="docs/window-light.png" alt="WinGestor window: a list of programs and modules with the installed version, the available one and whether updating is safe">
</picture>

*Screenshot with sample data.*

- 🐍 **Python without broken environments**: updates each environment as a whole and rolls back if something fails.
- 🛡️ **Security at a glance**: flags pip and npm updates that fix known vulnerabilities.
- 🎮 **Stays out of the way**: waits while you play, present or use anything in full screen.
- 🤖 **AI review, if you want it**: a second opinion on each update, including with Ollama on your own computer.
- 🪶 **Lightweight**: native, written in Rust; the tray icon uses about 2 MB of memory.
- 🔓 **Free and open source**, with no servers of its own and no usage data.

![Pressing “Update all”, confirming, and WinGestor updating the programs and modules one after another](docs/update-all.gif)

*“Update all” on a test Windows; the wait is sped up.*

## Download

**[⬇️ Download WinGestor for Windows](../../releases/latest)**: under “Assets”, choose `WinGestor-x.y.z.msi` and
open it. WinGestor opens when it finishes; after that, you will find it in the Start menu. It works on Windows 10 (2004 or later) and Windows 11, and needs no administrator rights.

> [!IMPORTANT]
> **The installers are not signed.** When you open them, Windows may show “Windows protected your PC” (SmartScreen):
> click **More info** → **Run anyway**. Download them only from this page; each release lists the SHA-256 hashes of
> its files so you can check them.

## What it does

- **One list for everything**: winget (and msstore), programs in the Windows registry that winget does not recognise,
  Microsoft Store apps, Python (pip) modules from the global Python and from your projects' virtual environments,
  global npm packages and PowerShell Gallery modules.
- **A status for every update**: ✅ safe, ⚠️ major version, ⛔ blocked (another package requires the current version),
  🔶 partial (goes up to the newest compatible version) or 🛡️ fixes known vulnerabilities (checked against
  [OSV.dev](https://osv.dev)). Blocked updates are never applied; major versions, only if you want them.
- **Careful Python updates**: uses pip to work out one plan for the whole environment, installs it in a single command,
  checks each package's files and runs `pip check`. If something fails, it returns to the previous versions. PyTorch
  builds with CUDA are updated from the PyTorch index, so GPU acceleration is not lost.
- **Open programs**: if a program that needs updating is open, it asks whether to restart it (it saves the browser
  session and reopens the program afterwards).
- **Going back**: for 30 days you can reinstall the previous version of a winget program that WinGestor updated.
- **History**: what was updated, what failed and why, with filters and search.
- **Ignoring updates**: skip one version, or every version of a program or module. They stay in the list with the 🔕
  status, but are neither suggested nor applied. In pip, an ignored module may still go up if another one you update
  requires it.
- **Search and install** winget packages.
- **Taking your programs to another computer**: “Save my list” writes the winget programs you have to a file, and “Open a
  list” selects the missing ones so you can install them. It uses the `winget export` format, so it also works with
  `winget import`. It does not include pip, npm or PowerShell modules.

## WinGestor or UniGetUI

[UniGetUI](https://github.com/Devolutions/UniGetUI) is also free and open source, has many more users and years of
development behind it, and covers more ground. The two programs have different priorities:

**UniGetUI suits you better if…**

- you use Scoop, Chocolatey, Cargo, .NET Tool, uv, Bun or vcpkg, which WinGestor does not support;
- you want automatic backups of your package list, in the cloud too, or with its installation options;
- you need to choose how each package is installed, command-line control, or macOS or Linux;
- you prefer an established project with a company behind it.

**WinGestor suits you better if…**

- you want to leave it alone: it separates safe updates from major versions, which it never applies by itself, and it
  waits while you play or present;
- you write Python: it updates each environment as a whole, your projects' included, and rolls back if something fails;
- you want to see which pip and npm updates fix known vulnerabilities;
- you want a second opinion from an AI before updating, even with Ollama on your own computer;
- you prefer something small and native: the tray icon uses about 2 MB of memory.

UniGetUI details are taken from its documentation, December 2026. If something has changed or is not accurate,
[please say so](../../issues).

## Installation

The MSI installs **for your user only** (in `%LOCALAPPDATA%\Programs\WinGestor`). To uninstall it, use “Installed apps”.

The first time you open WinGestor:

1. **It checks the requirements** (winget, PowerShell 7 and the `Microsoft.WinGet.Client` module) and installs the
   missing ones. Python and Node.js are optional.
2. You choose **the application only** or **the application + automatic updates** (the agent), and whether to check
   for known vulnerabilities.

WinGestor updates itself from this repository's Releases, after checking the installer's SHA-256 hash. You can turn
this off in the agent's menu.

### The agent (optional)

An icon next to the clock that checks every hour and applies what you allow (by default, everything except major
versions; its menu lets you limit it to safe updates only). It does nothing until you choose it on first start. If a
program is open, it asks before restarting it. Whatever it cannot apply by itself is waiting when you open the window.

### Programs installed for all users

Updating these needs administrator rights, and WinGestor **never** shows UAC prompts of its own while updating. There
are two ways to do it:

- **The “WinGestor” Windows service (recommended)**: installed once from the agent's menu, with a single UAC prompt.
  It only updates winget packages that are **already installed**, only listens to users signed in on this computer
  (never over the network) and creates a restore point first (at most one a day, if System Protection is on).
- **Without the service**: when you open the window, Windows asks once for permission for a helper that runs while the
  window is open. If you decline, those programs are simply not updated.

## AI review (optional)

If you turn it on, an AI reviews each update before it is applied and gives a verdict: **safe**, **review** or **no**.
The agent then applies only what the AI considers safe. The AI **can never run or change anything**: it only reads and
gives an opinion.

- **Claude Code** (your own [Claude Code](https://claude.com/claude-code) session, no key needed). Allows an in-depth
  review: one session searches the web for what changes in the new version, and another, **with no network access**,
  reads how your projects use the package.
- **Anthropic API** (your key, stored encrypted for your Windows user).
- **OpenAI-compatible**, for example [Ollama](https://ollama.com) on your own computer.

The cost depends on the provider you choose. The settings show the usage, and you can set a daily limit.

## Data and privacy (privacy policy)

WinGestor has no servers of its own and sends no usage data to anyone. It connects to:

- **Each package manager's repositories** (winget, Microsoft Store, PyPI, npm, PowerShell Gallery and
  download.pytorch.org), through those same tools, to find and download versions.
- **[OSV.dev](https://osv.dev)** (by Google), to find out which pip and npm updates fix vulnerabilities. Only the names
  and versions of modules with an available update are sent. You choose this on first start and can change it later
  ([its policy](https://policies.google.com/privacy)).
- **The GitHub API** (`api.github.com`), to look for new versions of WinGestor and the service, and for release notes
  of packages reviewed with AI ([its policy](https://docs.github.com/site-policy/privacy-policies)).
- **Only if you turn on AI**, the provider you choose receives the package's name and versions, its release notes and,
  for Python and npm modules, **fragments of your projects' code** that use that package. With Ollama on your own
  computer, none of it leaves the computer.

Settings, caches and the log are stored only on your computer, in `%LOCALAPPDATA%\WinGestor`.

## Antivirus

WinGestor updates programs, closes applications and launches installers, which some antivirus products watch closely.
It is distributed as an MSI, the PowerShell scripts it runs are readable `.ps1` files and the executables are neither
packed nor obfuscated. If your antivirus blocks it, [open an issue](../../issues) with the name of the detection.

## Code signing policy

The installers in [Releases](../../releases) are built with GitHub Actions from the code in this repository
(`.github/workflows/publicar.yml`). **They are not signed**; each release lists the SHA-256 hashes of its files.

- Committers and reviewers: [umbralcero](https://github.com/umbralcero)
- Approvers: [umbralcero](https://github.com/umbralcero)
- Privacy policy: [Data and privacy](#data-and-privacy-privacy-policy)

## Help and feedback

For questions, ideas and feedback, use [Discussions](../../discussions). If something does not work,
[open an issue](../../issues/new/choose).

## Security

To report a vulnerability, see [SECURITY.md](SECURITY.md#security). Please do not open a public issue.

## Building from source

You need [Rust](https://rustup.rs) with the Visual Studio C++ Build Tools and, to generate the installers with
[WiX 5](https://wixtoolset.org), the [.NET SDK](https://dotnet.microsoft.com/download).

```powershell
git clone https://github.com/umbralcero/WinGestor.git
cd WinGestor
.\compilar.ps1 -SoloCompilar   # creates the two MSI files in dist\
```

Without `-SoloCompilar`, it also installs the application. The code and its comments are in Spanish.

## Licence

[MIT](LICENSE)
