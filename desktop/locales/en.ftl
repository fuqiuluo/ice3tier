# Desktop app texts, English. zh-CN.ftl is the reference; see the notes at its top.

language-name = English

## Language menu

language-menu = Language
language-system = Follow system

## Where the Core and the node are, as a short phrase: top of the window, first line of the menu bar menu.

status-connecting = Connecting…
status-not-installed = Service not installed
status-stopped = Service stopped
status-unreachable = Cannot reach the service
status-not-allowed = Not allowed
status-running = Connected
status-down = Disconnected
status-unjoined = Not in a network
status-revoked = Revoked
status-rejected = Unknown to the network
status-joining = Joining…
status-starting = Starting…
status-restarting = Restarting…
status-stopping = Stopping…
status-config-error = Configuration error
status-backoff = Failed to start, retrying
status-unknown = Unknown state

## The page shown while the node is not running.

page-connecting = Connecting to the ice3tier service…
page-install-title = Install the ice3tier service
page-install-body = The node runs in the background as a system service and starts with the computer. Installing needs an administrator once; after that this account can manage it without elevating.
page-install = Install service
page-start-title = The ice3tier service is stopped
page-start-body = Starting it needs an administrator.
page-start = Start service
page-unreachable-title = Cannot reach the ice3tier service
page-no-endpoint = The service is running but its local interface is not open. Run { $logs } as an administrator to see why.
page-not-found = No node is running on { $endpoint }.
page-retry = Retry
page-allow-title = This account cannot use ice3tier yet
page-allow-me = Add me with administrator rights
page-join-title = Join a network
page-join-body = Paste the enrollment token your network admin created in the WebUI.
page-token = Enrollment token
page-join = Join
page-revoked-body = A network admin revoked this node. Join again with a new token, or leave the network.
page-rejected-body = The network does not know this node; an admin may have deleted it. Join again with a new token, or leave the network.
page-config-error-title = The configuration file has an error
page-config-path = Configuration file: { $path }
page-reload = Read configuration again
page-backoff-title = The node failed to start
page-retry-in = Retrying in { $seconds } s.
page-retry-now = Retry now
page-down-body = The node is stopped; devices in the network cannot reach this computer.
page-read-only = This account can look but not change anything.

## While the node runs: this device and the others in the network.

device-this-device = This device
device-devices = Devices · { $count }
device-no-devices = No other devices in the network yet.
device-direct = Direct
device-relay = Relayed
device-unreachable = Unreachable
device-copied = Copied { $address }

## Menus, buttons and confirmations.

menu-connect = Connect
menu-leave = Leave network…
menu-leave-question = Leave this network?
menu-leave-detail = The node disconnects and forgets the network; its key stays. Joining again needs a new enrollment token.
menu-leave-confirm = Leave
menu-uninstall = Uninstall service…
menu-uninstall-question = Uninstall the ice3tier service?
menu-uninstall-detail = The node stops, and its program and service definition are removed from this computer. Its identity and settings stay in the state directory for a later install.
menu-uninstall-confirm = Uninstall
menu-cancel = Cancel
menu-why-install = ice3tier wants to install its system service.
menu-why-start = ice3tier wants to start its system service.
menu-why-allow = ice3tier wants to let this account use the node on this computer.
menu-why-uninstall = ice3tier wants to uninstall its system service.
menu-version = Desktop { $desktop }
menu-version-with-core = Desktop { $desktop } · Node { $core }

## Only in the menu bar menu.

tray-disconnect = Disconnect
tray-this-device = This device: { $name } ({ $address })
tray-network-devices = Network devices
tray-open = Open ice3tier…
tray-quit = Quit ice3tier

## When something did not work.

