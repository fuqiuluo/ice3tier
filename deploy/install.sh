#!/bin/sh
# One-line installer for ice3tier (node or controller) on Linux and macOS.
#
# Install node (default; a systemd service on Linux, a launchd daemon on macOS):
#   curl -fsSL https://raw.githubusercontent.com/fuqiuluo/ice3tier/main/deploy/install.sh | sh
#
# Install, join, and start node in one command:
#   curl -fsSL https://raw.githubusercontent.com/fuqiuluo/ice3tier/main/deploy/install.sh | sh -s -- --token <TOKEN> [--can-relay] [--can-exit]
#
# Install and start controller (+ i3tctl). The controller stores its data in a PostgreSQL database you provide;
# to get both with one command use deploy/docker/compose.yaml instead:
#   curl -fsSL https://raw.githubusercontent.com/fuqiuluo/ice3tier/main/deploy/install.sh | sh -s -- --controller --public-addr <HOST:PORT> --database-url <URL>
#
# Options:
#   --controller              Install i3t-controller + i3tctl instead of the node
#   --public-addr HOST:PORT   Controller public address (writes /etc/i3t/controller.env and starts service)
#   --database-url URL        Controller database, postgres://USER:PASSWORD@HOST/DBNAME (or set I3T_DATABASE_URL);
#                             written to /var/lib/i3t-controller/database.url
#   --token TOKEN             Enrollment token (or set I3T_TOKEN); joins and starts the node immediately
#   --can-relay               Declare relay capability during join
#   --can-exit                Declare exit capability during join
#   --no-polkit               Do not install the systemd-resolved polkit rule
#   --no-vnet                 Disable the virtual network adapter and drop its Linux capabilities
#   --version TAG             Install a specific release tag (e.g. v0.1.31) instead of latest
#   --release-base URL        Release base URL (or set I3T_RELEASE_BASE; must use https://; default: GitHub Releases)
#   --release-key PUBKEY      Additional/custom Ed25519 release signing public key (or set I3T_RELEASE_KEY)
#   --from DIR                Install binaries from a local directory instead of downloading
#   --uninstall               Stop and remove installed service, wrapper, and unit files
#   --purge                   With --uninstall, also delete /var/lib/i3t (or /var/lib/i3t-controller) and /etc/i3t
#   -h, --help                Show this help
set -eu

# Debian and some other distros omit sbin from a non-root user's PATH; append it so `command -v` finds useradd,
# groupadd, runuser, semanage, and ip before invoking them through sudo.
PATH="${PATH:+${PATH}:}/usr/local/sbin:/usr/sbin:/sbin"
export PATH

REPO="fuqiuluo/ice3tier"
RELEASE_BASE="${I3T_RELEASE_BASE:-https://github.com/${REPO}/releases}"
# Pinned release signing public key (must match PROJECT_KEYS in crates/i3t-update/src/trust.rs).
RELEASE_PUBLIC_KEY="kWB8NBoJtLGX7mZwXgMSZ1C8RkUDpkdOphusy_JhEk0"
RELEASE_KEY="${I3T_RELEASE_KEY:-}"
VERSION="${I3T_VERSION:-}"
TOKEN="${I3T_TOKEN:-}"
MODE="node"
PUBLIC_ADDR=""
DATABASE_URL="${I3T_DATABASE_URL:-}"
CAN_RELAY=0
CAN_EXIT=0
INSTALL_POLKIT=1
NO_VNET=0
FROM_DIR=""
UNINSTALL=0
PURGE=0
SUDO=""
# Scratch directory for downloads. Not called TMPDIR: that one is exported on macOS and read by mktemp and others.
WORK=""
MANIFEST_VERIFIED=0
MANIFEST_VERSION=""

STATE_DIR="/var/lib/i3t"
NODE_BIN_DIR="${STATE_DIR}/bin"
ROOT_BIN_DIR="/usr/local/libexec/i3t"
ROOT_BIN="${ROOT_BIN_DIR}/i3t"
LAUNCHD_LABEL="com.github.fuqiuluo.ice3tier"
LAUNCHD_PLIST="/Library/LaunchDaemons/${LAUNCHD_LABEL}.plist"
LAUNCHD_LOG="/var/log/i3t.log"
NEWSYSLOG_CONF="/etc/newsyslog.d/i3t.conf"

usage() {
    cat <<'EOF'
Usage: install.sh [OPTIONS]

Install the ice3tier node (default) as a systemd service on Linux or a launchd daemon on macOS,
or the controller as a systemd service on Linux.

Node options:
  --token TOKEN             Join the network and start the service (or set I3T_TOKEN)
  --can-relay               Pass --can-relay to `i3t join`
  --can-exit                Pass --can-exit to `i3t join`
  --no-polkit               Skip installing /etc/polkit-1/rules.d/50-i3t-resolved.rules
  --no-vnet                 Disable the virtual network adapter and drop service capabilities

Controller options:
  --controller              Install i3t-controller and i3tctl (systemd service on Linux)
  --public-addr HOST:PORT   Set I3T_PUBLIC_ADDR in /etc/i3t/controller.env and start the service
  --database-url URL        PostgreSQL database the controller stores its data in, e.g.
                            postgres://USER:PASSWORD@HOST/DBNAME (or set I3T_DATABASE_URL).
                            Written to /var/lib/i3t-controller/database.url, readable by the
                            service only. This script does not install PostgreSQL

Common options:
  --version TAG             Install a specific release tag (e.g. v0.1.31; default: latest)
  --release-base URL        Override release base URL (https:// required; or set I3T_RELEASE_BASE)
  --release-key PUBKEY      Trust an extra/custom Ed25519 release public key (or set I3T_RELEASE_KEY)
  --from DIR                Install binaries from a local directory (e.g. target/release)
  --uninstall               Remove the installed service, binaries, and polkit rule
  --purge                   With --uninstall, also delete state and config directories
  -h, --help                Show this help
EOF
}

log() {
    printf '==> %s\n' "$*"
}

warn() {
    printf 'warning: %s\n' "$*" >&2
}

die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

cleanup_work() {
    if [ -n "$WORK" ] && [ -d "$WORK" ]; then
        rm -rf "$WORK"
    fi
}

# 1 while this script has stopped a controller service that was up, and has not started it again yet.
CONTROLLER_STOPPED=0
# A root-owned copy of the node program that `i3t service install` runs from when the temporary directory is mounted
# noexec; removed on the way out.
SEED_STAGE=""

on_exit() {
    if [ "$CONTROLLER_STOPPED" -eq 1 ]; then
        CONTROLLER_STOPPED=0
        ${SUDO:-} systemctl start i3t-controller 2>/dev/null || true
    fi
    if [ -n "$SEED_STAGE" ]; then
        ${SUDO:-} rm -f "$SEED_STAGE" 2>/dev/null || true
        SEED_STAGE=""
    fi
    cleanup_work
}

parse_args() {
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --controller)
                MODE="controller"
                ;;
            --public-addr)
                [ "$#" -ge 2 ] || die "--public-addr requires an argument"
                PUBLIC_ADDR="$2"
                shift
                ;;
            --public-addr=*)
                PUBLIC_ADDR="${1#*=}"
                ;;
            --database-url)
                [ "$#" -ge 2 ] || die "--database-url requires an argument"
                DATABASE_URL="$2"
                shift
                ;;
            --database-url=*)
                DATABASE_URL="${1#*=}"
                ;;
            --token)
                [ "$#" -ge 2 ] || die "--token requires an argument"
                TOKEN="$2"
                shift
                ;;
            --token=*)
                TOKEN="${1#*=}"
                ;;
            --can-relay)
                CAN_RELAY=1
                ;;
            --can-exit)
                CAN_EXIT=1
                ;;
            --no-polkit)
                INSTALL_POLKIT=0
                ;;
            --no-vnet)
                NO_VNET=1
                ;;
            --version)
                [ "$#" -ge 2 ] || die "--version requires an argument"
                VERSION="$2"
                shift
                ;;
            --version=*)
                VERSION="${1#*=}"
                ;;
            --release-base)
                [ "$#" -ge 2 ] || die "--release-base requires an argument"
                RELEASE_BASE="$2"
                shift
                ;;
            --release-base=*)
                RELEASE_BASE="${1#*=}"
                ;;
            --release-key)
                [ "$#" -ge 2 ] || die "--release-key requires an argument"
                RELEASE_KEY="$2"
                shift
                ;;
            --release-key=*)
                RELEASE_KEY="${1#*=}"
                ;;
            --from)
                [ "$#" -ge 2 ] || die "--from requires a directory"
                FROM_DIR="$2"
                shift
                ;;
            --from=*)
                FROM_DIR="${1#*=}"
                ;;
            --uninstall)
                UNINSTALL=1
                ;;
            --purge)
                PURGE=1
                ;;
            -h | --help)
                usage
                exit 0
                ;;
            *)
                die "unknown option: $1 (try --help)"
                ;;
        esac
        shift
    done
    RELEASE_BASE="${RELEASE_BASE%/}"
    if [ -n "$VERSION" ]; then
        case "$VERSION" in
            v*) ;;
            *) VERSION="v$VERSION" ;;
        esac
        case "${VERSION#v}" in
            *[!0-9A-Za-z.-]* | *..* | .* | *. | *- | -* | "")
                die "invalid --version value: ${VERSION}"
                ;;
        esac
    fi
    if [ -n "$RELEASE_KEY" ]; then
        case "$RELEASE_KEY" in
            *[!0-9A-Za-z_-]*)
                die "invalid --release-key value (must be 43-character base64url)"
                ;;
        esac
        if [ "${#RELEASE_KEY}" -ne 43 ]; then
            die "invalid --release-key length (must be 43-character base64url)"
        fi
    fi
    if [ "$PURGE" -eq 1 ] && [ "$UNINSTALL" -ne 1 ]; then
        die "--purge can only be used with --uninstall"
    fi
}

