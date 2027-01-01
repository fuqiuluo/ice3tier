# Changelog

The node, the controller, the command line, the web UI and the desktop app share one version number.

## 0.2.9 (2027-01-02)

- **Automatic desktop updates on macOS and Windows.** Install 0.2.9 manually once if you use 0.2.8 or earlier. The desktop app checks for stable releases at startup and every six hours. You can also check from the tray menu.
- The desktop app verifies the signed release manifest and the downloaded package. Restart the app to apply an update. If the new window fails to open, the previous version starts again. The node service keeps running.
- Keep the app in a writable folder. On Windows, keep `.ice3tier-updates` beside `ice3tier.exe`. The launcher uses it to start the last confirmed version and cleans up unused temporary folders at startup.

## 0.2.8 (2027-01-01)

- **Automatic routing now compares latency and packet loss.** With the default `direct_first` setting, a node can switch to a relay when measurements show a clear advantage and return to the direct path once it recovers. A working LAN connection stays direct. After a network change, nodes measure paths again and discard old addresses and missed probes.
- **Upgrade the controller first, then roll out nodes in batches.** Directional loss comparisons need an updated controller and both peers on protocol version 8 or later. Latency checks still work with older peers. Existing routing settings carry over.
- **The topology globe can show cities.** Install the optional IP database under **Settings → About → City database**. The controller looks up public IP addresses locally. Without a city database the globe continues to show countries and regions.
- Fixed two connection problems. Slow disk writes could make a node drop a healthy controller connection, and a node could miss the controller's reply when polling or cancelling a browser sign-in.

## 0.2.7 (2026-12-29)

- **Web UI: topology by region and globe view.**
  - When nodes span several countries or regions, the live topology graph merges nodes into one card per region with one aggregated line between regions showing median latency and unreachable counts. Click a card to inspect its nodes and unreachable pairs on the side without moving the layout, or turn **By region** off in the bottom-right corner.
  - Selecting a single node draws only its links; selecting a pair draws only its path. In ungrouped view on busy graphs, direct lines fade and stale lines left by offline nodes appear on hover.
  - New **Globe** view in Topology places nodes at their country or region center (derived from exit IP), clusters nearby points, and draws direct, relayed and unreachable arcs.
  - Pair status is now decided in one place across the live graph, globe view and relay detail page; pairs that have reconnected directly are no longer listed under a relay because of an older report from one end.
- **Node: controller-assigned company exit with local consent.** A device administrator can run `i3t set exit-control on` to let the online controller pick or turn off its company exit while keeping local overrides authoritative. `i3t status` and node reports show the applied exit, mode, guard phase and any obstacle.
- **Controller: versioned split-route rules and preview.** Manage ordered per-network split rules (IPv4 CIDR, wildcard domain, application) with gateway, direct or block actions in the web UI (**Nodes → Split routing**), `i3tctl split-routes`, and `/api/v1/networks/{network}/split-routes`. Saves check both `revision` and `etag` against concurrent edits or restored backups. Nodes still forward using existing exit settings in this release; split-route enforcement on nodes is tracked separately.
- The controller adds split-route tables to its database (migrations 0006–0008) when it starts, and older controllers cannot open the database after that: back it up before upgrading. Nodes on 0.2.6 keep working with a 0.2.7 controller.

## 0.2.6 (2026-12-22)

- **New: add devices by signing in through the browser.** With a self-hosted controller connected to an OIDC identity provider (Keycloak, Authentik, Google, Microsoft Entra ID and others), a device joins a network once someone signs in and approves it in the browser. There is no enrollment token to copy.
  - Device: run `i3t login --controller https://join.example.com`, or enter the join address in the desktop app and click "Sign in with browser". On a machine without a browser, add `--no-browser` and enter the code it shows on another computer. `--can-relay` and `--can-exit` work as with `i3t join`.
  - Controller: off by default. Turn it on with `--login-config <file>` or `I3T_LOGIN_CONFIG`. The file names the identity provider and who may add devices to which networks and groups. The join entrance has its own port, separate from the admin API and the web UI, and speaks plain HTTP: put an HTTPS reverse proxy in front of it. Setup, rules and troubleshooting are in "Add devices by signing in through the browser" in the documentation.
  - An approval is bound to the key of the device it was given for. Registration must finish within two minutes of the approval. Signing in grants no admin rights on the controller.
  - If the connection drops or the node program restarts while a device is registering, the node program checks the result with the controller before it accepts another join or leave.
  - Requests are in the operation log and in `GET /api/v1/logins`; `POST /api/v1/logins/<id>/cancel` cancels one. The web UI has no page for them yet.
