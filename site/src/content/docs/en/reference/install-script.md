---
title: Install script
description: The install script's options and the files it creates.
---

## Options

Linux and macOS use `install.sh`:

| Option | Meaning |
| --- | --- |
| `--controller` | Install the controller and `i3tctl` instead of the node |
| `--public-addr <host:port>` | Controller: the address nodes use; also starts the service |
| `--database-url <url>` | Controller: the PostgreSQL database it keeps its data in. `I3T_DATABASE_URL` works too |
| `--token <token>` | Node: join and start. `I3T_TOKEN` works too |
| `--can-relay`, `--can-exit` | Node: declare when joining that it may be a relay or an exit |
| `--no-vnet` | Node: no virtual network adapter |
| `--no-polkit` | Node: do not install the `systemd-resolved` polkit rule |
| `--version <tag>` | Install this release instead of the latest |
| `--release-base <url>` | Download from a mirror laid out like GitHub Releases |
| `--from <dir>` | Install programs from a local directory instead of downloading |
| `--uninstall`, `--purge` | Remove the service and programs; with `--purge` also state and settings |

Windows uses `install.ps1`. Options are environment variables and apply to one run only:

| Environment variable | Meaning |
| --- | --- |
| `I3T_TOKEN` | Join and start |
| `I3T_CAN_RELAY=1`, `I3T_CAN_EXIT=1` | Declare when joining that the node may be a relay or an exit |
| `I3T_VERSION` | Install this release instead of the latest |
| `I3T_RELEASE_BASE` | Download from a mirror laid out like GitHub Releases |
| `I3T_FROM` | Install `i3t.exe` and `wintun.dll` from a local directory instead of downloading |
| `I3T_UNINSTALL=1`, `I3T_PURGE=1` | Remove the service and the program; with `I3T_PURGE` also the key and settings |

The node part is installed by the downloaded program itself: once the signature checks out, the script runs its `i3t service install` (except on Linux without systemd). When `install.sh` installs it, the account that ran the script uses the `i3t` commands without `sudo` (it is an operator in `i3t local list`).

## `i3t service`

Once installed, manage the service with it instead of each system's own commands:

| Command | What it does |
| --- | --- |
| `i3t service status` | Whether the service runs, its process, how it last ended; no `sudo` needed |
| `sudo i3t service logs [-f] [-n <lines>]` | The service's log |
| `sudo i3t service stop`, `start` | Stop and start the service |
| `sudo i3t service install [options]` | Install or upgrade the service; the node's identity and settings stay, and a newer version the node updated to by itself is not replaced by an older one |
| `sudo i3t service uninstall [--purge]` | Uninstall; with `--purge` also the state and settings |

On Windows, run them without `sudo` in a terminal run as administrator. Options of `install`: `--operator <account>`, `--reader <account>` (let other accounts in without admin rights; repeatable), `--no-vnet`, `--no-polkit`, `--join-token-file <file>` (join once installed; `--can-relay` and `--can-exit` go with it).

## Files

Files `install.sh` creates:

| What | Where |
| --- | --- |
| Controller data | `/var/lib/i3t-controller` (`controller.key`, `mcp.key`, `database.url`, update cache, `geo/`) |
| Controller settings | `/etc/i3t/controller.env` (`I3T_PUBLIC_ADDR`, `I3T_CONTROLLER_ARGS`) |
| Controller and command line programs | `/usr/local/bin/i3t-controller`, `/usr/local/bin/i3tctl` |
| Node state and settings | `/var/lib/i3t` (settings in `config.toml`) |
| Node program | `/var/lib/i3t/bin/i3t`: the service runs it, and it updates itself |
| Command line | `/usr/local/libexec/i3t/i3t`, owned by root and never updated by the node; `/usr/local/bin/i3t` points to it |
| Services | `i3t-controller.service` and `i3t.service`; on macOS the launchd daemon `com.github.fuqiuluo.ice3tier` |
