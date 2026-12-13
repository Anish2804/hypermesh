#!/usr/bin/env bash
# Installs the pinned HyperMesh toolchains into user space (no sudo).
# Idempotent: each tool is skipped when the pinned version is already present.
# Versions are the single source of truth in CLAUDE.md ("Pinned versions").
set -euo pipefail

FOUNDRY_VERSION="v1.10.1"
SUI_VERSION="testnet-v1.86.0"
CMAKE_VERSION="4.5.1"
NINJA_VERSION="1.13.2"
CLANG_TOOLS_VERSION="23.1.6"   # clang-tidy wheel; clang-format wheel is 23.1.5
CLANG_FORMAT_VERSION="23.1.5"

BIN="${HOME}/.local/bin"
mkdir -p "${BIN}"
# Download to disk, not /tmp: on WSL /tmp is a RAM-backed tmpfs and the Sui
# release archive alone is larger than the free tmpfs space.
TMP="${XDG_CACHE_HOME:-$HOME/.cache}/hypermesh-install/$$"
mkdir -p "${TMP}"
trap 'rm -rf "${TMP}"' EXIT

log() { printf '\033[1;34m[install]\033[0m %s\n' "$*"; }
have_version() { command -v "$1" >/dev/null 2>&1 && "$1" --version 2>/dev/null | grep -q "$2"; }

# --- Foundry (forge, cast, anvil, chisel) from the signed release tarball, sha256-verified.
if have_version forge "${FOUNDRY_VERSION#v}"; then
  log "foundry ${FOUNDRY_VERSION} present"
else
  log "installing foundry ${FOUNDRY_VERSION}"
  base="https://github.com/foundry-rs/foundry/releases/download/${FOUNDRY_VERSION}"
  asset="foundry_${FOUNDRY_VERSION}_linux_amd64.tar.gz"
  curl -fsSL -o "${TMP}/${asset}" "${base}/${asset}"
  curl -fsSL -o "${TMP}/sum" "${base}/foundry_${FOUNDRY_VERSION}_linux_amd64.sha256"
  expected="$(awk '{print $1}' "${TMP}/sum" | head -1)"
  actual="$(sha256sum "${TMP}/${asset}" | awk '{print $1}')"
  [[ "${expected}" == "${actual}" ]] || { echo "foundry checksum mismatch" >&2; exit 1; }
  tar -xzf "${TMP}/${asset}" -C "${TMP}"
  install -m 0755 "${TMP}"/{forge,cast,anvil,chisel} "${BIN}/"
fi

# --- Sui CLI (testnet release line, matches the network we deploy to).
if have_version sui "${SUI_VERSION#testnet-v}"; then
  log "sui ${SUI_VERSION} present"
else
  log "installing sui ${SUI_VERSION}"
  asset="sui-${SUI_VERSION}-ubuntu-x86_64.tgz"
  # The archive bundles ~10 large binaries; stream it and extract only `sui`.
  mkdir -p "${TMP}/sui"
  curl -fsSL "https://github.com/MystenLabs/sui/releases/download/${SUI_VERSION}/${asset}" \
    | tar -xz -C "${TMP}/sui" ./sui
  install -m 0755 "${TMP}/sui/sui" "${BIN}/sui"
fi

# --- CMake, Ninja, clang-tidy, clang-format as isolated uv tools (no sudo needed).
command -v uv >/dev/null || { echo "uv is required: https://docs.astral.sh/uv/" >&2; exit 1; }
uv tool install --quiet "cmake==${CMAKE_VERSION}" || true
uv tool install --quiet "ninja==${NINJA_VERSION}" || true
uv tool install --quiet "clang-tidy==${CLANG_TOOLS_VERSION}" || true
uv tool install --quiet "clang-format==${CLANG_FORMAT_VERSION}" || true

# --- Python 3.13 for ml/ (uv-managed, does not touch the system Python).
uv python install 3.13 >/dev/null

log "done. Versions:"
forge --version | head -1
sui --version
cmake --version | head -1
clang-tidy --version | grep -m1 version || true
uv --version
cat <<'EOF'
Not installed by this script (shared, global toolchains other projects on this
machine may depend on; upgrade them yourself if you want local parity with CI):
  - Solana/Agave CLI 4.5.0  (agave-install init 4.5.0)
  - Anchor 1.2.2            (avm install 1.2.2 && avm use 1.2.2)
  - Rust 1.100.1            (pinned by rust-toolchain.toml; rustup fetches it)
  - Node 26 LTS + pnpm 12.29.0
EOF