- `i3t join` tries once more with the same token when the controller's answer is lost.
- The controller adds a table to its database when it starts, and older controllers cannot open the database after that: back it up before upgrading. Enrollment tokens and nodes on 0.2.5 keep working; browser sign-in needs this version on both the controller and the device.

## 0.2.5 (2026-12-19)

- Fixed: transparent traffic forwarded through a company exit now counts toward exit usage, node `tx_bytes`/`rx_bytes`, per-exit client observations, controller traffic charts and node Prometheus `/metrics` (`i3t_exit_bytes_total` and `i3t_exit_observed_bytes_total`), rather than only charging the exit quota.
  - Bytes are measured as whole IP packets on both ends; client counts only include packets handed to the connection layer and replies written to the virtual adapter.
- The controller, the command line and the web UI have not changed; the desktop app packages include the updated node.

## 0.2.4 (2026-12-18)

**Direct and relay paths now verify both small and QUIC-sized UDP packets.** The path probe and relay handshake format changed incompatibly; upgrade all nodes (including relays) together.

- Fixed: links that pass small probes but drop full-size QUIC packets are no longer picked or kept as working UDP paths.
  - Direct paths require a signed 1200-byte round trip after hole punching; keep-alives alternate small and large probes.
  - Relay links verify full-size packets during the handshake (`INIT`/`CHALLENGE` padded, `AUTH`/`OK` small), and relay and multi-hop health checks alternate probe sizes.
- Fixed (macOS): full company exit mode no longer routes `0.0.0.0` into the virtual adapter, which previously broke the node's own controller, relay and peer connections on the primary interface and left the machine locked out.
- The controller, the command line and the web UI have not changed; the desktop app packages include the updated node.

## 0.2.3 (2026-12-16)

- **The desktop app is in the release downloads** for macOS and Windows: `i3t-desktop-macos-aarch64.zip`, `i3t-desktop-macos-x86_64.zip` and `i3t-desktop-windows-x86_64.zip`. Each has the node program inside, which the app installs as the service. They are signed into the release manifest like the other downloads.
  - macOS: unzip `ice3tier.app` and move it to Applications. It is not signed and notarized by Apple yet, so run `xattr -dr com.apple.quarantine /Applications/ice3tier.app` before opening it the first time.
  - Windows: unzip it into a folder you keep and run `ice3tier.exe`; leave `i3t.exe` and `wintun.dll` next to it. The programs are not signed, so the administrator prompt shows an unknown publisher.
  - Linux has no desktop package yet.
- The node, the controller, the command line and the web UI have not changed since 0.2.2.

## 0.2.2 (2026-12-16)

- **New: company exit.** A device that is away sends its traffic through a Linux node in the company network, so services that only accept the company's public address keep working. When that is not possible the traffic is blocked instead of leaving from the local network.
  - Gateway: a Linux node with the virtual adapter, firewall management and IPv4 forwarding on. Run `i3t set can-exit on` on it, then pick the interface, the groups that may use it, the company subnets and DNS suffixes on the node's page in the web UI, or with `i3tctl exit enable <node> --internet-interface <nic> --internet-group <group> [--internet-subnet <cidr>] [--internet-domain <suffix>] [--internet-dns <ip>]`.
  - Client (Linux, macOS, Windows): choose the mode and the gateway in the desktop app, or run `i3t set exit-mode subnets|full` and `i3t set exit-node <id>`. `subnets` sends only the company subnets and names under the company suffixes through the gateway. `full` sends all public IPv4 through it and blocks public IPv6; `i3t set exit-allow-lan off` also blocks the local network.
  - The block stays when the gateway is offline, the grant is revoked, or the node or its service stops. Only `i3t set exit-node off`, or `i3t network recover` run by an administrator, lifts it. `i3t status` shows the state in `exit-phase` and `exit-guard`. While the block is on, the node refuses to switch off the virtual adapter or firewall management, to join or leave a network, and to be uninstalled.
  - If the node cannot verify its record of what to block after a restart, it blocks all direct traffic, including the local network, until `i3t network recover`.
  - After the controller's database is restored from a backup, company exit grants are paused for the whole network as soon as a node reports a grant the database has no record of. Review each exit's settings, then confirm in the web UI or with `i3tctl exit confirm`. See the restore section of the deployment guide.
  - Limits: gateways are Linux only and forward IPv4 only. On macOS the block is installed again when the node service starts after a reboot, so traffic can leave directly until then.
  - The gateway and the client both need this version.