detect_platform() {
    os_raw=$(uname -s)
    arch_raw=$(uname -m)
    case "$os_raw" in
        Linux) OS="linux" ;;
        Darwin) OS="macos" ;;
        *) die "unsupported OS: $os_raw (Linux and macOS are supported by this script)" ;;
    esac
    case "$arch_raw" in
        x86_64 | amd64) ARCH="x86_64" ;;
        aarch64 | arm64) ARCH="aarch64" ;;
        *) die "unsupported architecture: $arch_raw (supported: x86_64, aarch64)" ;;
    esac
    # A shell running under Rosetta reports x86_64 on Apple silicon: take the native program.
    if [ "$OS" = "macos" ] && [ "$ARCH" = "x86_64" ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = "1" ]; then
        ARCH="aarch64"
    fi
    PLATFORM="${OS}-${ARCH}"
}

detect_sudo() {
    if [ "$(id -u)" -eq 0 ]; then
        SUDO=""
    elif command -v sudo >/dev/null 2>&1; then
        SUDO="sudo"
        $SUDO true
    elif command -v doas >/dev/null 2>&1; then
        SUDO="doas"
        $SUDO true
    else
        die "root privileges are required (run as root, or install sudo/doas)"
    fi
}

has_systemd() {
    [ "$OS" = "linux" ] && [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1
}

validate_https_url() {
    case "$1" in
        https://?*) ;;
        *) die "release URL must use https:// (got: $1)" ;;
    esac
    case "$1" in
        *[[:space:]]*) die "release URL must not contain whitespace: $1" ;;
    esac
}

download() {
    _d_url="$1"
    _d_dest="$2"
    validate_https_url "$_d_url"
    if command -v curl >/dev/null 2>&1; then
        curl -fLsS --proto '=https' --proto-redir '=https' --tlsv1.2 \
            --connect-timeout 15 --max-time 300 --retry 3 -o "$_d_dest" "$_d_url"
    elif command -v wget >/dev/null 2>&1; then
        wget -q --https-only --secure-protocol=TLSv1_2 --timeout=30 --tries=3 -O "$_d_dest" "$_d_url"
    else
        die "neither curl nor wget is installed"
    fi
}

file_size() {
    wc -c < "$1" | tr -d ' \t\r\n'
}

file_sha256() {
    _h_path="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$_h_path" | awk '{print tolower($1)}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$_h_path" | awk '{print tolower($1)}'
    elif command -v openssl >/dev/null 2>&1; then
        openssl dgst -sha256 -r "$_h_path" | awk '{print tolower($1)}'
    elif command -v python3 >/dev/null 2>&1; then
        python3 -I - "$_h_path" <<'PY'
import hashlib, sys
h = hashlib.sha256()
with open(sys.argv[1], "rb") as fh:
    for chunk in iter(lambda: fh.read(65536), b""):
        h.update(chunk)
print(h.hexdigest())
PY
    else
        die "cannot compute SHA-256: install sha256sum, shasum, openssl, or python3"
    fi
}

# Verifies manifest.json against manifest.json.sig with one 43-char base64url Ed25519 public key.
# Returns 0 if valid, 1 if invalid signature, 2 if OpenSSL lacks Ed25519 -rawin support.
verify_sig_openssl() {
    _o_manifest="$1"
    _o_sig="$2"
    _o_pub="$3"
    command -v openssl >/dev/null 2>&1 || return 2
    _o_pub_pem="${WORK}/release.pub.pem"
    _o_sig_bin="${WORK}/manifest.sig.bin"
    _o_payload="${WORK}/manifest.payload"
    _o_pub_std=$(printf '%s' "$_o_pub" | tr -- '-_' '+/')
    printf -- '-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEA%s=\n-----END PUBLIC KEY-----\n' "$_o_pub_std" > "$_o_pub_pem"
    if ! openssl pkey -pubin -in "$_o_pub_pem" -noout >/dev/null 2>&1; then
        return 2
    fi
    if ! openssl pkeyutl -help 2>&1 | grep -q -- '-rawin'; then
        return 2
    fi
    _o_sig_clean=$(tr -d ' \t\r\n' < "$_o_sig")
    case "$_o_sig_clean" in
        *[!0-9A-Za-z_-]*) return 1 ;;
    esac
    [ "${#_o_sig_clean}" -eq 86 ] || return 1
    _o_sig_std=$(printf '%s' "$_o_sig_clean" | tr -- '-_' '+/')
    printf '%s==' "$_o_sig_std" | openssl base64 -d -A > "$_o_sig_bin" 2>/dev/null || return 1
    [ "$(file_size "$_o_sig_bin")" -eq 64 ] || return 1
    printf 'i3t-signature-v1\020release-manifest' > "$_o_payload"
    cat "$_o_manifest" >> "$_o_payload"
    openssl pkeyutl -verify -pubin -inkey "$_o_pub_pem" -rawin -in "$_o_payload" -sigfile "$_o_sig_bin" >/dev/null 2>&1
}