error-not-connected = Not connected to the ice3tier service yet.
error-closed = The connection to the ice3tier service closed.
error-timeout = The ice3tier service did not answer.
error-restarting = The ice3tier service is restarting; try again in a moment.
error-stopping = The ice3tier service is stopping.
error-unreadable = Could not read the answer of the ice3tier service.
error-unreachable = Cannot connect to the local interface { $endpoint }: { $error }
error-impostor = The other end of { $endpoint } is not the ice3tier service (it belongs to { $who }); nothing was sent.
error-core-older = The ice3tier service is older than this app. Installing the service again updates it.
error-core-newer = The ice3tier service is newer than this app. Please update the app.
error-refused = The ice3tier service refused the connection: { $message }
error-internal = The ice3tier service failed ({ $code }): { $message }
error-no-seed = The i3t program that comes with this app is missing: { $path }
error-no-driver = The virtual network adapter driver is missing: { $path }. Without it the node cannot create its virtual adapter. Put wintun.dll from the release package next to this app and i3t.exe, then install again.
error-elevated-failed = It did not work.
error-elevated-failed-said = It did not work: { $said }
error-elevated-failed-code = It did not work (exit code { $code }).
error-elevated-failed-code-said = It did not work (exit code { $code }): { $said }
error-no-pkexec = pkexec is not installed. Run this in a terminal: { $command }
error-no-account = Cannot tell which account this is: { $error }
error-settings = Could not remember the language ({ $path }): { $error }

status-exit-warning = Check traffic protection
status-exit-waiting = Waiting for gateway
exit-title = Company gateway
exit-local = Local connection
exit-locked = Company network
exit-choose = Choose gateway
exit-offline = offline
exit-hint = Choose one gateway. Only that gateway will reconnect.
exit-routed = Gateway connected.
exit-waiting = Waiting for gateway and routes. Protected traffic cannot go direct.
exit-blocked = Company forwarding denied. Direct access stays blocked within scope.
exit-guard-unknown = Cannot verify traffic protection. Pause sensitive work and check the local firewall.
exit-unsupported = This Core does not support company gateways. Update your Linux, macOS or Windows client.
exit-needs-network = Enable the virtual adapter and firewall, and disable gateway service on this client.
exit-off = Turn off gateway
exit-question = Restore the local connection?
exit-detail = Apps will use the public IP of your current network. This will also turn off protection against direct connections.
exit-confirm = Restore local connection
exit-phase-off = Off
exit-phase-arming = Setting up protection
exit-phase-protected = Protected
exit-phase-preparing = Preparing switch
exit-phase-finishing = Finishing switch
exit-phase-releasing = Removing protection
exit-phase-review = Review required
exit-guard-partial = Protection incomplete. Some traffic may go direct.
exit-releasing = Some traffic may already go direct. Retry if cleanup is incomplete.
exit-full = Full tunnel
exit-subnets = Company subnets
exit-lan-on = LAN allowed
exit-lan-off = LAN blocked
exit-granted = Authorized
exit-revoked = Access revoked
exit-unverified = Authorization unknown
exit-cached = Controller offline, using cached policy
exit-all-domains = All domains
exit-apply-hint = Click a gateway to apply. Company subnets take priority over LAN.
exit-change-question = Change company network settings?
exit-change-detail = Subnet mode restores local internet and non-company DNS. Changing gateway or allowing LAN also permits direct access outside the new scope.
exit-change-confirm = Apply changes
exit-settings = Network
exit-troubleshoot = Network troubleshooting
exit-recover-hint = Use only if Core is stopped and normal cleanup failed. Requires an administrator.
exit-recover = Emergency recovery
exit-recover-question = Remove protection and restore direct access?
exit-recover-detail = This clears your selection, company DNS, routes and firewall protection. Recovery will stop if Core is running.
exit-recover-why = Remove company network protection and restore direct access
exit-recovered = Company mode off. DNS, routes, firewall rules and recovery record cleared.
exit-last = Current protection unverified. Last checked { $at } · { $state }
exit-unchecked = Upstream unverified
exit-denied = Denied
exit-wait = Waiting
exit-paused = Paused
exit-ipv6-block = Blocked
exit-dns-failed = Local resolver failed, DNS paused
exit-ready = Ready
exit-partial = Partially available
exit-cleaning = Cleaning up
exit-gateway = This device is a company gateway
