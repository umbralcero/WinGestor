# Seguridad

**Español** · [English](#security)

WinGestor instala y actualiza software, así que los fallos de seguridad son especialmente importantes.

## Cómo informar de una vulnerabilidad

**No abras un issue público.** Usa el formulario privado de GitHub:
pestaña **Security** → **Report a vulnerability**.

Indica la versión de WinGestor, qué has encontrado y, si puedes, cómo reproducirlo. Recibirás respuesta
lo antes posible; cuando esté corregido se publicará una versión nueva y, si procede, un aviso de seguridad.

## Versiones con soporte

Solo la última versión publicada en [Releases](../../releases). WinGestor se actualiza solo, así que lo
normal es tenerla.

## Cómo se protege la distribución

- Los instaladores se compilan con GitHub Actions desde este repositorio. No están firmados (ver la
  *Política de firma de código* en el README); cada versión indica la huella SHA-256 de sus archivos.
- La autoactualización solo descarga de las Releases de este repositorio y comprueba la huella SHA-256
  que publica GitHub antes de ejecutar nada.

---

# Security

[Español](#seguridad) · **English**

WinGestor installs and updates software, so security flaws matter even more than usual.

## How to report a vulnerability

**Do not open a public issue.** Use GitHub's private form:
**Security** tab → **Report a vulnerability**.

Include the WinGestor version, what you found and, if you can, how to reproduce it. You will get a reply as soon as
possible; once it is fixed, a new version will be published and, where appropriate, a security advisory.

## Supported versions

Only the latest version published in [Releases](../../releases). WinGestor updates itself, so you will normally have it.

## How distribution is protected

- The installers are built with GitHub Actions from this repository. They are not signed (see the
  *Code signing policy* in the [README](README.en.md)); each release lists the SHA-256 hashes of its files.
- Self-update only downloads from this repository's Releases, and checks the SHA-256 hash published by GitHub before
  running anything.
