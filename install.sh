#!/bin/sh
#
# install.sh: installer for Heimdall on Linux.
#
# Downloads the prebuilt binaries from GitHub Releases, creates the system
# account and directory layout, installs the systemd units and starts the
# services. The same script updates an existing installation and removes it.
#
# Intended usage on a target machine:
#
#   curl -fsSL https://raw.githubusercontent.com/Ssentiago/heimdall/main/install.sh | sh
#
# The script compiles nothing and only uses standard Linux utilities.

set -eu

# GitHub repository publishing the releases, in "owner/name" form.
REPO="Ssentiago/heimdall"

SERVICE_USER="heimdall"
SERVICE_GROUP="heimdall"
APP_BIN_NAME="heimdall"
HELPER_BIN_NAME="heimdall-privileged"
APP_SERVICE="heimdall.service"
HELPER_SERVICE="heimdall-privileged.service"

BIN_DIR="/usr/local/bin"
UNIT_DIR="/etc/systemd/system"
CONFIG_DIR="/etc/heimdall"
STATE_DIR="/var/lib/heimdall"
LOG_DIR="/var/log/heimdall"
RUN_DIR="/run/heimdall"
CONFIG_FILE="$CONFIG_DIR/heimdall.env"
VERSION_FILE="$STATE_DIR/.installed-version"
SOCKET_PATH="$RUN_DIR/privileged.sock"

WORK_DIR=""
MODE="install"
PURGE="0"
FORCE_CONFIG="0"
VERSION_ARG="${HEIMDALL_VERSION:-}"
TARGET_ARG="${HEIMDALL_TARGET:-}"
VERSION=""
TAG=""
TARGET=""

usage() {
    cat <<'EOF'
Usage: sh install.sh [options]

Options:
  --version X.Y.Z     Install this release instead of the latest one.
  --update            Update an existing installation. This is the default
                      behavior of a plain run and keeps configuration and
                      application data untouched.
  --uninstall         Stop the services and remove the binaries and units.
  --purge             With --uninstall: also remove configuration, data,
                      logs and the system account.
  --target TRIPLE     Override the detected target triple.
  --force-config      Overwrite an existing /etc/heimdall/heimdall.env.
  -h, --help          Show this help.

Running the script again is safe: binaries and units are replaced,
configuration and /var/lib/heimdall are never touched.
EOF
}

log() { printf '==> %s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

# Writes src to dest atomically: a partial copy never lands on the final
# path, so an interrupted run cannot leave a truncated binary or unit.
atomic_install() {
    _src="$1"
    _dest="$2"
    _mode="$3"
    cp "$_src" "$_dest.new"
    chmod "$_mode" "$_dest.new"
    mv -f "$_dest.new" "$_dest"
}

user_exists() {
    id -u "$1" >/dev/null 2>&1
}

group_exists() {
    if command -v getent >/dev/null 2>&1; then
        getent group "$1" >/dev/null 2>&1
    else
        grep -q "^$1:" /etc/group 2>/dev/null
    fi
}

nologin_shell() {
    for _shell in /usr/sbin/nologin /sbin/nologin /usr/bin/nologin /bin/false; do
        if [ -x "$_shell" ]; then
            printf '%s' "$_shell"
            return 0
        fi
    done
    die "no nologin shell found on this system"
}

# Prints "sha256 <hex>" for the given file using whichever tool exists.
sha256_of() {
    _file="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$_file" | awk '{print "sha256 " $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$_file" | awk '{print "sha256 " $1}'
    elif command -v openssl >/dev/null 2>&1; then
        openssl dgst -sha256 "$_file" | awk '{print "sha256 " $NF}'
    else
        die "no sha256 tool available (sha256sum, shasum or openssl)"
    fi
}

# Downloads url to dest with clear errors. curl and wget are both supported.
fetch() {
    _url="$1"
    _dest="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 3 --connect-timeout 15 -o "$_dest" "$_url" ||
            die "download failed: $_url"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -T 30 -O "$_dest" "$_url" ||
            die "download failed: $_url"
    else
        die "neither curl nor wget is available"
    fi
}

require_root() {
    if [ "$(id -u)" -ne 0 ]; then
        die "this installer must run as root, for example: curl -fsSL https://raw.githubusercontent.com/Ssentiago/heimdall/main/install.sh | sudo sh"
    fi
}

require_systemd() {
    command -v systemctl >/dev/null 2>&1 ||
        die "systemctl is not available, only systemd-based distributions are supported"
    [ -d /run/systemd/system ] ||
        die "PID 1 is not systemd, only systemd-based distributions are supported"
}

require_tar() {
    command -v tar >/dev/null 2>&1 || die "tar is required to unpack the release archive"
}

detect_target() {
    case "$(uname -s)" in
        Linux) ;;
        *) die "unsupported operating system: $(uname -s). Only Linux is supported" ;;
    esac

    [ -n "$TARGET_ARG" ] && return 0

    case "$(uname -m)" in
        x86_64 | amd64) _arch="x86_64" ;;
        aarch64 | arm64) _arch="aarch64" ;;
        *)
            die "unsupported CPU architecture: $(uname -m). Supported: x86_64, aarch64"
            ;;
    esac

    _libc="gnu"
    for _loader in /lib/ld-musl-*.so.1; do
        if [ -e "$_loader" ]; then
            _libc="musl"
        fi
    done
    if command -v ldd >/dev/null 2>&1 && ldd --version 2>&1 | grep -qi musl; then
        _libc="musl"
    fi

    TARGET="${_arch}-unknown-linux-${_libc}"
}

