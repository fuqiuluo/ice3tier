---
title: Troubleshooting
description: Common symptoms and what to do.
---

## `i3t join` cannot reach the controller

Check that the machine reaches the controller on TCP 20331, and that the `--public-addr` given when installing the controller is an address nodes can use.

## Invalid enrollment token: unknown, used or expired

A token works once. Create a new one.

## The node stays offline

Check that the service runs, then read its log:

```sh
i3t service status
sudo i3t service logs -n 50    # Windows: i3t service logs -n 50 in a terminal run as administrator
```

On Linux the log is in journald (`journalctl -u i3t`), on macOS it is `/var/log/i3t.log`, on Windows `%ProgramData%\i3t\i3t.log`.

## Two nodes are online but cannot reach each other

They have no direct path and no relay both can reach: see [Set up a relay](../../deploy/relay/). `sudo i3t status` shows the route to each node.

## With firewalld, other nodes cannot reach this machine

```sh
sudo firewall-cmd --permanent --zone=trusted --add-interface=i3t0
sudo firewall-cmd --reload
```

## `sudo i3t status` says "iptables not found" or "nft not found"

On Linux the node adds two firewall rules:

- **Accept**: at the top of the iptables INPUT chain, it accepts connections that come in on `i3t0`, so that a firewall that denies incoming connections by default, such as ufw, does not block the other nodes. It needs `iptables`.
- **Anti-spoofing**: it drops packets that come in on another interface but are addressed to this node's virtual IP or claim a source in the network's range. Without it, a machine on the same LAN could get past the network's access control and reach services that listen only on the virtual IP. It uses `nft`, or `iptables` when there is no nft.

When neither program is found, the node most likely runs in a slim container image. Install the `iptables` package (in the image, for a container) and restart the node. Both rules can use it.

Without iptables, the node says "accept not needed" only when it can tell that this machine has no iptables filter table. Otherwise it says "failed": a container on the host's network (`--network host`) may be behind the host's ufw, which blocks the other nodes. If you would rather not install iptables, accept `i3t0` on the host yourself:

```sh
sudo ufw allow in on i3t0
```

## Names do not resolve

```sh
sudo i3t hosts --apply
```

Or use the virtual IP.

## The admin token did not show up during install

```sh
docker compose logs controller                  # Docker
sudo journalctl -u i3t-controller --no-pager    # install script
```

## The install script asks for `--database-url`

The controller needs a PostgreSQL database: see [Install the controller](../../deploy/controller/). An upgrade from 0.1.34 or older needs it once as well: see [Upgrading](../../maintain/upgrade/).

## The controller cannot connect to the database

Check that PostgreSQL is running and that the connection string in `/var/lib/i3t-controller/database.url` is right.
