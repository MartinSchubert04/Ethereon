#!/usr/bin/env bash
# Publica el badge de coverage del README: un JSON de shields.io (endpoint) en la rama
# `badges`, que tiene un solo commit y se pisa en cada corrida (no ensucia el historial).
#
#   bash .github/scripts/coverage-badge.sh 72.4
#
# Necesita GH_TOKEN con permiso de escritura (el github.token del workflow alcanza). Un push
# hecho con ese token no dispara otros workflows.
set -euo pipefail

PCT=$(LC_ALL=C printf '%.0f' "$1")
if   [ "$PCT" -ge 80 ]; then COLOR=brightgreen
elif [ "$PCT" -ge 60 ]; then COLOR=green
elif [ "$PCT" -ge 40 ]; then COLOR=yellow
elif [ "$PCT" -ge 20 ]; then COLOR=orange
else COLOR=red
fi

DIR="$RUNNER_TEMP/badges"
rm -rf "$DIR"
mkdir -p "$DIR"
cd "$DIR"
printf '{"schemaVersion":1,"label":"coverage","message":"%s%%","color":"%s"}\n' "$PCT" "$COLOR" > coverage.json

git init -q -b badges
git add coverage.json
git -c user.name="github-actions[bot]" \
    -c user.email="41898282+github-actions[bot]@users.noreply.github.com" \
    commit -q -m "coverage: $PCT%"
git push -q -f "https://x-access-token:${GH_TOKEN}@github.com/${GITHUB_REPOSITORY}.git" badges
echo "Badge: $PCT% ($COLOR)"