- **Japanese** in the web UI and the desktop app. The desktop app has a language menu (follow the system, 简体中文, English, 日本語).
- Desktop app: the ice3tier logo in the menu bar and an app icon on macOS. Fixed: saving settings could fail or write a broken file when two saves ran at once, or when Windows refused the file for a moment.
- Node: a second node program on the same machine is refused when it starts (on Linux, in the same network namespace).
- Fixed, virtual adapter:
  - The node's own UDP could be routed into its adapter when a peer's address lay inside the network's range, and the connection to that peer then ran inside itself.
  - Addresses inside the network's range are no longer used as direct paths while the adapter is installed.
  - The node's UDP port forbids IP fragmentation on Linux, macOS and Windows.
- Fixed (macOS): UDP that an exit sends to a service on the same machine could time out when the exit's socket got a port that a loopback socket already used.
- Dependencies with security advisories were updated (`serde_json`, `cross-spawn`).
- The controller adds tables to its database when it starts. Nodes on 0.2.1 keep working with a 0.2.2 controller.

## 0.2.1 (2026-12-06)

- **New: a desktop app for the node** (`i3t-desktop`). A menu bar icon (the notification area on Windows) and a small window show whether the node service on this machine runs, which network it is in and how each device is reached. They switch the connection on and off, install, start and uninstall the service, join a network with an enrollment token and leave it. The app talks to the node program only over its local interface. Installing, starting and uninstalling the service ask for an administrator's password each time; everything else does not. Linux has a window but no menu bar icon.
  - Not in the release downloads yet: build it from source with Rust 1.100 or newer. On macOS, `scripts/build-desktop-macos.sh` builds `ice3tier.app` with `i3t` inside. Elsewhere, put `i3t-desktop` and `i3t` in one directory; on Windows, add `wintun.dll` from the release zip.
- Fixed: `i3t join` with something that is not an enrollment token says so in the language of the command line, not in the node program's.
- The controller and the web UI have not changed. Upgrade nodes for the fix above.

## 0.2.0 (2026-12-04)

**The controller keeps its data in PostgreSQL only, and the node program stays up as a service that the command line talks to.** Upgrade the controller, nodes, command line and web UI together.

- **Controller: PostgreSQL only.** SQLite is gone. The database is PostgreSQL 16 or newer, given by `--database-url`, `I3T_DATABASE_URL` or a `database.url` file in the data directory.
  - **When upgrading**: the old `controller.db` is not migrated. The upgraded controller starts empty: create the networks again and join the nodes again. Its log says so when it still finds `controller.db`.
  - New: the controller runs with Docker; `deploy/docker/compose.yaml` starts it and its PostgreSQL with `docker compose up -d`. The image is `ghcr.io/fuqiuluo/ice3tier-controller` (amd64, arm64).
  - `install.sh --controller` takes `--database-url` and does not install PostgreSQL. `i3t-controller --backup-to` is removed: back up with `pg_dump` and a copy of `controller.key`.
  - The controller warns at start when the connection string points at a public address: the connection is not encrypted.
