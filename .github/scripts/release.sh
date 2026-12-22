#!/usr/bin/env bash
# Sube archivos al Release del tag actual, creandolo si todavia no existe. Sirve para los dos
# productos, segun el tag:
#   vX.Y.Z         Ethereon (desktop.yml)
#   etherm-vX.Y.Z  Etherm solo (etherm.yml)
#
#   bash .github/scripts/release.sh 0.2.0 Ethereon-0.2.0-setup.exe latest.json
#   bash .github/scripts/release.sh 0.4.0 Etherm-0.4.0-setup.exe Etherm-0.4.0-portable.zip
set -euo pipefail

V="$1"
shift
TAG="$GITHUB_REF_NAME"

case "$TAG" in
  etherm-v*)
    TITULO="Etherm $V"
    # Nunca el "latest" del repo: las Ethereon instaladas buscan su actualizacion en
    # releases/latest/download/latest.json, y un Release de Etherm no lo tiene.
    LATEST="--latest=false"
    cat > notas.md <<NOTAS
**Windows:** bajá \`Etherm-$V-setup.exe\` y abrilo. Se instala solo para tu usuario, sin pedir permisos de administrador, en \`%LOCALAPPDATA%\Programs\Etherm\`: queda en el menú Inicio y se abre con Win+R \`etherm\`. Si Etherm está abierto, sigue andando y la versión nueva se usa en la próxima ventana.

**Sin instalar:** \`Etherm-$V-portable.zip\` trae \`etherm.exe\` con la ConPTY de Windows Terminal (\`conpty.dll\`, \`OpenConsole.exe\`), que tienen que quedar en la misma carpeta.

Ethereon ya trae Etherm: si lo tenés instalado, no hace falta bajarlo aparte.
NOTAS
    ;;
  v*)
    TITULO="Ethereon $V"
    # Las apps instaladas buscan latest.json en el ultimo Release: pasa a serlo recien cuando
    # tiene sus archivos (ver abajo).
    LATEST="--latest=false"
    cat > notas.md <<NOTAS
**Windows:** bajá \`Ethereon-$V-setup.exe\` y abrilo. Se instala solo para tu usuario, sin pedir permisos de administrador. Incluye Etherm, la terminal nativa, que queda instalada al lado de Ethereon.

Si ya tenés Ethereon, no hace falta: se actualiza sola cuando no la estás usando (o con **Update** en la barra de arriba).
NOTAS
    ;;
  *)
    echo "El tag '$TAG' no es vX.Y.Z ni etherm-vX.Y.Z" >&2
    exit 1
    ;;
esac

if ! gh release view "$TAG" >/dev/null 2>&1; then
  gh release create "$TAG" --title "$TITULO" --notes-file notas.md "$LATEST" || gh release view "$TAG" >/dev/null
fi
gh release upload "$TAG" "$@" --clobber

# Repetir el workflow de una version vieja no la vuelve a poner como la ultima.
if [[ "$TAG" == v* ]]; then
  ACTUAL=$(gh release view --json tagName --jq .tagName 2>/dev/null || true)
  if [ -z "$ACTUAL" ] || [ "$(printf '%s\n' "$ACTUAL" "$TAG" | sort -V | tail -n 1)" = "$TAG" ]; then
    gh release edit "$TAG" --latest
  fi
fi
