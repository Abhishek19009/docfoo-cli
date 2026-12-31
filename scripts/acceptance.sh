#!/usr/bin/env bash
# Offline acceptance checks for the DocFoo CLI.
#
#   ./scripts/acceptance.sh
#
# Optional live check against a real workspace + model (spends API credits):
#   DOCFOO_ACCEPTANCE_WORKSPACE=/path/to/db \
#   DOCFOO_ACCEPTANCE_QUERY="How is X connected to Y?" \
#   ./scripts/acceptance.sh
set -euo pipefail
cd "$(dirname "$0")/.."

echo "== build =="
cargo build --bin docfoo --locked --offline

echo "== tests =="
cargo fmt -p docfoo-cli -- --check
cargo clippy -p docfoo-cli --all-targets --no-deps --locked --offline -- -D warnings
cargo test --workspace --locked --offline

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) DOCFOO=./target/debug/docfoo.exe ;;
  *) DOCFOO=./target/debug/docfoo ;;
esac

echo "== smoke: version envelope =="
"$DOCFOO" version --json | grep -q '"schema": "docfoo.cli/1"'
"$DOCFOO" help >/dev/null
"$DOCFOO" completions bash | grep -q docfoo

echo "== smoke: fresh workspace commands =="
WS="$(mktemp -d)"
trap 'rm -rf "$WS"' EXIT
DOCFOO_MODELS_DIR="$WS/models" "$DOCFOO" setup --check --json --workspace "$WS" >/dev/null
DOCFOO_MODELS_DIR="$WS/models" "$DOCFOO" doctor --json --workspace "$WS" >/dev/null
"$DOCFOO" kg --status --json --workspace "$WS" | grep -q '"exists": false'
"$DOCFOO" resources --list --json --workspace "$WS" >/dev/null
"$DOCFOO" notes --list --json --workspace "$WS" >/dev/null
if "$DOCFOO" kg --query "anything" --workspace "$WS" 2>/dev/null; then
  echo "kg --query should have failed without a graph" >&2
  exit 1
fi

if [ -n "${DOCFOO_ACCEPTANCE_WORKSPACE:-}" ] && [ -n "${DOCFOO_ACCEPTANCE_QUERY:-}" ]; then
  echo "== live KG query =="
  "$DOCFOO" kg --query "$DOCFOO_ACCEPTANCE_QUERY" \
    --workspace "$DOCFOO_ACCEPTANCE_WORKSPACE" --format slack --hermes-final
fi

echo
echo "all acceptance checks passed"
