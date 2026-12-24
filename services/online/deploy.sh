#!/usr/bin/env bash
# Despliegue en el server Linux (se puede correr las veces que haga falta): construye y levanta el
# contenedor, espera el healthcheck y lo publica en la tailnet. No toca git: despliega lo que hay.
# Uso:  ./services/online/deploy.sh   (desde cualquier carpeta)
set -euo pipefail

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PORT=7740
CONTAINER=etherm-online
HEALTH_TIMEOUT_S=90

say() { printf '\033[1;36m==>\033[0m %s\n' "$*"; }
die() { printf '\033[1;31mxx\033[0m %s\n' "$*" >&2; exit 1; }

command -v docker >/dev/null || die "falta docker"
command -v tailscale >/dev/null || die "falta tailscale"

say "Construyendo y levantando el contenedor"
cd "$DIR"
docker compose up -d --build

say "Esperando el healthcheck"
deadline=$((SECONDS + HEALTH_TIMEOUT_S))
until [ "$(docker inspect --format '{{.State.Health.Status}}' "$CONTAINER" 2>/dev/null)" = healthy ]; do
  [ "$SECONDS" -lt "$deadline" ] || { docker compose logs --tail 50 >&2 || true; die "el contenedor no quedó sano"; }
  sleep 2
done

# TCP directo en la tailnet: WireGuard ya cifra el camino.
ts() { tailscale "$@" 2>/dev/null || sudo tailscale "$@"; }
status="$(ts serve status || true)"
grep -q "tcp://[^ ]*:${PORT}\b" <<<"$status" || ts serve --bg --tcp="$PORT" "tcp://127.0.0.1:${PORT}" >/dev/null
dns="$(ts status --json | sed -n 's/.*"DNSName": *"\([^"]*\)\.".*/\1/p' | head -n1)"
say "Listo. En Etherm, Settings → Online → Server: ${dns}"