- **Node: the node program stays up, and the command line is its client.**
  - The node program no longer exits when it has not joined, was revoked, was refused or has a broken `config.toml`; it waits in that state. `i3t status` says which one, and exits 0 when the node runs, 3 when it does not, 1 when the node program cannot be reached.
  - `i3t join`, `set`, `key` and `local` ask the running node program over a local socket (a named pipe on Windows) instead of writing the state directory; they fail with a reason when nothing is running. `i3t set` takes effect at once: no more restarting the service.
  - New: `i3t restart`, `i3t down`, `i3t up`, `i3t leave`.
  - New: `i3t run --join-token-file <file>` joins on its first start.
  - Users listed with `i3t local allow <user> [--operator]` run `i3t status`, `routes` and `ping` (and, as operators, `join`, `set`, `restart`) without sudo. The install script lists the user who ran it as an operator.
  - New: `i3t service install | uninstall [--purge] | start | stop | status | logs` on systemd, launchd and the Windows service manager. The install scripts download, check the signature and call it.
  - `/usr/local/bin/i3t` is a link to the root-owned copy in `/usr/local/libexec/i3t/` instead of a wrapper script.
- **Node: Windows.** The node runs as a Windows service with a one-line installer (`install.ps1`). Its log is rotated while it runs and stays under 32 MiB (`I3T_LOG_MAX_SIZE`).
- **Controller: MCP server for AI agents.** `POST /api/v1/mcp` on the admin API serves 70 tools, one per admin operation. An agent authenticates with a token the admin issues (`i3tctl mcp token create --scope … [--network …] --expires-in …`, or Settings → MCP tokens in the web UI): an EdDSA JWT limited by scopes and optionally to one network, at most 90 days, revocable. Changes made through MCP are logged with the token's name. Back up `mcp.key` with `controller.key`.
- **Virtual adapter: faster.**
  - On direct routes the adapter's packets are sealed on their own instead of travelling inside QUIC.
  - Small packets for one peer are bundled into one frame (per-network switch, on by default).
  - On Linux the adapter exchanges blocks of up to 64 KB with the kernel (segmentation offload), with per-network offload and MTU settings.
  - Per-network QUIC acknowledgement settings (`ack_eliciting_threshold`, `max_ack_delay_ms`).
  - TLS offers AES-128-GCM first: handshakes cost less CPU.
- New `i3t set lane-pool <0-64>` (`[lane] pool`, default 4): how many idle ice3proxy connections a node keeps ready to each peer; more are still kept when new streams come fast, up to 64.
- Security:
  - Install scripts: no privilege escalation from the node's service account to root on Linux or Windows; the release manifest covers every file, and the scripts check its Ed25519 signature, size and SHA-256 before running anything.
  - Windows: the node secures its state directory itself and refuses one that an untrusted account owns or can write. The controller's keys and the release signing key are created readable only by SYSTEM, Administrators and their owner.
  - Linux: the controller's `database.url` is written by its service user, never by root through a link.
- Fixed: many controller fixes around a database that is slow, unreachable or loses a commit's answer: nothing is lost or left half done, and nodes keep their heartbeats. Firewall-rule fixes on systems with nft and without iptables; ice3proxy fixes for streams that are stopped or aborted; exit and port-forward fixes.
- New: documentation site at https://fuqiuluo.github.io/ice3tier/ (Chinese and English).
- Upgrade the controller, nodes, command line and web UI together.

## 0.1.34 (2026-11-21)

- Fixed: a node that was removed, or whose key changed, could keep a connection that was being set up at that moment, and its ice3proxy connections stayed open. Both are closed at once now.
- Install script: `sudo i3t join --help` no longer restarts the service; installs without root work on Debian, where `/usr/sbin` is not on `PATH`; macOS reloads a changed service definition on upgrade; the controller's first admin token is found whatever the caller's time zone.
- `i3t-controller --reset-admin-token` needs only `--data-dir`, and refuses a directory that is not a controller's data directory instead of creating a new controller in it.
- New deployment guide: `docs/deployment.md`.
- Web UI: works on phone screens.
- Web UI: adding a node uses the install script, in three steps.
- Web UI: the activity log is paged, and search covers every entry instead of the ones loaded so far.
- Web UI: the command to reset the admin token comes filled in with the controller's data directory; the sign-in and node update settings no longer stretch across a wide window.
- Upgrade nodes and the controller.

## 0.1.33 (2026-11-20)

