# Installation

`install.sh` at the repository root installs Heimdall on a Linux server with
systemd. It downloads prebuilt binaries from GitHub Releases and never
compiles anything: no Rust, no Cargo, no development tools on the target
machine.

## Usage

```bash
curl -fsSL https://raw.githubusercontent.com/Ssentiago/heimdall/main/install.sh | sh
```

The script must run as root. It detects the operating system and the CPU
architecture, downloads the matching release archive from
`Ssentiago/heimdall` on GitHub, verifies its checksum, creates the system
account and directories, installs the systemd units and starts both services.

Options:

| Option | Meaning |
| ------ | ------- |
| `--version X.Y.Z` | Install this release instead of the latest one. A leading `v` is accepted. |
| `--update` | Explicit update. A plain run already behaves this way. |
| `--uninstall` | Stop the services, remove the binaries and the systemd units. |
| `--purge` | With `--uninstall`: also remove configuration, data, logs and the system account. |
| `--target TRIPLE` | Override the detected target triple. |
| `--force-config` | Overwrite an existing `/etc/heimdall/heimdall.env`. |
| `-h`, `--help` | Show the option list. |

Environment variables `HEIMDALL_VERSION` and `HEIMDALL_TARGET` work as
defaults for the matching options.

Supported targets are `x86_64` and `aarch64`, each for glibc and musl. Any
other operating system, architecture or init system fails with a clear error.

## Release asset contract

The installer expects each release to be tagged `vX.Y.Z` and to publish these
assets:

| Asset | Content |
| ----- | ------- |
| `heimdall-<version>-<target>.tar.gz` | The two binaries `heimdall` and `heimdall-privileged` at the archive root, optionally a `systemd/` directory with unit files. |
| `heimdall-<version>-<target>.tar.gz.sha256` | Checksum of the archive. |
| `SHA256SUMS` | Checksums of all assets, in the `sha256sum` format. |

At least one checksum file should be present. When none exists the installer
downloads anyway and says so in a warning. When a checksum is present it must
match, and a mismatch aborts the installation.

Unit files shipped in the release archive win over the units embedded in
`install.sh`, so a release can fix unit content without publishing a new
installer.

## Installed layout

| Path | Owner and mode | Purpose |
| ---- | -------------- | ------- |
| `/usr/local/bin/heimdall` | `root:root`, `0755` | Main application, runs as the `heimdall` user. |
| `/usr/local/bin/heimdall-privileged` | `root:root`, `0755` | Privileged helper, runs as root. |
| `/etc/systemd/system/heimdall.service` | `root:root`, `0644` | Main service unit. |
| `/etc/systemd/system/heimdall-privileged.service` | `root:root`, `0644` | Helper service unit. |
| `/etc/heimdall/heimdall.env` | `root:heimdall`, `0640` | Service configuration, systemd `EnvironmentFile` format. |
| `/var/lib/heimdall/` | `heimdall:heimdall`, `0750` | Application data. |
| `/var/log/heimdall/` | `heimdall:heimdall`, `0750` | Reserved for file based logging. Logs currently go to journald. |
| `/run/heimdall/` | `root:root`, `0755` | Runtime files and the control socket `privileged.sock`. |

The `heimdall` system account has no login shell and no home directory. The
main application is unprivileged: the unit runs it as `heimdall` with sandbox
settings and write access only to its own state, log and runtime directories.
The helper runs as root because its operations manage nginx and system
services; its unit grants no sudo and no setuid. The main application never
gets sudo access.

## Configuration

`/etc/heimdall/heimdall.env` holds `PORT` (default `3000`), read by the main
service. The installer creates the file when it is missing and never
overwrites an existing one unless `--force-config` is passed. Restart the
service after editing:

```bash
systemctl restart heimdall
```

Ports below 1024 need extra capabilities that the unit does not grant. Keep
`PORT` at 1024 or above.

## Updating

Run the installer again. It downloads the release, replaces the binaries and
the units atomically and restarts the services. Configuration and
`/var/lib/heimdall/` are never touched, and an existing
`/etc/heimdall/heimdall.env` is kept as is. The installed version and target
are recorded in `/var/lib/heimdall/.installed-version`.

## Uninstalling

```bash
sh install.sh --uninstall          # keep configuration and data
sh install.sh --uninstall --purge  # remove everything, including the account
```

Without `--purge` the configuration, the application data, the log directory
and the system account stay on the machine. Nothing outside the paths in the
layout table is ever removed.

## Idempotency and failure handling

Every step checks before it acts: the account and the directories are created
only when missing, binaries and units are written through a temporary file and
renamed into place, and a partial download is cleaned up on exit, interrupt or
termination. Running the script again after a failed run completes the
installation.

After starting the services the installer verifies that both are active, that
the control socket exists and that `/api/health` answers, and it exits
non-zero with a `journalctl` hint when any check fails.

## Known gap

The helper creates `/run/heimdall/privileged.sock` with mode `0600` owned by
root, while the protocol documentation says the only accepted client is the
`heimdall` user. The two cannot both be true: the unprivileged main
application cannot connect to a root-owned `0600` socket. Nothing connects to
the socket yet, so an installed system works today, but the ownership has to
be settled in `heimdall-privileged` before the main application speaks the
control protocol.
