#!/usr/bin/env bash
# Build a Linux x64 release tarball: dist/docfoo-cli-<version>-linux-x64.tar.gz
# plus its .sha256 sidecar. Run from anywhere; builds the repo it lives in.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1 | tr -d '\r')"
[ -n "$VERSION" ] || { echo "could not read the workspace version" >&2; exit 1; }

case "$(uname -s)" in
  Linux) OS_TAG="linux-x64" ;;
  *) echo "release.sh builds Linux artifacts; use release.ps1 on Windows" >&2; exit 1 ;;
esac

# Keep the published Ubuntu 22.04 baseline; newer build hosts raise glibc requirements.
if [ "$(getconf GNU_LIBC_VERSION)" != "glibc 2.35" ]; then
  echo "Linux releases require Ubuntu 22.04 (glibc 2.35); use WSL Ubuntu-22.04." >&2
  exit 1
fi

echo "building docfoo $VERSION ($OS_TAG)…"
cargo build --release --locked --bin docfoo
( cd sidecar && { [ -d node_modules ] || bun install --frozen-lockfile; } \
  && DOCFOO_SIDECAR_TARGET="${DOCFOO_SIDECAR_TARGET:-bun-linux-x64}" ./build.sh docfoo-agent )

NAME="docfoo-cli-${VERSION}-${OS_TAG}"
DIST="dist/${NAME}"
rm -rf "$DIST"
mkdir -p "$DIST"
install -m 0755 target/release/docfoo "$DIST/docfoo"
install -m 0755 sidecar/docfoo-agent "$DIST/docfoo-agent"
cp install.sh LICENSE "$DIST/"
cp distribution/public/README.md distribution/public/SECURITY.md distribution/public/SUPPORT.md "$DIST/"

tar -C dist -czf "dist/${NAME}.tar.gz" "$NAME"
( cd dist && sha256sum "${NAME}.tar.gz" > "${NAME}.tar.gz.sha256" )
echo "wrote dist/${NAME}.tar.gz"
