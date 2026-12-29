#!/usr/bin/env bash
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "App Store Connect validation and upload must run on macOS." >&2
  exit 1
fi

mode="${APP_STORE_DELIVERY_MODE:-}"
pkg_path="${APP_STORE_PKG_PATH:-}"
key_id="${APP_STORE_CONNECT_API_KEY_ID:-}"
issuer_id="${APP_STORE_CONNECT_API_ISSUER_ID:-}"
key_base64="${APP_STORE_CONNECT_API_KEY_BASE64:-}"
altool_bin="${ALTOOL_BIN:-xcrun}"

if [[ "$mode" != "validate_only" && "$mode" != "upload" ]]; then
  echo "APP_STORE_DELIVERY_MODE must be validate_only or upload." >&2
  exit 1
fi
if [[ -z "$pkg_path" || ! -f "$pkg_path" || "$pkg_path" != *.pkg ]]; then
  echo "APP_STORE_PKG_PATH must point to an existing .pkg file." >&2
  exit 1
fi
for name in APP_STORE_CONNECT_API_KEY_ID APP_STORE_CONNECT_API_ISSUER_ID APP_STORE_CONNECT_API_KEY_BASE64; do
  if [[ -z "${!name:-}" ]]; then
    echo "Required App Store Connect setting $name is not configured." >&2
    exit 1
  fi
done
if [[ ! "$key_id" =~ ^[A-Za-z0-9]{8,20}$ ]]; then
  echo "APP_STORE_CONNECT_API_KEY_ID must contain only 8-20 ASCII alphanumeric characters." >&2
  exit 1
fi
if [[ ! "$issuer_id" =~ ^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$ ]]; then
  echo "APP_STORE_CONNECT_API_ISSUER_ID must be a valid UUID." >&2
  exit 1
fi

umask 077
key_dir_root="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
key_dir="$(mktemp -d "${key_dir_root%/}/appstoreconnect-private-keys.XXXXXX")"
cleanup() {
  rm -rf "$key_dir"
}
trap cleanup EXIT

key_file="$key_dir/AuthKey_${key_id}.p8"
printf '%s' "$key_base64" | base64 --decode > "$key_file"
chmod 600 "$key_file"
if [[ ! -s "$key_file" ]]; then
  echo "Decoded App Store Connect API key file is empty." >&2
  exit 1
fi

export API_PRIVATE_KEYS_DIR="$key_dir"
if [[ "$altool_bin" == "xcrun" ]]; then
  altool_cmd=(xcrun altool)
else
  altool_cmd=("$altool_bin")
fi

"${altool_cmd[@]}" --validate-app \
  --type macos \
  -f "$pkg_path" \
  --apiKey "$key_id" \
  --apiIssuer "$issuer_id"

if [[ "$mode" == "upload" ]]; then
  "${altool_cmd[@]}" --upload-app \
    --type macos \
    -f "$pkg_path" \
    --apiKey "$key_id" \
    --apiIssuer "$issuer_id"
fi