- One-line install on Linux and macOS: `curl -fsSL https://raw.githubusercontent.com/fuqiuluo/ice3tier/main/deploy/install.sh | sh` installs the node as a service (a systemd unit running as its own user on Linux, a launchd daemon on macOS); `sudo i3t join` then joins and starts it. `--controller` installs the controller as a systemd unit.
- New `i3t network cleanup`: removes firewall rules left by a node that was killed. The systemd unit runs it whenever the node stops.
- A node that cannot run (not joined, invalid `config.toml`, revoked or no longer known to the controller) exits with status 78, and the systemd unit no longer restarts it every 2 seconds.
- Web UI: node pickers show each node's flag; a node that cannot be picked is listed last, with the reason on its row.
- Upgrade nodes and the controller.

## 0.1.32 (2026-11-20)

- Web UI: the virtual network card of a node says "Ready" when the adapter is installed.
- Upgrade the controller.

## 0.1.31 (2026-11-20)

- Web UI: the node detail no longer shows the virtual adapter's firewall rules. They are local to each node; `i3t network status` on the node shows them.
- Upgrade the controller.

## 0.1.30 (2026-11-20)

- Fixed on macOS: a node closed the connections it relays with a reset even when they ended normally. The last part of a transfer could be cut off with "connection reset by peer", or the transfer could hang near its end. Upgrade every node that runs on macOS.
- Fixed: a default 24-hour `i3tctl stats` query (`GET /networks/{n}/stats`) sometimes returned hourly points instead of five-minute points.
- Upgrade nodes and the controller.

## 0.1.29 (2026-11-20)

- Linux: the virtual adapter's two firewall rules are added with whichever of `nft` and `iptables` the machine has. Nothing has to be installed.
  - Without `nft`, the anti-spoofing rule is an `iptables` rule in the `raw` table.
  - Without `iptables`, the accept rule is not needed and is reported as `not_needed` (admin API: a new value of `vnet.firewall.accept.state`).
- Fixed on Windows: access refused by the other node over ice3proxy was reported as a broken connection instead of "not allowed".
- Fixed on Windows: a closed port was reported as unreachable or timed out instead of refused, on the exit's own node and in the controller's relay reachability check.
- Fixed on macOS: the TCP segment size limit (`tcp_mss`) had no effect. It now limits what the node sends; what a peer that is not ice3tier sends cannot be limited on macOS.
- Fixed on macOS: a local program using the node's proxy could hang after its connection was reset.
- Web UI: the overview access map and the route star view can be clicked again.
- The tests now pass on Windows and macOS as well as on Linux.
- Upgrade nodes, the controller and the command line.

## 0.1.28 (2026-11-20)

- The node pair list shows every pair of nodes in the network. Pairs nobody configured show as default, and any pair can be edited directly (web UI, `i3tctl pair list`).
- Web UI: keep-alive and congestion control are edited inline on the node pairs page, with reset to default, search by node name and a filter for configured pairs.
- Admin API: `GET /networks/{network}/pairs` returns every pair; unconfigured ones have `stored: false`.
- Upgrade the controller and the command line. Nodes are unchanged.

## 0.1.27 (2026-11-20)

- The virtual adapter's MTU is a local setting: `i3t set mtu <576-1500>`, applied after a node restart, default 1280. Two nodes may use different values.
- `i3t network status`, the admin API and the web UI's node detail show the MTU in use.
- Fixed: `i3t set` wrote a setting as an inline table into older configuration files; it now writes a section.
- Fixed: `i3t network status` no longer says root is needed when `iptables` or `nft` is simply not installed.
- Upgrade nodes and the command line.

## 0.1.26 (2026-11-20)

**The virtual adapter is on by default; ice3proxy becomes an option of the proxy.** Upgrade the controller, nodes, command line and web UI together.

- Virtual adapter: every node gets one by default. Local programs reach other nodes by their virtual IP (`ping`, TCP, UDP; IPv4 only).
  - Linux needs `CAP_NET_ADMIN` (already in the systemd unit). Windows needs administrator rights and `wintun.dll` next to `i3t.exe`. macOS needs root. When the adapter cannot be installed, proxies and port forwards keep working.
  - Firewall: two rules on Linux (accept what arrives on the adapter, drop packets that fake a network address) and one accept rule on Windows. `i3t set firewall off` adds none, `i3t set network off` installs no adapter, `i3t network status` shows the state.
  - Limits: not yet verified on real Windows and macOS machines; with firewalld the adapter has to be put into the trusted zone.
