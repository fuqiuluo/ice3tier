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

## Joining through the browser: sign in with the identity provider of a self-hosted controller and approve this device.

page-login-or = Or join by signing in through the browser
page-login-address = Join address, e.g. https://join.example.com
page-login = Sign in with browser
page-login-starting = Contacting { $url }…
page-login-title = Approve this device in the browser
page-login-body = Sign in on the page that opened, check that the code, device name and key fingerprint match the ones here, then approve.
page-login-code = Code
page-login-device = Device
page-login-fingerprint = Key fingerprint
page-login-elsewhere = No browser opened? Open { $uri } on any device and enter the code.
page-login-open = Open browser
page-login-cancel = Cancel
page-login-joining = Approved to join { $network }, joining…
login-denied = Not approved: this device was denied in the browser, or the permission was withdrawn after approval.
login-expired = The approval or enrollment window expired. Start a new request.
login-wait-timeout = Timed out waiting for the controller to return a decision.
login-join-unconfirmed = The result of joining is still unknown. Check the device status when the local service reconnects.
login-cancelled = The request was cancelled on the controller.
login-registration-finished = The controller has already registered this device. Check the device's enrollment status.
login-cancel-unconfirmed = Stopped waiting locally. The controller has not confirmed cancellation. Check the request status.
login-core-offline = The local service disconnected. This request will resume when it reconnects.
page-login-wait-core = Approved to join { $network }. Waiting for the local service to reconnect. Joining will resume if approval is still valid.
login-key-changed = The device key changed while waiting for approval. Start a new request.
login-already-joined = This device has joined network { $network }. Leave it first. To switch networks on the same controller, ask an administrator to remove the old node as well.
login-busy = The node is busy; try again in a moment.
login-bad-key = The ice3tier service gave a public key that cannot be read.
login-address-empty = Enter the join address.
login-address-invalid = The join address is not a URL.
login-address-not-https = The join address must use https:// (http:// only on this computer's loopback address).
login-address-credentials = The join address must not contain a user name or password.
login-address-query = The join address must not contain a query or #.
login-unreachable = Could not reach { $url }: { $error }
login-certificate = The certificate of { $url } is not trusted on this computer ({ $error }). Check the address; with your own CA, add it to the system trust store first.
login-not-enabled = { $url } does not offer browser sign-in: the address is wrong, or this controller has browser enrollment turned off. You can use an enrollment token instead.
login-refused = The controller refused the request: { $message }
login-too-many = The controller has too many requests right now; try again later.
login-bad-answer = Could not read the controller's answer: { $error }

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

update-check = Check for desktop updates
update-checking = Checking for desktop updates…
update-downloading = Updating the desktop app to { $version }…
update-fetch-failed = Can't download the desktop update. Try again later.
update-invalid = The desktop update failed verification. The previous version is unchanged.
update-install-failed = Can't install the desktop update. Check write access to the app folder and free space.
update-ready = Desktop { $version } is ready. Restart the app to install it.
update-restart = Restart now
update-startup-failed = The new app failed to start. The previous version is still available. Retry manually.
update-restart-version = Restart the app to use { $version }
update-retry = Retry desktop update
