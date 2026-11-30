#!/usr/bin/env bash
# Met à jour lookout sur cette machine : récupère, compile, relance. La bibliothèque des lecteurs vient avec.
set -euo pipefail
REPO="$(dirname "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")")"
cd "$REPO"
avant="$(git rev-parse --short HEAD)"
"${GIT:-git}" pull -q --ff-only
cargo build --release --locked --quiet
systemctl --user restart lookout
echo "lookout : $avant -> $(git rev-parse --short HEAD), relancé"