# Pure-stdlib Python 3 RFC 8032 Ed25519 verifier (fallback for macOS LibreSSL and systems without OpenSSL 1.1.1+).
verify_sig_python() {
    _p_manifest="$1"
    _p_sig="$2"
    _p_pub="$3"
    command -v python3 >/dev/null 2>&1 || return 2
    python3 -I - "$_p_manifest" "$_p_sig" "$_p_pub" <<'PY'
import base64, hashlib, sys

manifest_path, sig_path, pub_b64 = sys.argv[1:4]

def b64url_decode_exact(text, expected_len):
    if any(c not in "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_" for c in text):
        return None
    pad = "=" * ((4 - len(text) % 4) % 4)
    try:
        raw = base64.urlsafe_b64decode(text + pad)
    except Exception:
        return None
    return raw if len(raw) == expected_len else None

pub_bytes = b64url_decode_exact(pub_b64.strip(), 32)
try:
    with open(sig_path, "rb") as fh:
        sig_text = fh.read().decode("ascii").strip()
except UnicodeDecodeError:
    sys.exit(1)
sig_bytes = b64url_decode_exact(sig_text, 64)
if pub_bytes is None or sig_bytes is None:
    sys.exit(1)

with open(manifest_path, "rb") as fh:
    msg = b"i3t-signature-v1\x10release-manifest" + fh.read()

P = (1 << 255) - 19
L = (1 << 252) + 27742317777372353535851937790883648493
D = (-121665 * pow(121666, P - 2, P)) % P
D2 = (2 * D) % P
I = pow(2, (P - 1) // 4, P)
BY = (4 * pow(5, P - 2, P)) % P
BX = 15112221349535400772501151409588531511454012693041857206046113283949847762202
B = (BX, BY, 1, (BX * BY) % P)

def decode_point(buf):
    sign = buf[31] >> 7
    y_bytes = bytearray(buf)
    y_bytes[31] &= 0x7F
    y = int.from_bytes(y_bytes, "little")
    if y >= P:
        return None
    y2 = (y * y) % P
    u = (y2 - 1) % P
    v = (D * y2 + 1) % P
    v3 = pow(v, 3, P)
    v7 = (v3 * v3 % P) * v % P
    x = (u * v3 % P) * pow((u * v7) % P, (P - 5) // 8, P) % P
    vx2 = (v * x * x) % P
    if vx2 == (-u) % P:
        x = (x * I) % P
    elif vx2 != u:
        return None
    if x == 0 and sign == 1:
        return None
    if (x & 1) != sign:
        x = P - x
    return (x, y, 1, (x * y) % P)

def point_add(p1, p2):
    x1, y1, z1, t1 = p1
    x2, y2, z2, t2 = p2
    a = ((y1 - x1) * (y2 - x2)) % P
    b = ((y1 + x1) * (y2 + x2)) % P
    c = (t1 * D2 * t2) % P
    d = (z1 * 2 * z2) % P
    e = (b - a) % P
    f = (d - c) % P
    g = (d + c) % P
    h = (b + a) % P
    return ((e * f) % P, (g * h) % P, (f * g) % P, (e * h) % P)

def scalar_mult(pt, s):
    res = (0, 1, 1, 0)
    addend = pt
    while s > 0:
        if s & 1:
            res = point_add(res, addend)
        addend = point_add(addend, addend)
        s >>= 1
    return res

R_bytes = sig_bytes[:32]
S = int.from_bytes(sig_bytes[32:], "little")
if S >= L:
    sys.exit(1)
A = decode_point(pub_bytes)
R = decode_point(R_bytes)
if A is None or R is None:
    sys.exit(1)

k = int.from_bytes(hashlib.sha512(R_bytes + pub_bytes + msg).digest(), "little") % L
lhs = scalar_mult(B, S)
rhs = point_add(R, scalar_mult(A, k))
if (lhs[0] * rhs[2] - rhs[0] * lhs[2]) % P == 0 and (lhs[1] * rhs[2] - rhs[1] * lhs[2]) % P == 0:
    sys.exit(0)
sys.exit(1)
PY
}

verify_manifest_with_key() {
    _k_manifest="$1"
    _k_sig="$2"
    _k_pub="$3"
    _k_rc=0
    verify_sig_openssl "$_k_manifest" "$_k_sig" "$_k_pub" || _k_rc=$?
    if [ "$_k_rc" -eq 0 ]; then
        return 0
    fi
    if [ "$_k_rc" -eq 2 ]; then
        _k_rc=0
        verify_sig_python "$_k_manifest" "$_k_sig" "$_k_pub" || _k_rc=$?
        if [ "$_k_rc" -eq 0 ]; then
            return 0
        fi
        if [ "$_k_rc" -eq 2 ]; then
            die "cannot verify release manifest signature: install openssl (1.1.1+) or python3"
        fi
    fi
    return 1
}

verify_manifest_signature() {
    _v_manifest="$1"
    _v_sig="$2"
    if verify_manifest_with_key "$_v_manifest" "$_v_sig" "$RELEASE_PUBLIC_KEY"; then
        return 0
    fi
    if [ -n "$RELEASE_KEY" ] && verify_manifest_with_key "$_v_manifest" "$_v_sig" "$RELEASE_KEY"; then
        return 0
    fi
    die "release manifest signature verification failed"
}

manifest_url() {
    _m_file="$1"
    if [ -n "$VERSION" ]; then
        printf '%s/download/%s/%s\n' "$RELEASE_BASE" "$VERSION" "$_m_file"
    else
        printf '%s/latest/download/%s\n' "$RELEASE_BASE" "$_m_file"
    fi
}

# Reads version, size, and sha256 for an exact asset filename from an already signature-verified manifest.json.
manifest_lookup() {
    _l_manifest="$1"
    _l_asset="$2"
    _l_want_ver="${VERSION#v}"
    if command -v python3 >/dev/null 2>&1; then
        python3 -I - "$_l_manifest" "$_l_asset" "$_l_want_ver" <<'PY'
import json, re, sys

manifest_path, asset, want_ver = sys.argv[1:4]
with open(manifest_path, "r", encoding="utf-8") as fh:
    m = json.load(fh)
ver = m.get("version")
if not isinstance(ver, str) or not re.fullmatch(r"[0-9A-Za-z.-]+", ver) or ".." in ver:
    sys.exit("invalid version in manifest")
if want_ver and ver != want_ver:
    sys.exit(f"manifest version mismatch: expected {want_ver}, got {ver}")
found = None
for section in ("artifacts", "files"):
    table = m.get(section)
    if not isinstance(table, dict):
        continue
    for entry in table.values():
        if isinstance(entry, dict) and entry.get("file") == asset:
            found = entry
            break
    if found is not None:
        break
if found is None:
    sys.exit(f"asset {asset} is not covered by the signed manifest")
size = found.get("size")
sha = found.get("sha256")
if not isinstance(size, int) or isinstance(size, bool) or size <= 0:
    sys.exit(f"invalid size for {asset} in manifest")
if not isinstance(sha, str) or not re.fullmatch(r"[0-9a-fA-F]{64}", sha):
    sys.exit(f"invalid sha256 for {asset} in manifest")
print(f"{ver} {size} {sha.lower()}")
PY
    elif command -v jq >/dev/null 2>&1; then
        _l_out=$(jq -r --arg asset "$_l_asset" --arg want "$_l_want_ver" '
            (.version // "") as $ver |
            if ($ver | test("^[0-9A-Za-z.-]+$") | not) or ($ver | contains("..")) then error("invalid version in manifest")
            elif ($want != "" and $ver != $want) then error("manifest version mismatch")
            else
                ([(.artifacts // {} | .[]), (.files // {} | .[])] | map(select(.file == $asset)) | .[0]) as $a |
                if $a == null then error("asset not covered by manifest")
                elif (($a.size | type) != "number" or $a.size <= 0) then error("invalid size in manifest")
                elif (($a.sha256 | type) != "string" or ($a.sha256 | test("^[0-9a-fA-F]{64}$") | not)) then error("invalid sha256 in manifest")
                else "\($ver) \($a.size) \($a.sha256 | ascii_downcase)"
                end
            end
        ' "$_l_manifest") || die "failed to parse asset ${_l_asset} from manifest"
        printf '%s\n' "$_l_out"
    else
        awk -v asset="$_l_asset" -v want="$_l_want_ver" '
            /"version"[[:space:]]*:/ && ver == "" {
                v = $0; sub(/.*"version"[[:space:]]*:[[:space:]]*"/, "", v); sub(/".*/, "", v); ver = v
            }
            /"file"[[:space:]]*:/ {
                f = $0; sub(/.*"file"[[:space:]]*:[[:space:]]*"/, "", f); sub(/".*/, "", f)
                in_target = (f == asset)
                if (in_target) { size = ""; sha = "" }
            }
            in_target && /"size"[[:space:]]*:/ {
                s = $0; sub(/.*"size"[[:space:]]*:[[:space:]]*/, "", s); sub(/[^0-9].*/, "", s); size = s
            }
            in_target && /"sha256"[[:space:]]*:/ {
                h = $0; sub(/.*"sha256"[[:space:]]*:[[:space:]]*"/, "", h); sub(/".*/, "", h); sha = tolower(h)
                in_target = 0
            }
            END {
                if (ver == "" || (want != "" && ver != want)) exit 1
                if (size == "" || size + 0 <= 0 || length(sha) != 64) exit 1
                printf "%s %s %s\n", ver, size, sha
            }
        ' "$_l_manifest" || die "asset ${_l_asset} not found or invalid in signed manifest"
    fi
}

ensure_verified_manifest() {
    if [ "$MANIFEST_VERIFIED" -eq 1 ]; then
        return 0
    fi
    validate_https_url "$RELEASE_BASE"
    _m_path="${WORK}/manifest.json"
    _s_path="${WORK}/manifest.json.sig"
    _m_url=$(manifest_url "manifest.json")
    _s_url=$(manifest_url "manifest.json.sig")
    log "Downloading and verifying release manifest"
    download "$_m_url" "$_m_path" || die "failed to download ${_m_url}"
    download "$_s_url" "$_s_path" || die "failed to download ${_s_url}"
    _m_len=$(file_size "$_m_path")
    _s_len=$(file_size "$_s_path")
    if [ "$_m_len" -le 0 ] || [ "$_m_len" -gt 1048576 ]; then
        die "release manifest has unexpected size (${_m_len} bytes)"
    fi
    if [ "$_s_len" -le 0 ] || [ "$_s_len" -gt 4096 ]; then
        die "release manifest signature has unexpected size (${_s_len} bytes)"
    fi
    verify_manifest_signature "$_m_path" "$_s_path"
    MANIFEST_VERIFIED=1
}

fetch_binary() {
    name="$1"
    dest="$2"
    asset="${name}-${PLATFORM}"
    if [ -n "$FROM_DIR" ]; then
        if [ -f "${FROM_DIR}/${name}" ]; then
            cp "${FROM_DIR}/${name}" "$dest"
        elif [ -f "${FROM_DIR}/${asset}" ]; then
            cp "${FROM_DIR}/${asset}" "$dest"
        else
            die "binary not found in ${FROM_DIR} (looked for ${name} and ${asset})"
        fi
    else
        ensure_verified_manifest
        _f_meta=$(manifest_lookup "${WORK}/manifest.json" "$asset") || die "failed to resolve ${asset} in signed manifest"
        IFS=' ' read -r MANIFEST_VERSION _f_exp_size _f_exp_sha <<EOF
${_f_meta}
EOF
        url="${RELEASE_BASE}/download/v${MANIFEST_VERSION}/${asset}"
        log "Downloading ${asset} (v${MANIFEST_VERSION})"
        download "$url" "$dest" || die "failed to download ${url}"
        _f_act_size=$(file_size "$dest")
        if [ "$_f_act_size" -ne "$_f_exp_size" ]; then
            rm -f "$dest"
            die "size mismatch for ${asset}: expected ${_f_exp_size} bytes, got ${_f_act_size}"
        fi
        _f_act_sha=$(file_sha256 "$dest")
        if [ "$_f_act_sha" != "$_f_exp_sha" ]; then
            rm -f "$dest"
            die "SHA-256 mismatch for ${asset}: expected ${_f_exp_sha}, got ${_f_act_sha}"
        fi
        log "Verified ${asset} (SHA-256 matches signed manifest)"
    fi
    chmod 0755 "$dest"
}

# Atomically install an executable without triggering ETXTBSY on a running binary.
install_binary_atomic() {
    src="$1"
    dest="$2"
    owner="$3"
    group="$4"
    dir=$(dirname "$dest")
    base=$(basename "$dest")
    if $SUDO test -L "$dir" || $SUDO test -L "$dest"; then
        die "refusing to install through symbolic link: ${dest}"
    fi
    stage=$($SUDO mktemp "${dir}/.${base}.install.XXXXXX")
    if ! $SUDO install -o "$owner" -g "$group" -m 0755 "$src" "$stage" || ! $SUDO mv -f "$stage" "$dest"; then
        $SUDO rm -f "$stage" 2>/dev/null || true
        die "failed to install ${dest}"
    fi
}

# Runs `/bin/sh -c SCRIPT sh ARGS...` as user `$1` (`sh_as_user USER SCRIPT ARGS...`), standard input passed through.
# For what is done in a directory that user owns: root must not do it there itself, because whoever runs as that user
# can put a link in the place of a file, and root would follow it to anywhere.
#
# In a session of its own, without the admin's terminal as its controlling terminal: whoever runs as that user can
# attach to its own processes, and from one in the admin's session push commands into the admin's shell (TIOCSTI).
sh_as_user() {
    _su_user="$1"
    _su_script="$2"
    shift 2
    if command -v runuser >/dev/null 2>&1; then
        set -- runuser -u "$_su_user" -- /bin/sh -c "$_su_script" sh "$@"
    elif command -v sudo >/dev/null 2>&1; then
        set -- sudo -u "$_su_user" -- /bin/sh -c "$_su_script" sh "$@"
    else
        set -- su -s /bin/sh -c "$_su_script" -- "$_su_user" sh "$@"
    fi
    # `setsid -w` is in util-linux 2.26 and later: asked once. Without it (CentOS 7, say) the processes stay in this
    # session, as they always did there.
    if [ -z "${SETSID_WAIT:-}" ]; then
        if setsid -w true >/dev/null 2>&1; then
            SETSID_WAIT=1
        else
            SETSID_WAIT=0
        fi
    fi
    if [ "$SETSID_WAIT" -eq 1 ]; then
        $SUDO setsid -w "$@"
    else
        $SUDO "$@"
    fi
}

nologin_shell() {
    for s in /usr/sbin/nologin /sbin/nologin /bin/false; do
        if [ -x "$s" ]; then
            printf '%s\n' "$s"
            return
        fi
    done
    printf '%s\n' /bin/false
}

ensure_system_user() {
    user="$1"
    home="$2"
    shell=$(nologin_shell)
    if ! getent group "$user" >/dev/null 2>&1; then
        if command -v groupadd >/dev/null 2>&1; then
            $SUDO groupadd --system "$user"
        elif command -v addgroup >/dev/null 2>&1; then
            $SUDO addgroup --system "$user"
        fi
    fi
    if ! id "$user" >/dev/null 2>&1; then
        if command -v useradd >/dev/null 2>&1; then
            $SUDO useradd --system --no-create-home --home-dir "$home" --shell "$shell" -g "$user" "$user"
        elif command -v adduser >/dev/null 2>&1; then
            $SUDO adduser --system --no-create-home --home "$home" --shell "$shell" --ingroup "$user" "$user"
        else
            die "cannot create system user ${user}: neither useradd nor adduser found"
        fi
    fi
}

write_controller_service() {
    cat <<'EOF' > "$1"
[Unit]
Description=ice3tier controller
Documentation=https://github.com/fuqiuluo/ice3tier
# 数据库在本机时等它先起来；不在本机、或者叫别的名字时这一项没有作用，连不上会隔两秒再试。
After=network-online.target postgresql.service
Wants=network-online.target

[Service]
# 数据目录默认和 StateDirectory= 一致，由 ProtectSystem=strict 放行写入；若改用别的目录，需另加 ReadWritePaths=。
# 里面是 controller 的密钥、更新包的缓存，和 database.url：数据库的连接串（有密码，只有这个服务的用户可读）。
Environment=I3T_DATA_DIR=/var/lib/i3t-controller
# 对外地址和额外选项写在 /etc/i3t/controller.env 里，比如：
#   I3T_PUBLIC_ADDR=ctl.example.com:20331
#   I3T_CONTROLLER_ARGS=--listen 0.0.0.0:20331
# 也兼容直接把 --data-dir / --public-addr 写在 I3T_CONTROLLER_ARGS 里。别的选项见 i3t-controller --help。
EnvironmentFile=/etc/i3t/controller.env
ExecStart=/usr/local/bin/i3t-controller $I3T_CONTROLLER_ARGS
User=i3t-controller
Group=i3t-controller
StateDirectory=i3t-controller
StateDirectoryMode=0700
Restart=always
RestartSec=2
LimitNOFILE=1048576

CapabilityBoundingSet=
NoNewPrivileges=yes
PrivateDevices=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
RestrictNamespaces=yes
RestrictSUIDSGID=yes
LockPersonality=yes

[Install]
WantedBy=multi-user.target
EOF
}

# Linux without systemd: the program in /usr/local/bin, run by hand as root. The state directory is created here so
# that `sudo i3t join` and `sudo i3t run` agree on it whatever HOME sudo passes on.
install_node_plain() {
    log "Installing i3t to /usr/local/bin/i3t (systemd not detected)"
    $SUDO install -d -m 0755 /usr/local/bin
    install_binary_atomic "${WORK}/i3t" /usr/local/bin/i3t 0 0
    $SUDO install -d -m 0700 "$STATE_DIR"
    # Nothing runs the node program here, so there is nobody to ask: leave the first configuration and the token
    # where the program finds them when it starts.
    if [ "$NO_VNET" -eq 1 ]; then
        if $SUDO test -e "${STATE_DIR}/config.toml"; then
            warn "${STATE_DIR}/config.toml exists; once the node runs, switch the adapter off with: sudo i3t set network off"
        else
            printf '[network]\nenabled = false\n' | $SUDO tee "${STATE_DIR}/config.toml" >/dev/null
        fi
    fi
    run_args="run"
    if [ -n "$TOKEN" ]; then
        printf '%s\n' "$TOKEN" | $SUDO sh -c 'umask 077 && cat > "$1"' sh "${STATE_DIR}/join-token"
        run_args="run --join-token-file ${STATE_DIR}/join-token"
    fi
    log "Installed /usr/local/bin/i3t (state in ${STATE_DIR})"
    printf '\nNext steps:\n'
    printf '  sudo i3t %s   # keep it running with your init system\n' "$run_args"
    [ -z "$TOKEN" ] && printf '  echo <enrollment-token> | sudo i3t join   # once it runs\n'
}

launchd_wait_stopped() {
    # bootout returns while the node is still shutting down (it removes its adapter first): wait for both the process
    # and the launchd job record to clear before bootstrapping again or deleting its program, as `systemctl disable
    # --now` does on Linux.
    i=0
    while pgrep -f "${NODE_BIN_DIR}/i3t run" >/dev/null 2>&1 ||
        $SUDO launchctl print "system/${LAUNCHD_LABEL}" >/dev/null 2>&1; do
        i=$((i + 1))
        if [ "$i" -gt 30 ]; then
            warn "the node is still running 30 s after it was told to stop"
            break
        fi
        sleep 1
    done
}

# The account that runs this installer: it may use the node without sudo (an operator of the local interface). Root
# itself needs no listing; under sudo it is the account that called sudo.
installing_user() {
    if [ "$(id -u)" -ne 0 ]; then
        id -un
    elif [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != "root" ]; then
        printf '%s\n' "$SUDO_USER"
    elif [ -n "${DOAS_USER:-}" ] && [ "$DOAS_USER" != "root" ]; then
        printf '%s\n' "$DOAS_USER"
    fi
}

# The program installs itself: `i3t service install` creates the service account and the state directory, places the
# self-updating copy and the root-owned one, writes the service definition, starts the service and waits for it, then
# asks the running node to allow the installing account, switch the adapter off or join. A newer program that the node
# updated to by itself is kept.
install_node() {
    fetch_binary "i3t" "${WORK}/i3t"
    if [ "$OS" = "linux" ] && ! has_systemd; then
        install_node_plain
        return
    fi
    # The program installs itself, so it has to run. The copy in the temporary directory cannot when that directory
    # is mounted noexec (hardened hosts): then a root-owned copy next to where the command-line one goes is run.
    seed="${WORK}/i3t"
    if ! "$seed" --version >/dev/null 2>&1; then
        if $SUDO test -L "$ROOT_BIN_DIR"; then
            die "refusing to install through symbolic link: ${ROOT_BIN_DIR}"
        fi
        $SUDO install -d -m 0755 "$ROOT_BIN_DIR"
        SEED_STAGE=$($SUDO mktemp "${ROOT_BIN_DIR}/.i3t.seed.XXXXXX") || die "failed to stage the program in ${ROOT_BIN_DIR}"
        $SUDO install -o 0 -g 0 -m 0755 "$seed" "$SEED_STAGE" || die "failed to stage the program in ${ROOT_BIN_DIR}"
        seed="$SEED_STAGE"
    fi
    set -- service install
    operator=$(installing_user)
    if [ -n "$operator" ]; then
        set -- "$@" --operator "$operator"
    fi
    [ "$NO_VNET" -eq 1 ] && set -- "$@" --no-vnet
    [ "$INSTALL_POLKIT" -eq 0 ] && set -- "$@" --no-polkit
    if [ -n "$TOKEN" ]; then
        (umask 077 && printf '%s\n' "$TOKEN" > "${WORK}/join-token")
        set -- "$@" --join-token-file "${WORK}/join-token"
        [ "$CAN_RELAY" -eq 1 ] && set -- "$@" --can-relay
        [ "$CAN_EXIT" -eq 1 ] && set -- "$@" --can-exit
    fi
    _n_status=0
    $SUDO "$seed" "$@" || _n_status=$?
    if [ -n "$SEED_STAGE" ]; then
        $SUDO rm -f "$SEED_STAGE"
        SEED_STAGE=""
    fi
    return "$_n_status"
}

# The controller's log for one start of the service: by invocation ID when systemd gives one, falling back to a UTC
# timestamp so a caller's TZ cannot drift from the system journal's timezone.
controller_log() {
    if [ -n "$1" ]; then
        $SUDO journalctl _SYSTEMD_INVOCATION_ID="$1" --no-pager -o cat 2>/dev/null || true
    else
        $SUDO journalctl -u i3t-controller --since "$2" --no-pager -o cat 2>/dev/null || true
    fi
}

# Says that the controller is up. `$1` is what this start printed: with the one-time admin token in it (a line
# indented by four spaces), it is shown.
report_controller_up() {
    if printf '%s\n' "$1" | grep -q '^    [^ ]'; then
        log "First start output (contains the one-time admin token):"
        printf '%s\n' "$1"
    else
        log "i3t-controller is running"
    fi
}

# Whether the controller's log level was set by hand in /etc/i3t/controller.env. With I3T_LOG=warn, say, the line
# that says it is up is not logged. Nor is it with an empty value: that is a filter that lets nothing through.
controller_log_level_is_set() {
    $SUDO test -f /etc/i3t/controller.env \
        && $SUDO grep -q '^[[:space:]]*I3T_LOG=' /etc/i3t/controller.env
}

# Whether the service is still running the start with invocation ID `$1` (systemd starts it again when it exits).
# Without an ID to compare with, a start that systemd made since cannot be told from this one: that is not taken to be
# the same start.
controller_still_in_start() {
    [ -n "$1" ] \
        && [ "$($SUDO systemctl show -p ActiveState --value i3t-controller 2>/dev/null || true)" = active ] \
        && [ "$($SUDO systemctl show -p InvocationID --value i3t-controller 2>/dev/null || true)" = "$1" ]
}

# Restarts the controller service and watches this start in its log, for up to 30 seconds. A controller that does not
# come up in that time ends the script with an error.
#
# Whether to show the one-time admin token is read off what the controller actually printed, not guessed from files:
# it prints one whenever it starts on a database that has no controller yet. That is a new install, but also an
# install that kept its data in a file and now gets its database, or a retry after the database could not be
# reached the first time.
restart_controller() {
    # From here on this function looks after the service: nothing to make up for on the way out.
    CONTROLLER_STOPPED=0
    since=$(date -u '+%Y-%m-%d %H:%M:%S UTC')
    # A service that kept failing (no database to reach) may have run into systemd's start limit: start counting anew.
    $SUDO systemctl reset-failed i3t-controller 2>/dev/null || true
    $SUDO systemctl restart i3t-controller
    invocation=$($SUDO systemctl show -p InvocationID --value i3t-controller 2>/dev/null || true)
    # With the log level set by hand the controller may never say that it is up. A controller that cannot start says
    # so whatever the level, and gives up on a database it cannot reach after 10 seconds: one that is still in the
    # same start after 15 is taken to be up.
    patience=30
    quiet=0
    if controller_log_level_is_set; then
        patience=15
        quiet=1
    fi
    out=""
    failed=0
    i=0
    while [ "$i" -lt "$patience" ]; do
        out=$(controller_log "$invocation" "$since")
        # It is up (the log is not translated). The token, when there is one, was printed just before this line, on
        # the other stream: read once more so that it cannot be missed.
        if printf '%s\n' "$out" | grep -q 'controller 已启动'; then
            sleep 1
            report_controller_up "$(controller_log "$invocation" "$since")"
            return
        fi
        # It gave up with an error, or systemd did.
        if printf '%s\n' "$out" | grep -q '^i3t-controller: ' || $SUDO systemctl is-failed -q i3t-controller 2>/dev/null; then
            failed=1
            break
        fi
        sleep 1
        i=$((i + 1))
    done
    if [ "$failed" -eq 0 ] && [ "$quiet" -eq 1 ] && controller_still_in_start "$invocation"; then
        out=$(controller_log "$invocation" "$since")
        if printf '%s\n' "$out" | grep -q '^    [^ ]'; then
            report_controller_up "$out"
        else
            # Not "is running": with this log level the script cannot see it come up, only that it has not given up.
            log "i3t-controller has been running for ${patience} seconds (its log level, I3T_LOG, hides the line that says it is up)"
        fi
        return
    fi
    # What this start printed. The admin token is printed before the controller binds its ports, so a start that fails
    # after that (the port is taken, say) has shown it here.
    if [ -n "$out" ]; then
        printf '%s\n' "$out" >&2
    fi
    # The install did not do what it was asked to: the exit status says so too, for whoever runs this script from
    # automation. The service is left as it is, enabled and started again by systemd: a run with the cause fixed (another
    # --database-url, say) stops it before it changes anything.
    if [ "$failed" -eq 1 ]; then
        die "i3t-controller did not come up; check: sudo journalctl -u i3t-controller --no-pager"
    fi
    die "i3t-controller did not come up within ${patience} seconds; check: sudo journalctl -u i3t-controller --no-pager"
}

# Whether /etc/i3t/controller.env says which database to use (someone put it there by hand: this script never does).
# A setting there wins over database.url, because the service gets it in its environment. An empty value, quoted or
# not, says nothing: the controller takes it the same way.
controller_env_sets_database() {
    $SUDO test -f /etc/i3t/controller.env \
        && $SUDO grep -q -e "^[[:space:]]*I3T_DATABASE_URL=[\"']\{0,1\}[^\"'[:space:]]" \
            -e '^[[:space:]]*I3T_CONTROLLER_ARGS=.*--database-url' /etc/i3t/controller.env
}

# Whether the installed controller already knows which database to use: the file this script writes (with more in it
# than blanks and line ends, which is all the controller ignores), or a setting in /etc/i3t/controller.env.
#
# The file is read as whoever owns the data directory: the service user once it has been set up (it is the service's
# StateDirectory=), root when root put the file there before the first install. Whoever owns the directory decides
# what is in it, so reading as them gives them nothing. Reading as root could, in a directory the service user owns:
# in the place of the file may be a link to a file only root should read, or to a device that does something when
# root opens it. A pipe there would keep the read waiting forever: `-D skip` opens without waiting and skips it, so
# there is no moment to swap one in after a check.
controller_has_database() {
    _hd_owner=$($SUDO stat -L -c %U /var/lib/i3t-controller 2>/dev/null || true)
    # shellcheck disable=SC2016
    if [ -n "$_hd_owner" ] && id "$_hd_owner" >/dev/null 2>&1 \
        && sh_as_user "$_hd_owner" 'grep -D skip -q "[^[:space:]]" "$1"' /var/lib/i3t-controller/database.url 2>/dev/null; then
        return 0
    fi
    controller_env_sets_database
}

# Whether the service is up or is meant to be: running, starting, waiting for systemd to start it again, or given up
# on after failing (it could not reach its database, say). Stopped by hand or never started, it is left alone.
controller_meant_to_run() {
    case "$($SUDO systemctl show -p ActiveState --value i3t-controller 2>/dev/null || true)" in
        active | activating | reloading | failed) return 0 ;;
        *) return 1 ;;
    esac
}

# Whether a controller has been installed and started here before, running or not.
controller_was_installed() {
    $SUDO test -f /var/lib/i3t-controller/controller.key \
        || $SUDO test -f /var/lib/i3t-controller/controller.db \
        || $SUDO systemctl is-enabled -q i3t-controller 2>/dev/null
}

# Whether the controller program about to be installed takes a database. Releases up to 0.1.34 keep their data in a
# file and take none, and this script may be newer than the program it is given (`--from DIR`), so the program is
# asked. The copy in the temporary directory cannot be run when that directory is mounted noexec: then the one it
# was copied from is asked. A downloaded program that cannot be asked is taken to need one: every release this
# script can download (its signed manifest has to cover the controller) does.
controller_needs_database() {
    chmod 0755 "${WORK}/i3t-controller"
    set -- "${WORK}/i3t-controller"
    if [ -n "$FROM_DIR" ]; then
        set -- "$@" "${FROM_DIR}/i3t-controller" "${FROM_DIR}/i3t-controller-${PLATFORM}"
    fi
    for _n_program in "$@"; do
        if _n_help=$("$_n_program" --help 2>/dev/null); then
            printf '%s\n' "$_n_help" | grep -q -- '--database-url'
            return
        fi
    done
    return 0
}

# Where database.url is to be written. The data directory is in /var/lib, which only root can change: a link or a file
# in its place was put there by root, and is refused as the node's state directory is. database.url is in the service
# user's own directory: a link there may have been put by whoever runs as that user, to have the file written somewhere
# else. The file is written as that user (see write_controller_database_url), which is safe whatever is found there by
# then; what is checked here is refused before anything is installed or stopped, as a sign that someone else was there.
check_controller_data_dir() {
    if $SUDO test -L /var/lib/i3t-controller; then
        die "refusing to use symbolic link as the controller's data directory: /var/lib/i3t-controller"
    fi
    if $SUDO test -e /var/lib/i3t-controller && ! $SUDO test -d /var/lib/i3t-controller; then
        die "the controller's data path exists and is not a directory: /var/lib/i3t-controller"
    fi
    if $SUDO test -L /var/lib/i3t-controller/database.url; then
        die "refusing to write through symbolic link: /var/lib/i3t-controller/database.url (the service user i3t-controller can change that directory: find out who put the link there, remove it and run this again)"
    fi
    if $SUDO test -e /var/lib/i3t-controller/database.url && ! $SUDO test -f /var/lib/i3t-controller/database.url; then
        die "/var/lib/i3t-controller/database.url exists and is not a regular file"
    fi
}

# Writes the connection string, given on standard input, to /var/lib/i3t-controller/database.url as the service user:
# root writes nothing in that directory. Into a new file next to it first (mktemp makes it readable by its owner only),
# which then takes the place of whatever has that name: `mv -T` replaces a link instead of following it, and fails on
# a directory instead of moving the file into it. The string holds the database password: it is not put on a command
# line, where every user could read it. New files left behind by an interrupted run are removed first.
write_controller_database_url() {
    # shellcheck disable=SC2016
    sh_as_user i3t-controller 'rm -f "$1"/.database.url.??????
        stage=$(mktemp "$1/.database.url.XXXXXX") || exit 1
        if cat > "$stage" && mv -fT "$stage" "$1/database.url"; then exit 0; fi
        rm -f "$stage"
        exit 1' /var/lib/i3t-controller
}

install_controller() {
    case "$DATABASE_URL" in
        *"
"*) die "invalid --database-url value (it must be a single line)" ;;
    esac

    # One place says which database: when /etc/i3t/controller.env does, a new database.url would be ignored by the
    # service and used by `--reset-admin-token`, which would then be working on another database.
    if [ -n "$DATABASE_URL" ] && controller_env_sets_database; then
        die "/etc/i3t/controller.env already says which database to use (I3T_DATABASE_URL, or --database-url in I3T_CONTROLLER_ARGS), and the service follows that file. Change it there, or remove it from that file and run this again."
    fi
    if [ -n "$DATABASE_URL" ] && has_systemd; then
        check_controller_data_dir
    fi

    fetch_binary "i3t-controller" "${WORK}/i3t-controller"
    fetch_binary "i3tctl" "${WORK}/i3tctl"

    needs_database=1
    if ! controller_needs_database; then
        needs_database=0
    fi

    # Stop before installing anything when this would leave a controller that cannot start: one that is about to be
    # started, is running, or was set up here before, and has no database to go to.
    if [ "$needs_database" -eq 1 ] && has_systemd && [ -z "$DATABASE_URL" ] && ! controller_has_database; then
        if [ -n "$PUBLIC_ADDR" ] || controller_meant_to_run || controller_was_installed; then
            die "the controller stores its data in PostgreSQL: pass --database-url postgres://USER:PASSWORD@HOST/DBNAME (or set I3T_DATABASE_URL). This script does not install PostgreSQL; deploy/docker/compose.yaml starts the controller together with one. Data of an older install (/var/lib/i3t-controller/controller.db) is not carried over."
        fi
    fi
    if [ "$needs_database" -eq 0 ] && [ -n "$DATABASE_URL" ]; then
        warn "this release of the controller keeps its data in a file and does not use PostgreSQL; the connection string is saved for the release that does"
    fi

    # Whether the service is started at the end. Found out now, and the service stopped now, before anything it
    # starts from is changed: systemd starts a failing service again every two seconds, and one that comes up on its
    # own in the middle prints the one-time admin token in a start this script is not watching.
    start_at_end=0
    if has_systemd; then
        if controller_meant_to_run; then
            start_at_end=1
            # Should a later step fail, the service is started again on the way out (see on_exit): a failed upgrade
            # must not leave a controller down that was up before.
            CONTROLLER_STOPPED=1
        elif [ -n "$PUBLIC_ADDR" ]; then
            start_at_end=1
        fi
        if [ "$start_at_end" -eq 1 ]; then
            $SUDO systemctl stop i3t-controller 2>/dev/null || true
        fi
    fi

    $SUDO install -d -m 0755 /usr/local/bin
    log "Installing i3t-controller and i3tctl to /usr/local/bin"
    install_binary_atomic "${WORK}/i3t-controller" /usr/local/bin/i3t-controller 0 0
    install_binary_atomic "${WORK}/i3tctl" /usr/local/bin/i3tctl 0 0

    if ! has_systemd; then
        log "Installed /usr/local/bin/i3t-controller and /usr/local/bin/i3tctl (systemd not detected)"
        printf '\nNext steps:\n'
        if [ "$needs_database" -eq 1 ]; then
            printf '  export I3T_DATABASE_URL=postgres://USER:PASSWORD@HOST/DBNAME\n'
        fi
        printf '  i3t-controller --data-dir /var/lib/i3t-controller --public-addr <public-address>:20331\n'
        return
    fi

    log "Setting up system user i3t-controller and systemd service"
    ensure_system_user "i3t-controller" "/var/lib/i3t-controller"
    write_controller_service "${WORK}/i3t-controller.service"
    $SUDO install -D -m 0644 "${WORK}/i3t-controller.service" /etc/systemd/system/i3t-controller.service

    if [ -n "$DATABASE_URL" ]; then
        # The connection string holds the database password: it goes into the data directory, readable by the service
        # user only, where the controller looks for it when it is not given on the command line.
        log "Writing the database connection string to /var/lib/i3t-controller/database.url"
        $SUDO install -d -o i3t-controller -g i3t-controller -m 0700 /var/lib/i3t-controller
        printf '%s\n' "$DATABASE_URL" | write_controller_database_url \
            || die "failed to write /var/lib/i3t-controller/database.url"
    fi

    # /etc/i3t/controller.env is root's and readable by root only (systemd reads it as root): what is put there by
    # hand may be a secret, a connection string for one.
    if [ -n "$PUBLIC_ADDR" ]; then
        if $SUDO test -f /etc/i3t/controller.env; then
            {
                printf 'I3T_PUBLIC_ADDR=%s\n' "$PUBLIC_ADDR"
                $SUDO grep -v '^[[:space:]]*I3T_PUBLIC_ADDR=' /etc/i3t/controller.env || true
            } > "${WORK}/controller.env"
        else
            cat <<EOF > "${WORK}/controller.env"
I3T_PUBLIC_ADDR=${PUBLIC_ADDR}
# Optional extra flags, see \`i3t-controller --help\`:
# I3T_CONTROLLER_ARGS=--listen 0.0.0.0:20331
EOF
        fi
        $SUDO install -D -o 0 -g 0 -m 0600 "${WORK}/controller.env" /etc/i3t/controller.env
    elif ! $SUDO test -f /etc/i3t/controller.env; then
        cat <<'EOF' > "${WORK}/controller.env"
# Set the public address reachable by all nodes before starting i3t-controller:
# I3T_PUBLIC_ADDR=ctl.example.com:20331
# I3T_CONTROLLER_ARGS=--listen 0.0.0.0:20331
EOF
        $SUDO install -D -o 0 -g 0 -m 0600 "${WORK}/controller.env" /etc/i3t/controller.env
    else
        $SUDO chown 0:0 /etc/i3t/controller.env
        $SUDO chmod 0600 /etc/i3t/controller.env
    fi

    $SUDO systemctl daemon-reload

    if [ -n "$PUBLIC_ADDR" ]; then
        log "Enabling and starting i3t-controller.service"
        $SUDO systemctl enable i3t-controller >/dev/null
        restart_controller
    elif [ "$start_at_end" -eq 1 ]; then
        log "Restarting i3t-controller.service"
        restart_controller
    else
        log "Installation complete!"
        printf '\nNext steps:\n'
        printf '  Edit /etc/i3t/controller.env (as root) and set I3T_PUBLIC_ADDR=<public-address>:20331\n'
        if [ "$needs_database" -eq 1 ] && ! controller_has_database; then
            printf '  Run this script again with --controller --database-url postgres://USER:PASSWORD@HOST/DBNAME\n'
        fi
        printf '  sudo systemctl enable --now i3t-controller\n'
        printf '  sudo journalctl -u i3t-controller -n 30 --no-pager   # get the initial admin token\n'
    fi
}

EXIT_LOCKED="Company exit protection is still active. Run i3t set exit-node off successfully before uninstalling."

# Whether the company exit protection (or its unfinished removal) is still on. Only the service can release it, with the
# state it keeps, so neither may go then, even during legacy fallback cleanup.
exit_locked() {
    marker="$STATE_DIR/internet.active"
    if $SUDO test -L "$marker" || $SUDO test -e "$marker"; then
        if $SUDO test -L "$marker" || ! $SUDO test -f "$marker" || ! printf server | $SUDO cmp -s - "$marker"; then
            return 0
        fi
    fi
    return 1
}

require_exit_unlocked() {
    if exit_locked; then
        die "$EXIT_LOCKED"
    fi
}

uninstall_node() {
    require_exit_unlocked
    # The program removes what `i3t service install` put there: the service and its definition, the programs, what a
    # killed node left behind (firewall rules, the hosts block), and with --purge the state directory. The steps below
    # are for an install whose program is gone, or too old to know `i3t service`.
    if $SUDO test -f "$ROOT_BIN" && ! $SUDO test -L "$ROOT_BIN" && ! $SUDO test -L "$ROOT_BIN_DIR"; then
        set -- service uninstall
        [ "$PURGE" -eq 1 ] && set -- "$@" --purge
        if $SUDO "$ROOT_BIN" "$@"; then
            return
        fi
        require_exit_unlocked
        warn "i3t service uninstall did not finish; removing the rest by hand"
    fi
    if [ "$OS" = "macos" ]; then
        log "Stopping and removing the launchd daemon"
        was_loaded=0
        $SUDO launchctl print "system/${LAUNCHD_LABEL}" >/dev/null 2>&1 && was_loaded=1
        $SUDO launchctl bootout "system/${LAUNCHD_LABEL}" 2>/dev/null || true
        launchd_wait_stopped
        # Only final once the node is stopped: nothing can turn the protection on then. The plist is still in place;
        # load it again so that exit-node off can run.
        if exit_locked; then
            if [ "$was_loaded" -eq 1 ]; then
                $SUDO launchctl bootstrap system "$LAUNCHD_PLIST" 2>/dev/null || true
            fi
            die "$EXIT_LOCKED"
        fi
        $SUDO rm -f "$LAUNCHD_PLIST" "$NEWSYSLOG_CONF"
    elif has_systemd; then
        log "Stopping and disabling i3t.service"
        was_active=0
        $SUDO systemctl is-active -q i3t 2>/dev/null && was_active=1
        # Stop it but keep it enabled until the protection is known to be off, which is only certain once it is stopped:
        # the boot-time block comes with i3t.service. Start it again if not, so that exit-node off can run.
        $SUDO systemctl stop i3t 2>/dev/null || true
        if exit_locked; then
            if [ "$was_active" -eq 1 ]; then
                $SUDO systemctl start i3t 2>/dev/null || true
            fi
            die "$EXIT_LOCKED"
        fi
        $SUDO systemctl disable i3t 2>/dev/null || true
        $SUDO rm -f /etc/systemd/system/i3t.service /etc/systemd/system/i3t-exit-guard.service
        $SUDO rm -rf /etc/systemd/system/i3t.service.d
        $SUDO rm -f /etc/polkit-1/rules.d/50-i3t-resolved.rules
        $SUDO systemctl daemon-reload
    fi
    if [ "$OS" = "linux" ] && has_systemd; then
        # On systemd installs, `systemctl stop i3t` above already ran ExecStopPost as user i3t.
        # Only run the root-owned immutable binary for fallback cleanup — never the i3t-writable binary.
        if ! $SUDO test -L "$ROOT_BIN_DIR" && ! $SUDO test -L "$ROOT_BIN" && $SUDO test -f "$ROOT_BIN" && $SUDO test -x "$ROOT_BIN"; then
            $SUDO "$ROOT_BIN" network cleanup >/dev/null 2>&1 || true
        fi
    elif [ -x /usr/local/bin/i3t ]; then
        $SUDO /usr/local/bin/i3t network cleanup >/dev/null 2>&1 || true
    fi
    require_exit_unlocked
    $SUDO rm -f /usr/local/bin/i3t
    $SUDO rm -rf "$ROOT_BIN_DIR" "$NODE_BIN_DIR" /opt/i3t/bin
    if [ "$PURGE" -eq 1 ]; then
        log "Purging ${STATE_DIR}"
        $SUDO rm -rf "$STATE_DIR" /opt/i3t
        if [ "$OS" = "macos" ]; then
            $SUDO rm -f "$LAUNCHD_LOG" "$LAUNCHD_LOG".*
        fi
    else
        log "Removed the i3t service and program (state kept in ${STATE_DIR}; pass --purge to remove)"
    fi
}

uninstall_controller() {
    if has_systemd; then
        log "Stopping and disabling i3t-controller.service"
        $SUDO systemctl disable --now i3t-controller 2>/dev/null || true
        $SUDO rm -f /etc/systemd/system/i3t-controller.service
        $SUDO rm -rf /etc/systemd/system/i3t-controller.service.d
        $SUDO systemctl daemon-reload
    fi
    $SUDO rm -f /usr/local/bin/i3t-controller /usr/local/bin/i3tctl
    if [ "$PURGE" -eq 1 ]; then
        log "Purging /var/lib/i3t-controller and /etc/i3t (the PostgreSQL database is left as it is)"
        $SUDO rm -rf /var/lib/i3t-controller /etc/i3t
    else
        log "Removed i3t-controller service and binaries (the key and settings are kept in /var/lib/i3t-controller and /etc/i3t; pass --purge to remove. The PostgreSQL database is left as it is)"
    fi
}

main() {
    parse_args "$@"
    detect_platform
    detect_sudo

    if [ "$UNINSTALL" -eq 1 ]; then
        if [ "$MODE" = "controller" ]; then
            uninstall_controller
        else
            uninstall_node
        fi
        return
    fi

    WORK=$(mktemp -d)
    # A signal ends the script. Left to run the handler alone, the shell would carry on afterwards with the step that
    # follows the interrupted one: the handler would have started the controller again and removed the work
    # directory, and the install would go on regardless. The EXIT trap runs on the way out in either case.
    trap on_exit EXIT
    trap 'exit 129' HUP
    trap 'exit 130' INT
    trap 'exit 143' TERM

    if [ "$MODE" = "controller" ]; then
        install_controller
    else
        install_node
    fi
}

main "$@"