validate_target() {
    [ -n "$TARGET" ] || die "no target triple set"
    if printf '%s' "$TARGET" | grep -Eq '[^A-Za-z0-9_-]'; then
        die "invalid target triple: $TARGET"
    fi
}

# Checks the shape of a version number like 1.2.3 or 1.2.3-rc.1.
validate_version() {
    if ! printf '%s' "$1" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?$'; then
        die "invalid version: $1 (expected something like 1.2.3)"
    fi
}

# Resolves the release to install. An explicit --version wins and assumes the
# conventional v-prefixed release tag, otherwise the tag of the latest release
# is read from the GitHub API.
resolve_release() {
    if [ -n "$VERSION_ARG" ]; then
        VERSION="${VERSION_ARG#v}"
        validate_version "$VERSION"
        TAG="v$VERSION"
    else
        log "resolving the latest release of $REPO"
        fetch "https://api.github.com/repos/$REPO/releases/latest" "$WORK_DIR/release.json"
        TAG=$(sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$WORK_DIR/release.json" | head -n 1)
        [ -n "$TAG" ] || die "could not read the latest release of $REPO from the GitHub API (rate limit or wrong repository?)"
        VERSION="${TAG#v}"
        validate_version "$VERSION"
    fi
}

# Downloads the archive and its checksum file and verifies the contents.
# A release without checksums is accepted with a warning, since the checksum
# files are optional in the release assets.
download_release() {
    _archive="heimdall-${VERSION}-${TARGET}.tar.gz"
    _base="https://github.com/$REPO/releases/download/$TAG"

    log "downloading $_archive"
    fetch "$_base/$_archive" "$WORK_DIR/$_archive"

    _sums=""
    if fetch_optional "$_base/$_archive.sha256" "$WORK_DIR/archive.sha256"; then
        _sums="$WORK_DIR/archive.sha256"
    elif fetch_optional "$_base/SHA256SUMS" "$WORK_DIR/SHA256SUMS"; then
        _sums="$WORK_DIR/SHA256SUMS"
    fi

    if [ -n "$_sums" ]; then
        verify_checksum "$WORK_DIR/$_archive" "$_sums"
    else
        warn "no checksum file found in the release, the download is not verified"
    fi

    require_tar
    tar -xzf "$WORK_DIR/$_archive" -C "$WORK_DIR" ||
        die "could not unpack $_archive"

    for _bin in "$APP_BIN_NAME" "$HELPER_BIN_NAME"; do
        [ -f "$WORK_DIR/$_bin" ] ||
            die "the release archive does not contain $_bin"
        [ -s "$WORK_DIR/$_bin" ] ||
            die "the release archive contains an empty $_bin"
    done
}

# Like fetch but reports failure instead of dying.
fetch_optional() {
    _url="$1"
    _dest="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 2 --connect-timeout 15 -o "$_dest" "$_url" 2>/dev/null
    elif command -v wget >/dev/null 2>&1; then
        wget -q -T 30 -O "$_dest" "$_url" 2>/dev/null
    else
        return 1
    fi
}

verify_checksum() {
    _file="$1"
    _sums="$2"
    _name=$(basename "$_file")

    _expected=$(awk -v f="$_name" '$2 == f || $2 == ("*" f) {print $1}' "$_sums" | head -n 1)
    if [ -z "$_expected" ]; then
        # A single hash file may carry only the digest without a name.
        _expected=$(awk 'length($1) == 64 && $1 ~ /^[0-9a-fA-F]+$/ {print $1}' "$_sums" | head -n 1)
    fi
    [ -n "$_expected" ] || die "no checksum for $_name in $_sums"

    _actual=$(sha256_of "$_file" | awk '{print $2}')
    _expected=$(printf '%s' "$_expected" | tr 'A-F' 'a-f')
    _actual=$(printf '%s' "$_actual" | tr 'A-F' 'a-f')

    [ "$_expected" = "$_actual" ] ||
        die "checksum mismatch for $_name: expected $_expected, got $_actual"
    log "checksum verified for $_name"
}

create_account() {
    if ! group_exists "$SERVICE_GROUP"; then
        log "creating system group $SERVICE_GROUP"
        groupadd --system "$SERVICE_GROUP"
    fi

    if ! user_exists "$SERVICE_USER"; then
        log "creating system user $SERVICE_USER"
        useradd --system \
            --gid "$SERVICE_GROUP" \
            --home-dir /nonexistent \
            --no-create-home \
            --shell "$(nologin_shell)" \
            --comment "Heimdall homelab manager" \
            "$SERVICE_USER"
    fi
}

create_dirs() {
    log "creating the directory layout"
    install -d -m 0750 -o root -g "$SERVICE_GROUP" "$CONFIG_DIR"
    install -d -m 0750 -o "$SERVICE_USER" -g "$SERVICE_GROUP" "$STATE_DIR"
    # The application logs to journald today; the directory is reserved for
    # file based logging it may grow later.
    install -d -m 0750 -o "$SERVICE_USER" -g "$SERVICE_GROUP" "$LOG_DIR"
    install -d -m 0755 -o root -g root "$RUN_DIR"
}

install_binaries() {
    log "installing binaries into $BIN_DIR"
    atomic_install "$WORK_DIR/$APP_BIN_NAME" "$BIN_DIR/$APP_BIN_NAME" 0755
    atomic_install "$WORK_DIR/$HELPER_BIN_NAME" "$BIN_DIR/$HELPER_BIN_NAME" 0755
}

install_config() {
    if [ -f "$CONFIG_FILE" ] && [ "$FORCE_CONFIG" = "0" ]; then
        log "keeping the existing $CONFIG_FILE (use --force-config to replace it)"
        return 0
    fi

    log "writing $CONFIG_FILE"
    cat >"$CONFIG_FILE.new" <<'EOF'
# Heimdall service configuration, in systemd EnvironmentFile format.
# Restart the service after editing:
#   systemctl restart heimdall
#
# PORT: HTTP port of the web interface. Ports below 1024 need extra
# capabilities that the service does not have by default.
PORT=3000
EOF
    chown "root:$SERVICE_GROUP" "$CONFIG_FILE.new"
    chmod 0640 "$CONFIG_FILE.new"
    mv -f "$CONFIG_FILE.new" "$CONFIG_FILE"
}

# Units shipped inside the release archive win over the embedded ones, so a
# release can fix unit content without publishing a new install.sh.
install_units() {
    for _unit in "$APP_SERVICE" "$HELPER_SERVICE"; do
        if [ -f "$WORK_DIR/systemd/$_unit" ]; then
            log "installing $_unit from the release archive"
            atomic_install "$WORK_DIR/systemd/$_unit" "$UNIT_DIR/$_unit" 0644
        else
            log "installing embedded $_unit"
            generate_unit "$_unit" "$WORK_DIR/$_unit"
            atomic_install "$WORK_DIR/$_unit" "$UNIT_DIR/$_unit" 0644
        fi
    done
}

generate_unit() {
    case "$1" in
        "$APP_SERVICE")
            cat >"$2" <<EOF
[Unit]
Description=Heimdall homelab manager
Documentation=https://github.com/$REPO
After=network-online.target $HELPER_SERVICE
Wants=network-online.target $HELPER_SERVICE

[Service]
Type=simple
User=$SERVICE_USER
Group=$SERVICE_GROUP
EnvironmentFile=-$CONFIG_FILE
ExecStart=$BIN_DIR/$APP_BIN_NAME
Restart=on-failure
RestartSec=5
TimeoutStopSec=30
UMask=0077

# The application is unprivileged and writes only into its own state,
# log and runtime directories.
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
PrivateDevices=true
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectControlGroups=true
ProtectClock=true
RestrictSUIDSGID=true
RestrictRealtime=true
LockPersonality=true
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
SystemCallArchitectures=native
ReadWritePaths=$STATE_DIR $LOG_DIR
ReadWritePaths=-$RUN_DIR

[Install]
WantedBy=multi-user.target
EOF
            ;;
        "$HELPER_SERVICE")
            cat >"$2" <<EOF