- Removed transparent access (`i3t set intercept`, `i3t intercept status`) and `i3t connect`: connect to the virtual IP instead. In the admin API's node detail `intercept` is replaced by `vnet`.
- ice3proxy moved from the node pair to the proxy: `i3tctl proxy add … --ice3proxy`, `i3tctl proxy set <id> --ice3proxy on|off`, a switch on the proxy in the web UI. TCP streams of a proxy with the option use ice3proxy; other proxies and port forwards do not.
  - **When upgrading**: proxies on a pair stored as `always` get the option; all others do not, so turn it on for the proxies that should use it.
  - Admin API: proxies gain `lane`, `lane_effect` and `lanes`; node pairs lose them.
- Node pairs keep two settings: keep-alive and congestion control.

## 0.1.25 (2026-11-19)

- A direct path no longer flips between direct and relay because of light packet loss.
- TCP-only nodes no longer switch back and forth between two relays with similar latency.
- Upgrade nodes.

## 0.1.24 (2026-11-19)

- Active tests gain a `host` item: system, CPU, load and memory of both ends, and the state of the connection between them. `i3tctl test` includes it; `--only host` runs it alone. Host data is available on Linux only.
- Upgrade nodes and the controller.

## 0.1.23 (2026-11-19)

- Machines without IPv6 no longer log a send-failure warning every minute.
- While two nodes are connected directly, TCP streams use the shared connection instead of ice3proxy.
- Upgrade nodes.

## 0.1.22 (2026-11-19)

- Admin API: each cell of the route matrix (`GET /networks/{network}/routes`) gains `lanes`, the ice3proxy connection counts of that pair.

## 0.1.21 (2026-11-19)

- `i3t tune` no longer turns on `net.ipv4.tcp_mtu_probing`: it slows down or stalls TCP on lossy lines. If `i3t tune --apply` of 0.1.13 to 0.1.20 turned it on, run `sudo i3t tune --apply` again to turn it off.

## 0.1.20 (2026-11-19)

- A relay-to-relay link that fell back to TCP returns to UDP by itself once UDP works again. Both relays need the upgrade.
- Relay-to-relay links fall back to TCP faster when UDP stops.
- Active tests: a downlink measurement refused by the peer is reported as refused, not as interrupted.

## 0.1.19 (2026-11-18)

**ice3proxy is used by default between node pairs without a UDP path.** Upgrade the controller, nodes and command line together.

- For a pair without settings, new TCP streams use ice3proxy when the path has no UDP. Stored pair settings are unchanged. (Since 0.1.26 ice3proxy is an option of the proxy.)
- New: `i3tctl pair show <a> <b>` and `GET /networks/{n}/pairs/{a}/{b}`.
- Node list and node detail gain `no_udp`: the controller found that the node cannot use UDP.
- Fixed: streams broke when two nodes connected to each other at the same moment.
- Fixed: a downlink measurement of an active test was sometimes refused as busy.
- Fixed: the reason of a route switch was sometimes recorded wrongly.
- Fixed: the controller sometimes failed to start with node port 0.
- `i3tctl` prints node names instead of numbers. `--json` output is unchanged.

## 0.1.18 (2026-11-18)

- Fixed (since 0.1.14): between two idle nodes that can never connect directly, the route switched twice a minute.

## 0.1.17 (2026-11-18)

- Latency-first routing: the latency a node reports for a TCP leg is now the average of the last 4 minutes. Both ends need the upgrade.

## 0.1.16 (2026-11-18)

- Latency-first routing estimates TCP legs more accurately.
- Fixed: `i3t run` exited silently when it could not install its Ctrl-C handler.
- Fixed: `i3t tune --apply` rewrote its record file when it could not read it; it now reports the error.
- A node running as the `i3t` user needs a polkit rule to register names with systemd-resolved: `deploy/polkit/50-i3t-resolved.rules`.
- Building needs Rust 1.91 or newer.

## 0.1.15 (2026-11-18)

**Breaking: proxies were redesigned.** Upgrade the web UI, command line, controller and every node that runs a proxy together. The database migrates automatically.

