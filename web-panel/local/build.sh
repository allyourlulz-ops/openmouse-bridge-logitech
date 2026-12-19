#!/usr/bin/env bash
# Builds the OpenMouse web panel for OpenMouse Bridge to serve locally
# (web-panel/dist, embedded into the Bridge binary by build.rs).
#
#   web-panel/local/build.sh            install, type-check, build, check
#   SKIP_INSTALL=1 web-panel/local/build.sh
#   RUN_TESTS=1 web-panel/local/build.sh   also run the panel's unit tests
set -euo pipefail
cd "$(dirname "$0")/.."
if [ "${SKIP_INSTALL:-0}" != 1 ]; then
    npm ci --no-audit --no-fund
fi
npx tsc --noEmit
npx vite build --config local/vite.config.ts
node local/check-dist.mjs dist
if [ "${RUN_TESTS:-0}" = 1 ]; then
    npm test
fi