[Unit]
Description=Heimdall privileged helper
Documentation=https://github.com/$REPO
After=network-online.target

[Service]
Type=simple
User=root
ExecStart=$BIN_DIR/$HELPER_BIN_NAME
RuntimeDirectory=heimdall
RuntimeDirectoryMode=0755
Restart=on-failure
RestartSec=5
TimeoutStopSec=30

# The helper needs root for its operations, so no sandboxing that would take
# system services or the nginx configuration away from it. It gets no home,
# no setuid and no kernel interfaces.
NoNewPrivileges=true
ProtectHome=true
PrivateTmp=true
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectControlGroups=true
ProtectClock=true
RestrictSUIDSGID=true
RestrictRealtime=true
LockPersonality=true
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
SystemCallArchitectures=native

[Install]
WantedBy=multi-user.target
EOF
            ;;
        *)
            die "unknown unit: $1"
            ;;
    esac
}

start_services() {
    log "reloading systemd and enabling the services"
    systemctl daemon-reload
    systemctl enable "$APP_SERVICE" "$HELPER_SERVICE" >/dev/null 2>&1 ||
        warn "could not enable the services"
    if ! systemctl restart "$HELPER_SERVICE" "$APP_SERVICE"; then
        warn "the services did not restart cleanly, checking their state anyway"
    fi
}