- A proxy listens on node A, leaves through exit node B, and has its own username and password (`i3tctl proxy list|show|add|set|delete`, API `/networks/{n}/proxies`). One port accepts both SOCKS5 and HTTP.
- A proxy's status says why it cannot be used: exit not enabled, exit offline, or not allowed by the access rules.
- Removed: global access credentials, `i3tctl listener`, `i3tctl credential`, choosing the exit by proxy username.
- When upgrading:
  - Every listener becomes a proxy with the same number. One without a fixed exit is disabled until an exit is chosen.
  - A listener that required credentials gets a newly generated username and password; clients have to switch to them.
  - Nodes no longer listen on 127.0.0.1:1080 and :1081 by default.
  - The metrics `i3t_credential_*` are replaced by `i3t_proxy_bytes_total` and `i3t_proxy_connections`.
- Note: proxy passwords are stored as they are in the controller's database and returned by the admin API.

## 0.1.14 (2026-11-18)

- Two relays connect over TCP when UDP between them does not work. Both relays need the upgrade.
- Two nodes with no direct path and no relay in common are routed through several relays automatically.
- A node with at most 32 peers tries the direct path to each of them right after it starts.

## 0.1.13 (2026-11-17)

- Fixed: unstable connections on lines that drop full-size packets. The program's TCP connections now use segments of 1360 bytes; configurable with `[performance] tcp_mss` on a node and `--tcp-mss` on the controller, 0 for the system default.
- The first requests after a node restart no longer wait an extra second or two now and then.
- `i3t ping`: a round trip that never returns counts as lost.
- "TCP lanes" are now called ice3proxy; option and field names stay `lane`.

## 0.1.12 (2026-11-17)

The database migrates automatically.

- Automatic updates can be turned off per node: `i3tctl node set <node> --auto-update off`.
- A release manifest can carry a security floor (`i3t-release manifest --security-floor <version>`). Nodes below it are marked as needing a security update; nothing is forced.

## 0.1.11 (2026-11-17)

**Breaking: nodes no longer declare themselves as port-forward targets.** Upgrade the web UI, command line and controller together. The database migrates automatically.

- QoS (formerly service class): UDP data is not dropped by default. Only "low latency" drops stale UDP data when the link cannot keep up.
- The administrator turns a node into a port-forward target: `i3tctl node set <node> --forward-target on`. Note: whoever runs the controller can reach anything the target machine can reach through a port forward.
- Relays: nodes report which relays they can reach (`i3tctl relay list`); when two nodes have no relay in common the controller assigns one both can reach; a relay shows who is using it.
- The route table shows the state of the direct path and the streams and traffic per peer. `i3tctl path` shows estimated and measured latency and recent route switches.
- Congestion control can be set per node pair: `i3tctl pair set <a> <b> --congestion bbr|cubic|default`.
- A node's country flag follows its egress address.

## 0.1.10 (2026-11-17)

**Breaking: relay addresses and regions and the exit bandwidth limit are gone.** Upgrade the web UI, command line and controller together. The database migrates automatically.

- Relay addresses are found automatically; `i3tctl relay enable <node>` is enough. A server behind a port mapping states the address others use with `i3t set relay-address <address:port>`.
- Whoever can reach a relay uses it. A relay need not be reachable by everyone, nor have a public address.
- Exits have no bandwidth limit any more. Exits still on the old default ports 80 and 443 become unrestricted.
- A warning appears when a node's own network overlaps the virtual network's address range.
- Time series of online nodes, traffic and streams: `GET /networks/{n}/stats`, `i3tctl stats`.

## 0.1.9 (2026-11-17)

The database migrates automatically.

- Exits allow any destination port by default. Restrict them with a port list: `i3tctl exit enable <node> --ports 80,443`.
- The HTTP entry also forwards plain `http://` requests, not only CONNECT.
- Port forwards: an unreachable target is shown with its reason; TCP forwards can send a PROXY protocol header to the target (`--proxy-protocol v1|v2`).
- New commands: `i3tctl exit test <node> <target>`, `i3t ping <node>`.
- Controller backup: `i3t-controller --data-dir <dir> --backup-to <new dir>`, also while the controller is running.
- The controller's database file is readable by its owner only.
- The flow log records the route at the start and at the end of each stream.

