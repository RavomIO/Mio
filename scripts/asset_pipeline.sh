#!/usr/bin/env bash
# Reproducible Font & Icon Asset Pipeline for Mio (aligned with RavomIO G1).
#
# Usage:
#   ./scripts/asset_pipeline.sh                       # Verify licenses, charset, cjk_fonts.rs, and cpui-icons pruning
#   ./scripts/asset_pipeline.sh check --with-tests    # Also build cpui-fontconv and run cjk_glyph_coverage
#   ./scripts/asset_pipeline.sh generate-fonts        # Regenerate crates/mio-embedded/src/cjk_fonts.rs
#   ./scripts/asset_pipeline.sh generate-fonts --dry-run
#   ./scripts/asset_pipeline.sh prune-icons           # Print JSON report of used vs pruned cpui-icons

set -euo pipefail
cd "$(dirname "$0")/.."

PYTHON_BIN="python3"
for candidate in python3 python3.13 python3.12 python3.11; do
    if command -v "$candidate" >/dev/null 2>&1 && "$candidate" -c 'import tomllib' >/dev/null 2>&1; then
        PYTHON_BIN="$candidate"
        break
    fi
done

exec "$PYTHON_BIN" scripts/asset_pipeline.py "$@"