configured_port() {
    _port=""
    if [ -f "$CONFIG_FILE" ]; then
        _port=$(sed -n 's/^PORT=//p' "$CONFIG_FILE" | tail -n 1)
    fi
    case "$_port" in
        "" | *[!0-9]*) _port="3000" ;;
    esac
    printf '%s' "$_port"
}

http_healthy() {
    _url="http://127.0.0.1:$(configured_port)/api/health"
    if command -v curl >/dev/null 2>&1; then
        curl -fsS --max-time 3 "$_url" 2>/dev/null
    elif command -v wget >/dev/null 2>&1; then
        wget -q -T 3 -O - "$_url" 2>/dev/null
    else
        return 1
    fi
}

# Checks that both components run and answer. Returns non-zero when any
# check fails, so the caller can exit with a failure status.
verify_install() {
    _ok=1

    if systemctl is-active --quiet "$HELPER_SERVICE"; then
        log "$HELPER_SERVICE is active"
    else
        warn "$HELPER_SERVICE is not active"
        _ok=0
    fi

    if systemctl is-active --quiet "$APP_SERVICE"; then
        log "$APP_SERVICE is active"
    else
        warn "$APP_SERVICE is not active"
        _ok=0
    fi

    if [ -S "$SOCKET_PATH" ]; then
        log "control socket is present at $SOCKET_PATH"
    else
        warn "control socket $SOCKET_PATH is missing"
        _ok=0
    fi

    _tries=0
    _body=""
    _healthy="no"
    while [ "$_tries" -lt 20 ]; do
        _body=$(http_healthy || true)
        case "$_body" in
            *ok*)
                _healthy="yes"
                break
                ;;
        esac
        _tries=$((_tries + 1))
        sleep 1
    done
    if [ "$_healthy" = "yes" ]; then
        log "health endpoint answers on port $(configured_port)"
    else
        warn "health endpoint /api/health does not answer"
        _ok=0
    fi

    [ "$_ok" = "1" ]
}