## 0.1.8 (2026-11-17)

- Released programs are smaller and use less memory when idle.
- Transparent access: `i3t hosts --remove`; it is taken down automatically while the address range overlaps a real network.
- Admin API: group references carry `builtin`.
- The release tool `i3t-release` speaks Simplified Chinese and English.

## 0.1.7 (2026-11-17)

- Transparent access (Linux, off by default): after `i3t set intercept on`, ordinary programs connect to another node's virtual IP or name directly. (Replaced by the virtual adapter in 0.1.26.)

## 0.1.6 (2026-11-17)

- Performance profiles: low footprint, balanced (default) and high throughput. Choose locally with `i3t set profile …` or per node with `i3tctl node set … --profile`.
- Faster recovery after a network outage; connections through a TCP relay survive a 20-second outage.
- Fixed: an update withdrawn during its self-check no longer leaves the unverified program behind.

## 0.1.5 (2026-11-16)

**Breaking: groups replace tags.** Upgrade the web UI, command line and controller together. The database migrates automatically.

- Groups: a node can be in several groups; every network has the built-in group `All`; each former tag becomes a group of the same name. Commands: `i3tctl group …`, `i3tctl node groups`, `i3tctl token create --group`.
- The command line speaks Simplified Chinese and English, following the system language; `I3T_LANG=zh-CN|en` overrides it.
- Errors and audit log entries in the admin API carry codes and named values, so a client can render them in any language.
- Nodes gain a country or region (`country`).

## 0.1.4 (2026-11-16)

- Active tests: `i3tctl test A B [--throughput] [--via r1,r2]`, and the whole-network matrix `i3tctl tests matrix`. A node can refuse throughput tests: `i3t set throughput-tests off`.
- Web UI: Simplified Chinese and English; a new shell.

## 0.1.3 (2026-11-16)

- TCP lanes (later renamed ice3proxy): can be turned on per node pair, one TCP connection per stream: `i3tctl pair set A B --lane always`.
- The web UI was redesigned.
- An exit handles up to 16384 concurrent streams per peer.
- After a node crashes and restarts, its peers reconnect at once.

## 0.1.2 (2026-11-16)

Security hardening. The protocol between nodes changed incompatibly; upgrade nodes and the controller together.

- Limits on the data a peer can queue, on connections per peer and on concurrent streams; streams from a peer that no access rule allows are reset at once.
- An exit does not connect to its own node's or other nodes' public addresses on behalf of others.
- When a node loses a capability or the access rules tighten, the streams that depended on it are closed at once.
- Relay error frames cannot be forged; replayed probes can no longer keep a direct path down; idle connections can no longer lock nodes out of the controller.
- A node falsely reporting a failed update can no longer pause updates for every network.
- Streams have no idle timeout; TCP keep-alive is on at both ends.
- Routing decisions can be inspected: `i3tctl path`, `i3tctl backbone`.
- New commands: `i3t connect`, `i3t tune`.

## 0.1.1 (2026-11-16)

- Routing: latency-first mode; paths through several relays.
- Direct paths: LAN discovery, router port mapping (UPnP, NAT-PMP, PCP), IPv6.
- BBR is the default congestion control.
- UDP: SOCKS5 UDP ASSOCIATE and UDP port forwards; service classes.
- Exits: traffic quota, outbound address family and other policies.
- Automatic node updates: signature verification, distribution through the controller, automatic rollback on failure.
- Web UI: topology graph, route matrix, node update page.
- `/metrics` on the node.

## 0.1.0 (2026-11-15)

The first usable version.

- One end-to-end QUIC connection between two nodes, one stream per user connection. Packets travel directly or through a relay; connections and streams survive a route switch.
- Relays only forward packets. Nodes that cannot use UDP reach a relay over TCP.
- Direct paths: candidate addresses are verified before use; nodes behind NAT punch holes.
- Entry: SOCKS5 and HTTP CONNECT; TCP port forwards.
- Exits: access rules and outbound policy; names are resolved at the exit.
- Controller: enrollment tokens, fixed virtual IPs, access rules, admin API; command line `i3tctl`.
- Node command line `i3t`: join, run, local declarations.
