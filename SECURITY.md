# Seguridad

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