write_version_marker() {
    cat >"$VERSION_FILE.new" <<EOF
version=$VERSION
target=$TARGET
installed_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)
EOF
    chown "root:root" "$VERSION_FILE.new"
    chmod 0644 "$VERSION_FILE.new"
    mv -f "$VERSION_FILE.new" "$VERSION_FILE"
}

install_flow() {
    require_root
    require_systemd
    require_tar

    if ! printf '%s' "$REPO" | grep -Eq '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$'; then
        die "invalid repository: $REPO (expected owner/name)"
    fi

    detect_target
    validate_target

    if [ -f "$VERSION_FILE" ]; then
        _old=$(sed -n 's/^version=//p' "$VERSION_FILE" | head -n 1)
        [ -n "$_old" ] && log "found existing installation $_old, updating it"
    fi

    resolve_release
    log "installing $APP_BIN_NAME $VERSION for $TARGET"

    download_release

    create_account
    create_dirs
    install_binaries
    install_config
    install_units
    write_version_marker
    start_services

    if verify_install; then
        log "Heimdall $VERSION is installed and running"
        log "  web interface: http://<this host>:$(configured_port)"
        log "  logs: journalctl -u $APP_SERVICE -u $HELPER_SERVICE"
    else
        die "installation finished but verification failed, check: journalctl -u $APP_SERVICE -u $HELPER_SERVICE"
    fi
}

uninstall_flow() {
    require_root
    require_systemd

    log "stopping and disabling the services"
    systemctl disable --now "$APP_SERVICE" "$HELPER_SERVICE" >/dev/null 2>&1 ||
        warn "the services were not enabled"

    log "removing binaries and systemd units"
    rm -f "$BIN_DIR/$APP_BIN_NAME" "$BIN_DIR/$HELPER_BIN_NAME"
    rm -f "$UNIT_DIR/$APP_SERVICE" "$UNIT_DIR/$HELPER_SERVICE"
    rm -rf "$RUN_DIR"

    systemctl daemon-reload
    systemctl reset-failed "$APP_SERVICE" "$HELPER_SERVICE" >/dev/null 2>&1 || true

    if [ "$PURGE" = "1" ]; then
        log "removing configuration, data, logs and the system account"
        rm -rf "$CONFIG_DIR" "$STATE_DIR" "$LOG_DIR"
        if user_exists "$SERVICE_USER"; then
            userdel "$SERVICE_USER" ||
                warn "could not remove the user $SERVICE_USER"
        fi
        if group_exists "$SERVICE_GROUP"; then
            groupdel "$SERVICE_GROUP" ||
                warn "could not remove the group $SERVICE_GROUP"
        fi
    else
        log "keeping $CONFIG_DIR, $STATE_DIR and $LOG_DIR (use --purge to remove them)"
    fi

    log "Heimdall is uninstalled"
}

main() {
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --version)
                [ "$#" -ge 2 ] || die "$1 requires a value"
                VERSION_ARG="$2"
                shift 2
                ;;
            --version=*)
                VERSION_ARG="${1#*=}"
                shift
                ;;
            --update)
                MODE="install"
                shift
                ;;
            --uninstall)
                MODE="uninstall"
                shift
                ;;
            --purge)
                PURGE="1"
                shift
                ;;
            --target)
                [ "$#" -ge 2 ] || die "$1 requires a value"
                TARGET_ARG="$2"
                shift 2
                ;;
            --target=*)
                TARGET_ARG="${1#*=}"
                shift
                ;;
            --force-config)
                FORCE_CONFIG="1"
                shift
                ;;
            -h | --help)
                usage
                exit 0
                ;;
            *)
                die "unknown option: $1 (use --help for the list of options)"
                ;;
        esac
    done

    if [ "$PURGE" = "1" ] && [ "$MODE" != "uninstall" ]; then
        die "--purge deletes configuration and data, use it together with --uninstall"
    fi

    WORK_DIR=$(mktemp -d) || die "could not create a temporary directory"
    trap 'rm -rf "$WORK_DIR"' EXIT
    trap 'exit 130' INT TERM HUP

    if [ "$MODE" = "uninstall" ]; then
        uninstall_flow
    else
        install_flow
    fi
}

# Runs the installer when executed and stays quiet when the file is sourced
# by a test harness with HEIMDALL_INSTALL_TEST=1.
if [ -z "${HEIMDALL_INSTALL_TEST:-}" ]; then
    main "$@"
fi
