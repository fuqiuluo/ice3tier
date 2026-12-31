### Web UI texts, English. zh-CN.ftl is the reference; see the notes at its top.
### LOWER_FIRST($x) writes a phrase that follows a colon without a capital, keeping acronyms ("UDP …").

language-name = English

## common

common-searchShortcut = Ctrl K
common-appName = ice3tier
common-language = Language
common-appearance = Theme
common-themes-system = System
common-themes-light = Light
common-themes-dark = Dark
common-close = Close
common-done = Done
common-cancel = Cancel
common-save = Save
common-saved = Saved
common-create = Create
common-edit = Edit
common-delete = Delete
common-dismiss = Dismiss
common-notifications = Notifications
common-copy = Copy
common-copied = Copied
common-copyFailed = Couldn't copy
common-viewPolicies = View policies
common-clickToCopy = Click to copy
common-copyValue = Copy { $value }
common-online = Online
common-offline = Offline
common-none = None
common-moreItems = { $n } more: { $list }
common-unlimited = Unlimited
common-modified = Changed
common-defaultIs = Default: { $value }
common-restoreDefault = Restore default
common-restoreDefaultOf = Restore default: { $name }
common-optional = Optional
common-clearFilters = Clear filters
common-retry = Retry
common-loading = Loading
common-sortBy = Sort
common-moreActions = More actions
common-actionsFor = Actions for { $name }
common-viewDetails = View details
common-details = Details
common-default = Default
common-enabled = Enabled
common-disabled = Off
common-yes = Yes
common-no = No
common-back = Back
common-search = Search
common-all = All
common-discardTitle = Discard changes?
common-discardConfirm = Discard
common-discardCancel = Keep editing
common-node = Node
common-nodeMissing = Node #{ $id } (deleted)
common-pageOf = Page { $page } of { $pages }
common-pagination = Pages
common-prevPage = Previous
common-nextPage = Next
common-rowsTotal =
    { $n ->
        [one] 1 item
       *[other] { $n } items
    }
common-updatedEvery = Updates every { $secs } s
common-mbps = Mbit/s
common-ms = { $n } ms
common-percent = { $n }%
common-trafficUpDown = ↑ { $up } · ↓ { $down }
common-trafficUpDownLabel = Sent { $up }, received { $down }
common-usageOf = { $used } / { $limit }
common-reportedAgo = Updated { $age }
common-listSeparator = {", "}
common-sentences = { $first }. { $second }
common-colon = { $label }: { $text }
common-paren = { $text } ({ $note })
common-comma = { $first }, { $second }

## errors

errors-network = Can't reach the controller
errors-http = Request failed (HTTP { $status })
errors-badResponse = Couldn't read the controller's response
errors-unknown = Unknown error
errors-loadFailed = Couldn't load
errors-notFoundTitle = Page not found
errors-backHome = Go to overview
errors-connectionLost = Connection to the controller lost. Retrying…
errors-crashedTitle = Something went wrong
errors-reload = Reload
errors-codes-unauthorized = Invalid admin token
errors-codes-not_found = Not found
errors-codes-invalid_request = Invalid request
errors-codes-address_out_of_range = Address is outside the network range
errors-codes-name_taken = Name already in use
errors-codes-name_cooling_down = Name is still in its cooldown period
errors-codes-address_taken = Address already in use
errors-codes-address_cooling_down = Address is still in its cooldown period
errors-codes-range_overlaps = Range overlaps another network
errors-codes-range_exhausted = No free addresses left in the range
errors-codes-range_not_superset = New range must contain the current one
errors-codes-network_not_empty = Network still has nodes
errors-codes-not_declared = Node has not declared this capability
errors-codes-forward_target_off = Port forwarding is off on the target node
errors-codes-predecessor_online = Node to replace is online
errors-codes-conflict = Conflicts with existing configuration
errors-codes-node_offline = Node is offline
errors-codes-cannot_self_update = Node can't update itself
errors-codes-no_update = No update available
errors-codes-too_soon = Tested just now; try again shortly
errors-codes-busy = Already running; try again shortly
errors-codes-exit_not_enabled = That node does not have its exit on
errors-codes-exit_is_node = The exit cannot be the entry node itself
errors-codes-access_denied = Policies don't let the entry node reach the exit
errors-codes-credentials_incomplete = Fill in both the username and the password, or neither
errors-codes-internal = Internal controller error
errors-group-notFound = Group not found
errors-group-nameTaken = A group with this name exists
errors-group-builtin = The built-in group All can't be changed

## confirm

confirm-typeName = Type { $name } to confirm

## validate

validate-nameRequired = Name is required
validate-nameTooLong = Up to { $max } characters
validate-nameCharset = Use letters, digits and hyphens only
validate-nameHyphen = Can't start or end with a hyphen
validate-nameAllDigits = Can't be all digits
validate-groupRequired = Name is required
validate-groupTooLong = Up to { $max } characters
validate-groupCharset = Use letters, digits, hyphens and underscores only
validate-titleRequired = Name is required
validate-titleTooLong = Up to { $max } characters
validate-cidrRequired = Range is required
validate-cidrFormat = Use the form 10.66.0.0/16
validate-cidrTooSmall = Prefix can be at most /{ $maxPrefix }
validate-ipFormat = Use the form 10.66.0.9
validate-ipOutOfRange = Not in { $cidr }
validate-ipReserved = Can't use the network or broadcast address
validate-portFormat = Port must be 1–65535
validate-socketAddrFormat = Use host:port, e.g. 203.0.113.7:20330; bracket IPv6 addresses
validate-socketAddrUnspecified = Can't be 0.0.0.0
validate-cidrListItem = "{ $item }" is not an address or range
validate-portListItem = "{ $item }" is not a port
validate-portListEmpty = Enter at least one port
validate-positiveInt = Must be a positive integer
validate-byteSize = Must be a positive number
validate-dayOfMonth = Must be 1–{ $max }
validate-required = Required
validate-pickNode = Select a node

## time

time-justNow = just now
time-now = just now
time-secondsAgo = { $n } s ago
time-minutesAgo = { $n } min ago
time-hoursAgo =
    { $n ->
        [one] 1 hour
       *[other] { $n } hours
    } ago
time-daysAgo =
    { $n ->
        [one] 1 day
       *[other] { $n } days
    } ago
time-lessThanMinute = under 1 min
time-minutes = { $n } min
time-hours =
    { $n ->
        [one] 1 hour
       *[other] { $n } hours
    }
time-days =
    { $n ->
        [one] 1 day
       *[other] { $n } days
    }

## select

select-nodePlaceholder = Select a node
select-nodeSearch = Search name, virtual IP or group
select-nodeEmpty = No matching nodes

## signIn

signIn-title = Sign in to ice3tier
signIn-tokenLabel = Admin token
signIn-show = Show token
signIn-hide = Hide token
signIn-remember = Stay signed in
signIn-submit = Sign in
signIn-empty = Enter the admin token
signIn-expired = Session expired
signIn-signedOut = Signed out
signIn-lostTitle = Lost the token?
signIn-lostBody = Stop the controller, then run it once as below, with the same database connection string as usual. It prints a new token; the old one stops working.
signIn-lostCommand = i3t-controller --data-dir <data-dir> --reset-admin-token

## nav

nav-label = Main navigation
nav-console = Console
nav-overview = Overview
nav-nodes = Nodes
nav-groupControl = Access control
nav-groups = Groups
nav-access = Policies
nav-groupAccess = Traffic
nav-proxies = Proxies
nav-forwards = Port forwards
nav-groupDiagnose = Diagnostics
nav-topology = Topology
nav-diagnosis = Path diagnosis
nav-groupManage = Manage
nav-pairs = Node pairs
nav-network = Network
nav-settings = Settings
nav-collapse = Collapse sidebar
nav-expand = Expand sidebar
nav-openMenu = Open navigation
nav-closeMenu = Close navigation
nav-expandGroup = Expand { $name }
nav-collapseGroup = Collapse { $name }
nav-signOut = Sign out
nav-skipToContent = Skip to content
nav-breadcrumb = Breadcrumb

## switcher

switcher-label = Switch network
switcher-current = Current network
switcher-nodes =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    }
switcher-manage = Network settings
switcher-heading = Networks
switcher-switched = Switched to { $name }

## version

version-footerController = controller { $version }
version-footerWeb = Web UI { $version }
version-mismatch = Version mismatch: Web UI { $web }, controller { $controller }. Some features may not work.
version-mismatchShort = Version mismatch
version-newer = { $version } available
version-newerHint = Update the controller to { $version } manually; nodes are updated by the controller
version-newerLink = View node updates
version-aboutController = Controller version
version-aboutWeb = Web UI version
version-metrics = Metrics
version-metricsHint = Prometheus format. No admin token needed; totals only

## capability

capability-relay-name = relay
capability-relay-full = Can relay
capability-relay-short = Relay
capability-exit-name = exit
capability-exit-full = Can be an exit
capability-exit-short = Exit
capability-forward-name = port forward target
capability-forward-full = Can be a port forward target
capability-forward-short = Forward target

## declare

declare-howTo = How to declare
declare-hide = Hide
declare-notDeclared = Not declared on { $node }
declare-step1 = On { $node }, run:
declare-step2 = Restart i3t
declare-step3 = This becomes available when the declaration arrives
declare-orConfig = Or add to config.toml
declare-waiting = Waiting for the declaration…
declare-arrived = Declared. Ready to enable
declare-copyCommand = Copy command

## networks

networks-title = Networks
networks-subtitle = Details and settings of this network
networks-sectionsLabel = Network sections
networks-modifiedCount =
    { $n ->
        [one] 1 setting changed
       *[other] { $n } settings changed
    }
networks-switchTo = Switch to { $name }
networks-nodes =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    }
networks-createdAt = Created
networks-create = Create network
networks-welcomeTitle = Create a network
networks-createTitle = Create network
networks-createSubmit = Create network
networks-created = Network { $name } created
networks-nameLabel = Name
networks-nameHint = Nodes are named node.{ $suffix }.i3t. Can't be changed later.
networks-namePlaceholder = home
networks-cidrLabel = Address range
networks-cidrHint = Can only be expanded once nodes join
networks-cidrOverlaps = Overlaps network { $other } ({ $otherCidr })
networks-cidrShared = Inside 100.64.0.0/10, which may clash with the network an exit sits in
networks-noteDefaultRule = Includes policy all ⇄ all: every node can reach every other
networks-noteIsolation = Networks are fully isolated from each other
networks-basics = Basics
networks-domainLabel = Domain
networks-expand = Expand…
networks-expandTitle = Expand { $name } address range
networks-expandLead = Must contain { $cidr }. Existing virtual IPs stay the same.
networks-expandLabel = New range
networks-expandNotSuperset = Must contain { $cidr }
networks-expandSubmit = Expand
networks-expanded = Range expanded to { $cidr }
networks-routing = Routing
networks-routingLabel = Default routing mode
networks-routingOverridden =
    { $n ->
        [one] 1 node overrides
       *[other] { $n } nodes override
    } this
networks-routingDirectFirst = Auto routing (default)
networks-routingDirectFirstDesc = Compares paths for active connections. Favors direct paths when quality is similar, switches to a significantly faster or more reliable relay, and avoids overloaded relays when possible.
networks-routingLowestCost = Lowest latency
networks-routingLowestCostDesc = Compares latency, jitter, packet loss and relay load. A sustained cost improvement can justify switching even to a slightly faster relay.
networks-othersTitle = Other networks
networks-nodesLabel = Nodes
networks-hopsDesc = How many relays a path may pass through
networks-hopsLabel = Max relay hops
networks-hops =
    { $n ->
        [one] 1 hop
       *[other] { $n } hops
    }
networks-reachLabel = Default path restriction
networks-reachAny = Any
networks-reachAnyDesc = Direct or via relay
networks-reachDirectOnly = Direct only
networks-reachDirectOnlyDesc = No relays. Pairs that can't connect directly are unreachable.
networks-reachRelayOnly = Relay only
networks-reachRelayOnlyDesc = Never direct. Public addresses stay hidden from peers.
networks-classLabel = Default QoS
networks-classHint = Proxy usernames, listeners, port forwards and exits take precedence
networks-saveSettings = Save
networks-settingsSaved = Settings saved
networks-connection = Connections
networks-ackThresholdLabel = QUIC ACK threshold
networks-ackThresholdDesc = A peer sends an ACK only after more than this many packets. Higher: fewer packets on the way back, so downloads get faster on a line with little upload
networks-ackThresholdHint = QUIC learns from the peer's ACKs that data arrived. Above 3, throughput depends on how precise the peer's timer is: it drops sharply towards Windows peers. The default suits nearly every line.
networks-ackThresholdUnit = packets
networks-ackDelayLabel = QUIC max ACK delay
networks-ackDelayDesc = Below the threshold, a peer waits at most this long. Higher: fewer packets on the way back, but loss is noticed later
networks-ackDelayHint = A high threshold with a long delay tends to drop one-way traffic.
networks-ackDelayUnit = ms
networks-adapter = Virtual adapter
networks-adapterUnsupported = This controller version has no virtual adapter settings yet
networks-offloadLabel = Segmentation offload
networks-offloadDesc = Linux nodes exchange large blocks with the kernel, which saves CPU under load
networks-offloadHint = Linux only; a node whose kernel refuses falls back by itself. Turn it off to rule it out when transfers over the adapter misbehave. Nodes reinstall their adapter after you save.
networks-mtuLabel = Default MTU
networks-mtuDesc = Used by a node's virtual adapter unless the node sets its own
networks-mtuHint = Above 1280 most packets go as two pieces and get slower; go lower only on lines with very small packets. Nodes reinstall their adapter after you save.
networks-mtuUnit = bytes
networks-bundleLabel = Bundle small packets
networks-bundleDesc = On a direct route, small packets going to the same node at the same moment leave in one packet
networks-bundleHint = A download then sends far fewer ACK packets back, which helps a lot on a line that limits packets per second. When small packets come thick, each may wait a millisecond or two; sparse ones never wait. Nodes apply it as soon as they get the setting.
networks-switchOn = On
networks-switchOff = Off
networks-wholeNumberBetween = Must be a whole number from { $min } to { $max }
networks-danger = Danger zone
networks-dangerTitle = Delete network
networks-dangerBody = Deletes its policies, credentials and enrollment tokens. This can't be undone.
networks-dangerNotEmpty =
    Delete its { $n ->
        [one] 1 node
       *[other] { $n } nodes
    } first
networks-viewNodes = View nodes
networks-deleteButton = Delete network…
networks-deleteTitle = Delete network { $name }?
networks-deleteBody =
    { $rules ->
        [one] 1 rule
       *[other] { $rules } rules
    }, { $proxies ->
        [one] 1 proxy
       *[other] { $proxies } proxies
    } and { $tokens ->
        [one] 1 unused enrollment token
       *[other] { $tokens } unused enrollment tokens
    } will be deleted. This can't be undone.
networks-deleteConfirm = Delete network
networks-deleted = Network { $name } deleted
networks-notFoundTitle = Network not found
networks-goTo = Go to { $name }

## nodes

nodes-title = Nodes
nodes-subtitle = Devices in this network
nodes-add = Add node
nodes-searchPlaceholder = Search name, virtual IP or group
nodes-filterAll = All
nodes-filterOnline = Online
nodes-filterOffline = Offline
nodes-filterStatus = Filter by status
nodes-filter = Filter
nodes-filterGroups = Groups
nodes-filterRoles = Roles
nodes-filterPlatforms = Platforms
nodes-filterNoGroups = No other groups yet
nodes-activeFilters = Active filters
nodes-removeFilter = Remove filter: { $label }
nodes-chipGroup = Group: { $group }
nodes-chipRole = Role: { $role }
nodes-chipPlatform = Platform: { $platform }
nodes-chipSearch = Search: { $text }
nodes-clearAll = Clear all
nodes-colName = Name
nodes-colAddress = Virtual IP
nodes-colGroups = Groups
nodes-colSeen = Last seen
nodes-colVersion = Version
nodes-selectAll = Select all on this page
nodes-selectOne = Select { $name }
nodes-addGroups = Add to group
nodes-editGroupsOf = Edit groups of { $name }
nodes-never = Never connected
nodes-neverTip = Joined, but i3t run has not started yet
nodes-roleRelay = Relay
nodes-roleRelayAttached =
    { $n ->
        [0] No node relays through this node yet
       *[other] { $n ->
            [one] 1 node
           *[other] { $n } nodes
        } can relay through this node to reach others
    }
nodes-roleExit = Exit
nodes-noUdp = No UDP
nodes-noUdpTip = Reaches relays over TCP only; proxies with ice3proxy use it through this node
nodes-roleExitUsers =
    { $n ->
        [0] No node can reach the internet through this node yet
       *[other] { $n ->
            [one] 1 node
           *[other] { $n } nodes
        } can reach the internet through this node
    }
nodes-emptyTitle = No nodes yet
nodes-noMatches = No matching nodes
nodes-loadFailed = Couldn't load nodes
nodes-menuDetails = View details
nodes-menuRename = Rename…
nodes-menuGroups = Edit groups…
nodes-menuDelete = Delete…
nodes-selected = { $n } selected
nodes-batchAddGroup = Add to group…
nodes-batchRemoveGroup = Remove from group…
nodes-batchDelete = Delete…
nodes-batchCancel = Clear selection
nodes-batchAddTitle =
    Add { $n ->
        [one] 1 node
       *[other] { $n } nodes
    } to a group
nodes-batchRemoveTitle =
    Remove { $n ->
        [one] 1 node
       *[other] { $n } nodes
    } from a group
nodes-batchGroupLabel = Group
nodes-batchNotInGroups = The selected nodes are in no other group
nodes-batchRemoveNote = Access granted through this group ends and open connections close
nodes-batchAddSubmit = Add
nodes-batchRemoveSubmit = Remove
nodes-batchAdded =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    } added to { $group }
nodes-batchRemoved =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    } removed from { $group }
nodes-batchDeleteTitle =
    Delete { $n ->
        [one] 1 node
       *[other] { $n } nodes
    }?
nodes-batchDeleteBody = Keys are revoked and connections close. Related listeners, port forwards and pair settings are deleted. This can't be undone.
nodes-batchDeleteConfirm = Delete nodes
nodes-batchDeleted =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    } deleted
nodes-batchDeleteFailed = { $ok } deleted, { $failed } failed: { $reason }
nodes-renameTitle = Rename { $name }
nodes-renameLabel = New name
nodes-renameHint = References to the old name stop working
nodes-renameSubmit = Rename
nodes-renamed = Renamed to { $name }
nodes-rename = Rename
nodes-groupsTitle = Groups of { $name }
nodes-groupsHint = Changes apply immediately
nodes-groupsSaved = Groups updated
nodes-groupsDone = Done
nodes-deleteTitle = Delete node { $name }?
nodes-deleteLead = Its key is revoked and its connections close.
nodes-deleteRefs = Also deletes { $list }.
nodes-deleteRefsForwards =
    { $n ->
        [one] 1 port forward
       *[other] { $n } port forwards
    }
nodes-deleteRefsProxies =
    { $n ->
        [one] 1 proxy
       *[other] { $n } proxies
    }
nodes-deleteRefsPairs =
    { $n ->
        [one] 1 pair setting
       *[other] { $n } pair settings
    }
nodes-deleteCooldown = This can't be undone. { $ip } and { $name } stay reserved for { $days } days.
nodes-deleteConfirm = Delete node
nodes-deleted = Node { $name } deleted
nodes-issue-relayOffline = Relay enabled, but the node is offline
nodes-issue-exitOffline = Exit enabled, but the node is offline
nodes-issue-pinnedGone = Pinned relay no longer relays: { $names }
nodes-detail-notFoundTitle = Node not found
nodes-detail-backToList = Back to nodes
nodes-detail-loadFailed = Couldn't load node
nodes-detail-tabOverview = Overview
nodes-detail-tabRelay = Relay
nodes-detail-tabExit = Exit
nodes-detail-tabForward = Port forwarding
nodes-detail-tabRoutes = Routes
nodes-detail-more = More
nodes-detail-succeed = Replace offline node…
nodes-detail-info = Details
nodes-detail-hostname = Hostname
nodes-detail-hostnameNone = Not reported
nodes-detail-hostnameHint = The name was taken from the hostname at join and does not follow later changes
nodes-detail-fqdn = DNS name
nodes-detail-virtualIp = Virtual IP
nodes-detail-editIp = Change virtual IP
nodes-detail-key = Public key
nodes-detail-system = Operating system
nodes-detail-egressIp = Egress IP
nodes-detail-region = Region
nodes-detail-version = Version
nodes-detail-joined = Joined
nodes-detail-lastSeen = Last seen
nodes-detail-onlineNow = Online
nodes-detail-config = Config
nodes-detail-configSynced = Up to date (v{ $version })
nodes-detail-configPending = Node on v{ $acked }, latest v{ $current }
nodes-detail-configPendingOffline = Syncs when online
nodes-detail-configPendingOnline = Waiting for the node to confirm
nodes-detail-mappingVaries = Behind a NAT that blocks hole punching; connections to it go via relay
nodes-detail-mappingVariesNoRelay = Behind a NAT that blocks hole punching, and the network has no relay: other nodes may not reach it
nodes-detail-groups = Groups
nodes-detail-groupsDesc = Use groups to control what this node can reach and what can reach it
nodes-detail-advanced = Advanced
nodes-detail-vnet-title = Virtual network
nodes-detail-vnet-state-installed = Ready
nodes-detail-vnet-state-off = Off
nodes-detail-vnet-state-failed = Not installed
nodes-detail-vnet-state-unsupported = Unsupported
nodes-detail-vnet-state-unknown = Unknown
nodes-detail-vnet-unknownOffline = Shown once the node is online
nodes-detail-vnet-unknownWaiting = Waiting for the node to report
nodes-detail-vnet-unknownOld = This node's version doesn't report it
nodes-detail-vnet-offDesc = Turned off on the node: its programs can't reach other nodes by virtual IP or name. Proxies and port forwards still work
nodes-detail-vnet-unsupportedDesc = No virtual network on this platform. Proxies and port forwards still work
nodes-detail-vnet-failedDesc = Proxies and port forwards still work
nodes-detail-vnet-device = Device
nodes-detail-vnet-mtu = MTU
nodes-detail-vnet-mtuValue = { $bytes } bytes
nodes-detail-vnet-mtuHint = Run i3t set mtu <576–1500> on the node, then restart i3t
nodes-detail-vnet-cause = Cause
nodes-detail-vnet-names = Names
nodes-detail-vnet-namesResolved = Names work directly
nodes-detail-vnet-namesNoResolver = Names via i3t hosts
nodes-detail-vnet-namesNoResolverHint = No systemd-resolved on this machine: run i3t hosts --apply on the node to write names into hosts. Virtual IPs work as usual
nodes-detail-vnet-namesFailed = Name service not running: { $cause }
nodes-detail-vnet-traffic = Traffic
nodes-detail-vnet-sent = Sent { $bytes } ({ $packets } packets)
nodes-detail-vnet-received = Received { $bytes } ({ $packets } packets)
nodes-detail-vnet-dropped = Dropped packets
nodes-detail-vnet-drop-bad_source = bad source
nodes-detail-vnet-drop-bad_destination = bad destination
nodes-detail-vnet-drop-not_allowed = not allowed
nodes-detail-vnet-drop-unreachable = unreachable
nodes-detail-vnet-drop-malformed = malformed
nodes-detail-vnet-dropHint-bad_source = A peer sent packets whose source isn't its own virtual IP, or ICMP errors about someone else's packets
nodes-detail-vnet-dropHint-bad_destination = Packets addressed to someone other than this node
nodes-detail-vnet-dropHint-not_allowed = Peers tried to reach things they aren't allowed to
nodes-detail-vnet-dropHint-unreachable = Programs here tried nodes that are offline, have no virtual network, or cannot be reached
nodes-detail-vnet-dropHint-malformed = Unreadable packets, fragments that didn't reassemble, or fragments that shouldn't exist
nodes-detail-vnet-dropValue = { $label } { $count }
nodes-detail-vnet-howOff = Run i3t set network off on the node, then restart i3t
nodes-detail-vnet-howOn = Run i3t set network on on the node, then restart i3t
nodes-detail-vnet-causes-administrator = Must run as administrator
nodes-detail-vnet-causes-root = Must run as root
nodes-detail-vnet-causes-missing = Missing { $what }
nodes-detail-vnet-causes-noDevice = Cannot open /dev/net/tun (give the container this device): { $detail }
nodes-detail-vnet-causes-driverMissing = wintun.dll not found: { $path }
nodes-detail-vnet-causes-deviceFailed = Cannot create the device: { $detail }
nodes-detail-vnet-causes-programMissing = { $program } not found
nodes-detail-vnet-causes-programPackage-nft = nftables
nodes-detail-vnet-causes-programPackage-ip = iproute2
nodes-detail-vnet-causes-programMissingPackage = { $program } not found (install { $pkg })
nodes-detail-vnet-causes-commandFailed = { $program } failed: { $detail }
nodes-detail-vnet-causes-portInUse = { $address } is in use
nodes-detail-vnet-causes-bindFailed = Cannot bind { $address }: { $detail }
nodes-detail-vnet-causes-rangeInUse = The network's range overlaps { $what } on this machine
nodes-detail-vnet-causes-unknown = Unknown cause
nodes-detail-declaredReady = Declared, not enabled
nodes-detail-offlineNote = Node offline; applies when it comes online
nodes-detail-enabled = Enabled
nodes-detail-save = Save
nodes-detail-relayTitle = Relay
nodes-detail-relayDesc = Relays traffic for nodes that can't connect directly
nodes-detail-relaySwitch = Enable { $name } as relay
nodes-detail-relayUdp = UDP
nodes-detail-relayTcp = TCP
nodes-detail-relayBandwidth = Max { $mbps } Mbit/s
nodes-detail-relayUnlimited = Unlimited bandwidth
nodes-detail-relayAttachedTip = Counted from each node's latest report
nodes-detail-relayChecking = Testing from the controller…
nodes-detail-reachTitle = Reachability from the controller
nodes-detail-reachOk = { $protocol } { $addr }: reachable ({ $rtt })
nodes-detail-reachFail = { $protocol } { $addr }: unreachable ({ $error })
nodes-detail-reachSomeFail = For reference only: the relay is enabled and nodes may still reach it. Check the address, port and firewall.
nodes-detail-reachDismiss = Dismiss
nodes-detail-statAddress = Addresses
nodes-detail-relayConnectedTitle = Connected nodes
nodes-detail-relayRankTip = Each node keeps a few relays; the lowest-latency one is its preferred relay, which others use to reach it through a relay
nodes-detail-relayRankFirst = Preferred
nodes-detail-relayRankBackup = Backup
nodes-detail-statState = Status
nodes-detail-relayPairsTitle = Pairs relayed through { $name }
nodes-detail-relayPairsTip = From each node's latest route report, like the route matrix; direct pairs don't use a relay
nodes-detail-relayPairsNone = No pair goes through { $name } right now
nodes-detail-relayPairsMatrix = Route matrix
nodes-detail-relayBoth = both directions go through it
nodes-detail-relayOneWay = this direction goes through it
nodes-detail-relayLinksTitle = Links to other relays
nodes-detail-relayLinksTip = Latency, jitter and loss it measures to the other relays; paths over several relays are chosen by these. Asked fresh each time, not refreshed automatically
nodes-detail-relayLinksBackbone = Backbone matrix
nodes-detail-relayLinkDown = Unreachable
nodes-detail-relayVia = Via { $path }
nodes-detail-relayLinkStats = Jitter { $jitter } · loss { $loss }
nodes-detail-relayConnectedNone = No nodes connected yet
nodes-detail-relayPinnedTag = Pinned
nodes-detail-relayNotConnected = Not connected
nodes-detail-relayNoAddressYet = No address found yet
nodes-detail-relayDeclareBefore = If none of the found addresses can be reached (a port mapping at the provider or router), run on { $name }
nodes-detail-relayDeclareArg = address:port
nodes-detail-relayDeclareAfter = and restart i3t; the declared address is tried first.
nodes-detail-relayBandwidthEdit = Change the bandwidth limit
nodes-detail-relayBandwidthSaved = Bandwidth limit saved
nodes-detail-relayAddressLabel = Other nodes reach it at
nodes-detail-relayAddressAuto = Found automatically; nothing to fill in
nodes-detail-relayNoAddress = No address found yet: enable it once the node is online
nodes-detail-relayFormBandwidth = Bandwidth limit
nodes-detail-relayPortReminder = Allow UDP and TCP { $port } through the firewall
nodes-detail-relayEnable = Enable relay
nodes-detail-relayEnabledToast = Relay enabled on { $name }
nodes-detail-relayDisabledToast = Relay disabled on { $name }
nodes-detail-relayOffTitle = Disable relay on { $name }?
nodes-detail-relayOffOnly = { $name } is the only relay. Node pairs without a direct path become unreachable.
nodes-detail-relayOffAttached =
    { $n ->
        [one] 1 connected node moves
       *[other] { $n } connected nodes move
    } to another relay.
nodes-detail-relayOffPinned =
    { $n ->
        [one] 1 node is
       *[other] { $n } nodes are
    } pinned to it and will use other relays.
nodes-detail-relayOffGeneric = Connections relayed through it move to other relays.
nodes-detail-relayOffConfirm = Disable relay
nodes-detail-exitProxies =
    { $n ->
        [0] No proxy leaves through here yet
        [one] 1 proxy leaves through here
       *[other] { $n } proxies leave through here
    }
nodes-detail-exitTitle = Exit
nodes-detail-exitDesc = When on, proxies can leave through this node's network
nodes-detail-exitSwitch = Enable { $name } as exit
nodes-detail-exitPortsAny = Any port
nodes-detail-exitPorts = Ports { $ports }
nodes-detail-exitLanOn = LAN allowed
nodes-detail-exitLanOff = No LAN
nodes-detail-exitUpstream = Through chained proxy { $addr }
nodes-detail-exitQuota = Quota { $limit }/month (from day { $day })
nodes-detail-exitFamilyIpv4 = IPv4 only
nodes-detail-exitFamilyIpv6 = IPv6 only
nodes-detail-exitConnects = { $n } new connections/min
nodes-detail-exitFormPorts = Destination ports
nodes-detail-exitFormPortsLimited = Only these
nodes-detail-exitFormPortsAny = Any
nodes-detail-exitFormPortsHint = Applies to internet and company subnet traffic. Separate ports with commas or spaces.
nodes-detail-exitDns = Gateway DNS
nodes-detail-exitDnsHint = Leave blank to use the gateway’s system resolver, or enter a public IPv4 address or one within a company subnet.
nodes-detail-exitDnsLegacy = Legacy gateways require a public IPv4 resolver and port 53. Leave blank to keep client settings.
nodes-detail-exitInternet = Company gateway access
nodes-detail-exitInternetHint = Each group gets internet access and all company subnets. All grants access to the entire network. Enable forwarding on the gateway and avoid upstream proxies and IPv6-only mode.
nodes-detail-exitInterface = Public uplink
nodes-detail-exitInterfaceHint = Internet traffic uses only this interface. Clear groups, subnets, domains and DNS before deselecting it.
nodes-detail-exitNoInterfaces = No available interfaces reported. The saved selection stays in effect.
nodes-detail-exitMissingInterface = Not reported
nodes-detail-exitLocalInterface = Use local gateway settings
nodes-detail-exitNoInterface = Select an interface
nodes-detail-exitSubnets = Company subnets
nodes-detail-exitSubnetsHint = Enter private IPv4 subnets separated by commas. They must not overlap the overlay network.
nodes-detail-exitSubnetsInvalid = Enter a valid private IPv4 network address and prefix length.
nodes-detail-exitDomains = Company DNS suffixes
nodes-detail-exitDomainsHint = In subnets mode, these domains and their subdomains use company DNS. Separate entries with commas. Leave blank to keep local DNS.
nodes-detail-exitDomainsInvalid = Enter valid suffixes without wildcards or i3t domains.
nodes-detail-exitFormLan = Allow access to its LAN
nodes-detail-exitFormLanHint = Allow ordinary proxies to access directly connected LANs on any port. Company gateway access follows the group and subnet settings.
nodes-detail-exitFormQuota = Traffic quota
nodes-detail-exitFormQuotaHint = Both directions per period. When used up, new requests are refused and open flows are cut
nodes-detail-exitFormQuotaUnit = Quota unit
nodes-detail-exitFormResetDay = Period starts on day
nodes-detail-exitFormResetDayHint = Day 1–28 of the month, 00:00 UTC
nodes-detail-exitFormFamily = Internet address family
nodes-detail-exitFormFamilyAny = IPv4 and IPv6
nodes-detail-exitFormFamilyIpv4 = IPv4 only
nodes-detail-exitFormFamilyIpv6 = IPv6 only
nodes-detail-exitFormFamilyHint = Destinations of the other family are refused
nodes-detail-exitFormConnects = Connection rate
nodes-detail-exitFormConnectsUnit = per minute
nodes-detail-exitFormConnectsHint = New connections per node to one destination per minute; bursts allowed
nodes-detail-exitFormClass = Default QoS
nodes-detail-exitFormClassNone = Network default
nodes-detail-exitFormMore = Quota and limits
nodes-detail-exitFormUpstream = Upstream SOCKS5 proxy
nodes-detail-exitFormUpstreamHint = A proxy on this node, as host:port
nodes-detail-exitEnable = Enable exit
nodes-detail-exitEnabledToast = Exit enabled on { $name }
nodes-detail-exitSavedToast = Exit settings saved
nodes-detail-exitDisabledToast = Exit disabled on { $name }
nodes-detail-exitLanTitle = Allow LAN access through { $name }?
nodes-detail-exitLanBody = Nodes that can reach { $name } will reach any address and port on its LAN.
nodes-detail-exitLanConfirm = Allow LAN access
nodes-detail-exitOffTitle = Disable exit on { $name }?
nodes-detail-exitOffBody = Connections through it close. Listeners with it as fixed exit will fail.
nodes-detail-exitOffConfirm = Disable exit
nodes-detail-exitOffActive =
    { $n ->
        [one] 1 flow uses
       *[other] { $n } flows use
    } it right now.
nodes-detail-exitResetBefore = Resets on day
nodes-detail-exitResetAfter = each month
nodes-detail-exitUsageTitle = Usage
nodes-detail-exitUsersTitle = Nodes that can use it
nodes-detail-exitUsersRules = Access policies
nodes-detail-exitUsersNone = No node can reach it: add an access policy
nodes-detail-exitNotAllowed = No longer allowed
nodes-detail-exitPortsTitle = Port restriction
nodes-detail-exitPortsDesc = Restrict internet and company subnet traffic to the listed TCP and UDP ports. Proxy traffic to directly connected LANs remains unrestricted.
nodes-detail-exitPortsSwitch = Restrict the exit ports of { $name }
nodes-detail-exitPortsAdd = Add port
nodes-detail-exitPortsCommon = Common
nodes-detail-exitPortsRemove = Remove port { $port }
nodes-detail-exitPortsHelp = Press Enter, comma or space to add a port. Changes apply immediately.
nodes-detail-upstreamTitle = Chained proxy
nodes-detail-upstreamDesc = Hand traffic through this exit to another proxy on the same machine (such as Clash) and leave through it
nodes-detail-upstreamSwitch = Send traffic of { $name } through a chained proxy
nodes-detail-upstreamAddr = Chained proxy address
nodes-detail-upstreamAddrHint = The SOCKS5 port that proxy opens on the exit machine, as host:port, such as 127.0.0.1:7890 for Clash
nodes-detail-upstreamDiagUsers = Nodes using it
nodes-detail-upstreamDiagProxy = Chained proxy
nodes-detail-upstreamDiagSeesProxy = Sees the proxy's IP
nodes-detail-upstreamDiagOn = Websites see the proxy's IP, not this machine's
nodes-detail-forwardTitle = Port forward target
nodes-detail-forwardDesc = Services on this node or its LAN can be port forward targets
nodes-detail-forwardDeclared = Declared
nodes-detail-forwardNotDeclared = Not declared
nodes-detail-forwardSwitch = Allow { $name } as a port forward target
nodes-detail-forwardOnToast = { $name } can now be a port forward target
nodes-detail-forwardOffToast = { $name } is no longer a port forward target
nodes-detail-forwardOffTitle = Stop using { $name } as a port forward target?
nodes-detail-forwardOffBody =
    { $n ->
        [one] 1 port forward
       *[other] { $n } port forwards
    } pointing at it will pause; they stay configured and resume when you turn it back on.
nodes-detail-forwardOffConfirm = Turn off
nodes-detail-forwardPaused =
    { $n ->
        [one] 1 port forward points
       *[other] { $n } port forwards point
    } at it, paused now
nodes-detail-forwardCount =
    { $n ->
        [one] 1 port forward targets
       *[other] { $n } port forwards target
    } it
nodes-detail-rowBandwidth = Bandwidth
nodes-detail-withdrawnNote = If the node withdraws a declaration, its relay or exit is disabled and stays disabled after declaring again
nodes-detail-routingLabel = Routing mode
nodes-detail-routingInherit = Network default ({ $value })
nodes-detail-routingDirectFirst = Auto routing
nodes-detail-routingLowestCost = Lowest latency
nodes-detail-routingHint = Applies to outgoing traffic from this node. Auto routing favors direct paths when quality is similar. Lowest latency compares overall path costs.
nodes-detail-reachLabel = Path restriction
nodes-detail-reachInherit = Network default ({ $value })
nodes-detail-reachAny = Any
nodes-detail-reachDirectOnly = Direct only
nodes-detail-reachRelayOnly = Relay only
nodes-detail-reachHint = Direct only: never via relay; unreachable without a direct path. Relay only: never direct; its public address stays hidden.
nodes-detail-dialOutOnly = Outbound only
nodes-detail-dialOutOnlyHint = Accepts no incoming connections and skips hole punching; peers it can't reach go through a relay
nodes-detail-autoUpdate = Auto-update
nodes-detail-autoUpdateHint = Installs new versions when the node is idle
nodes-detail-autoUpdateGlobalOff = Auto-update is off for all nodes in settings.
nodes-detail-autoUpdateSettings = Update settings
nodes-detail-pinnedLabel = Pinned relays
nodes-detail-pinnedHint = Without a pin the node picks the lowest-latency relay. Up to { $max }.
nodes-detail-pinnedAuto = Automatic (lowest latency)
nodes-detail-pinnedSearch = Search relays
nodes-detail-pinnedNone = No relays in this network
nodes-detail-pinnedNotRelay = Not a relay
nodes-detail-settingSaved = Saved
nodes-detail-ipTitle = Change virtual IP of { $name }
nodes-detail-ipLabel = New virtual IP
nodes-detail-ipHint = A free address in { $cidr }
nodes-detail-ipWarning = Anything using the old address stops working, such as proxy usernames. Settings in the controller follow the node.
nodes-detail-ipSubmit = Change IP
nodes-detail-ipChanged = Virtual IP changed to { $ip }
nodes-detail-succeedTitle = Replace an offline node with { $name }
nodes-detail-succeedLabel = Node to replace
nodes-detail-succeedPlaceholder = Select an offline node
nodes-detail-succeedOnline = Online
nodes-detail-succeedInherits = { $successor } takes over { $predecessor }'s virtual IP, name and groups, and the port forwards, listeners and pair settings that point to it.
nodes-detail-succeedNotInherits = Relay and exit are not carried over; declare and enable them again on the new machine.
nodes-detail-succeedDeletes = { $predecessor } is then deleted and its key revoked. This can't be undone.
nodes-detail-succeedSubmit = Replace
nodes-detail-succeedConfirmTitle = Replace { $predecessor } with { $successor }?
nodes-detail-succeedConfirm = Replace and delete
nodes-detail-succeeded = Replaced; the node is now { $name }
nodes-detail-colSince = Active for
nodes-detail-colSinceTip = Since the controller saw this route take over; resets when the controller restarts
nodes-detail-rowStale = Data from { $age }
nodes-detail-routesOffline = Node offline
nodes-detail-routesEmpty = No routes yet
nodes-detail-routesLoadFailed = Couldn't load routes
nodes-detail-routesModeLabel = Routing mode
nodes-detail-routesColMode = Mode
nodes-detail-routesColVia = Next hop
nodes-detail-routesColNextHopIp = Next hop IP
nodes-detail-routesViaChain = Via { $chain }
nodes-detail-routesView = View
nodes-detail-routesViewTable = Table
nodes-detail-routesViewStar = Star
nodes-detail-routesStar = Routes from { $name }
nodes-detail-routesStarPeer = { $name }: { $how }
nodes-detail-routesColProtocol = Protocol
nodes-detail-routesColLength = Path length
nodes-detail-routesGroupNow = Now ({ $mode })
nodes-detail-routesDelta = { $delta } ms
nodes-detail-routesColOther = With { $mode }
nodes-detail-routesGroupOtherTip = Worked out from the candidate paths the node measures now; for reference only, a real switch also needs a large enough gain
nodes-detail-routesRecompute = Recompute { $mode }
nodes-detail-routesP2P = P2P
nodes-detail-routesRelay = Relay
nodes-detail-routesColTraffic = Traffic
nodes-detail-colPeer = Peer
nodes-detail-colPath = Path
nodes-detail-colRtt = Latency
nodes-detail-viaDirect = Direct
nodes-detail-viaRelay = Via { $names }
nodes-detail-viaNone = Unreachable
nodes-detail-rttUnknown = —
nodes-detail-routesOnTopology = Topology
nodes-detail-routesDiagnose = Diagnose
nodes-detail-nodeLog = Activity log
nodes-detail-relatedManage = Manage

## addNode

addNode-title = Add node
addNode-optionsTitle = Options
addNode-groupsLabel = Groups
addNode-groupsHint = Applied when the node joins
addNode-declareLabel = Declare
addNode-declareRelay = Can relay
addNode-declareRelayHint = A relay's port must be reachable by other nodes
addNode-declareExit = Can be an exit
addNode-declareNote = Declares only; enable it on the node page
addNode-ttlLabel = Token expires in
addNode-ttl1h = 1 hour
addNode-ttl24h = 24 hours
addNode-ttl7d = 7 days
addNode-ipLabel = Virtual IP
addNode-ipHint = Assigned automatically if empty
addNode-successorLabel = Replace offline node
addNode-successorClear = Clear
addNode-successorHint = For reinstalls: takes over the old node's IP, name, groups and settings; the old node is deleted
addNode-successorPlaceholder = Select an offline node
addNode-successorEmpty = No offline nodes
addNode-successorNoIp = Keeps the replaced node's virtual IP
addNode-lockedNote = Token created: groups, expiry, virtual IP and replacement are fixed
addNode-platformLabel = Platform
addNode-platform-linux_x86_64 = Linux x86_64
addNode-platform-linux_aarch64 = Linux ARM64
addNode-platform-macos_aarch64 = macOS (Apple silicon)
addNode-platform-macos_x86_64 = macOS (Intel)
addNode-platform-windows_x86_64 = Windows
addNode-step1 = Install i3t
addNode-step1Windows = Run in PowerShell, and run the next commands in the same folder
addNode-step1Releases = Download from releases
addNode-copyInstall = Copy
addNode-step2 = Create enrollment token
addNode-generate = Create token
addNode-generated = Created · single use · expires in { $remaining }
addNode-shownOnce = Not shown again after closing
addNode-regenerate = Regenerate
addNode-regenerateHint = Revokes the current token and creates a new one
addNode-regenerated = Token regenerated
addNode-revoke = Revoke
addNode-revokeHint = Invalidates the token; a machine holding it cannot join
addNode-revoked = Token revoked
addNode-step3 = Join and start
addNode-step3Join = Join the network
addNode-step3Run = Start
addNode-step3RunHint = Install as a system service to start at boot
addNode-tokenPlaceholder = <enrollment-token>
addNode-copyCommand = Copy command
addNode-copyToken = Copy token only
addNode-copyDisabled = Create a token first
addNode-joinCommandLabel = Join command
addNode-waiting = Waiting for the node to join…
addNode-stuck = Not joining?
addNode-stuckCommand = Check the command output; copy the token in full
addNode-stuckController = Check that the machine can reach the controller at
addNode-stuckToken = The token may have expired or been revoked
addNode-joined = { $name } joined · { $ip }
addNode-joinedHostname = Hostname { $hostname }
addNode-joinedHint = Goes online once started
addNode-viewNode = View node
addNode-addAnother = Add another
addNode-expired = Token expired
addNode-gone = Token revoked
addNode-done = Done
addNode-closeWhileWaitingTitle = Close while the token is unused?
addNode-closeWhileWaitingBody = The token won't be shown again. A copied command still works until it expires; revoke the token first if you won't use it.
addNode-closeWhileWaitingConfirm = Close
addNode-closeWhileWaitingCancel = Keep waiting

## groups

groups-title = Groups
groups-subtitle = Access policies apply between groups
groups-create = Create group
groups-loadFailed = Couldn't load groups
groups-colName = Name
groups-colNodes = Nodes
groups-colRules = Policies
groups-searchPlaceholder = Search groups
groups-noMatch = No matching groups
groups-builtin = Built-in
groups-builtinTip = Contains every node; can't be renamed or deleted
groups-membersOf = Members of { $name }
groups-allMembers = Every node is in All
groups-noMembers = No nodes
groups-addMember = Add node
groups-addMemberTo = Add node to { $name }
groups-noCandidates = Every node is in this group
groups-removeMember = Remove { $node } from { $group }
groups-added = { $node } added to { $group }
groups-removed = { $node } removed from { $group }
groups-menuMembers = Manage members…
groups-rulesOf = Policies using { $name }
groups-noRules = No policies
groups-menuRename = Rename…
groups-menuDelete = Delete…
groups-nameLabel = Name
groups-createTitle = Create group
groups-createSubmit = Create group
groups-created = Group { $name } created
groups-renameTitle = Rename { $name }
groups-renameSubmit = Rename
groups-renamed = Group { $from } renamed to { $to }
groups-deleteTitle = Delete group { $name }?
groups-deleteImpactNodes =
    It is removed from { $nodes ->
        [one] 1 node
       *[other] { $nodes } nodes
    }.
groups-deleteImpactRules =
    { $rules ->
        [one] 1 rule that uses it is
       *[other] { $rules } rules that use it are
    } deleted, and the access they grant ends.
groups-deleteImpactBoth =
    It is removed from { $nodes ->
        [one] 1 node
       *[other] { $nodes } nodes
    }. { $rules ->
        [one] 1 rule that uses it is
       *[other] { $rules } rules that use it are
    } deleted, and the access they grant ends.
groups-deleteConfirm = Delete group
groups-deleted = Group { $name } deleted
groups-focusMissing = Group #{ $id } has been deleted
groups-picker-pickOne = Select a group
groups-picker-search = Search groups
groups-picker-options = Groups
groups-picker-remove = Remove group { $group }
groups-picker-allTip = Every node is in All; it can't be removed
groups-picker-noneFound = No matching groups
groups-picker-noGroups = No other groups yet
groups-picker-nodes =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    }
groups-picker-manage = Manage groups

## rules

rules-bothSr = to and from
rules-oneWaySr = to

## access

access-title = Policies
access-subtitle = Decide which nodes can reach each other with groups and policies
access-check = Check access
access-newRule = Create policy
access-loadFailed = Couldn't load policies
access-viewLabel = View
access-viewList = List
access-viewGraph = Graph
access-searchPlaceholder = Search policy name or group
access-noMatch = No matching policies
access-clearGroupFilter = Stop filtering by group { $group }
access-colName = Name
access-colEnabled = Active
access-colSource = Sources
access-colDirection = Direction
access-colTarget = Destinations
access-unnamed = Unnamed
access-directionBoth = Both ways
access-directionOneWay = One way
access-members =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    }
access-unconnectedNotice =
    { $n ->
        [one] 1 node is
       *[other] { $n } nodes are
    } not connected by any policy: { $names }
access-ruleSwitch = Enable policy { $label }
access-ruleActions = Actions for policy { $label }
access-defaultBadge = Default
access-defaultTip = Comes with every new network and connects all nodes
access-allOpenNotice = While All ⇄ All is enabled, other policies restrict nothing
access-emptyTitle = No policies, so nodes can't reach each other
access-restoreDefault = Restore All ⇄ All
access-restored = All ⇄ All restored
access-menuEdit = Edit…
access-menuDelete = Delete…
access-enabledToast = Policy { $label } enabled
access-disabledToast = Policy { $label } disabled
access-deletedToast = Policy { $label } deleted
access-disableTitle = Disable policy { $label }?
access-deleteTitle = Delete policy { $label }?
access-lossBody =
    { $pairs ->
        [one] 1 node pair
       *[other] { $pairs } node pairs
    } lose access. Open connections close.
access-lossAll = No node can reach another afterwards. Open connections close.
access-disableConfirm = Disable policy
access-deleteConfirm = Delete policy
access-dialog-createTitle = Create policy
access-dialog-editTitle = Edit policy
access-dialog-srcLabel = Group a
access-dialog-dstLabel = Group b
access-dialog-directionLabel = Direction
access-dialog-both = Both ways
access-dialog-oneWay = a → b only
access-dialog-nodesOf =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    } in { $group }
access-dialog-nodesOfAll =
    all { $n ->
        [one] 1 node
       *[other] { $n } nodes
    }
access-dialog-sentenceBoth = { $a } and { $b } can reach each other
access-dialog-sentenceSame = { $a } can reach each other
access-dialog-sentenceOneWay = { $a } can reach { $b }, not the reverse
access-dialog-oneWayNote = One way limits who opens connections; data on them flows both ways
access-dialog-impactGain =
    { $pairs ->
        [one] 1 node pair
       *[other] { $pairs } node pairs
    } gain access
access-dialog-impactLoss =
    { $pairs ->
        [one] 1 node pair
       *[other] { $pairs } node pairs
    } lose access; open connections close
access-dialog-impactBoth =
    { $gain ->
        [one] 1 node pair
       *[other] { $gain } node pairs
    } gain access, { $loss } lose it; open connections close
access-dialog-impactNone = No change in access
access-dialog-impactDisabled = Disabled: no effect
access-dialog-emptyGroup = This group has no nodes yet, so the policy has no effect
access-dialog-duplicate = Same as policy { $label }
access-dialog-nameLabel = Name
access-dialog-enabledLabel = Enabled
access-dialog-submitCreate = Create policy
access-dialog-submitEdit = Save
access-dialog-created = Policy { $label } created
access-dialog-saved = Policy { $label } saved
access-dialog-groupRequired = Select a group
access-graph-title = Graph
access-graph-viewLabel = View
access-graph-byGroup = By group
access-graph-byNode = By node
access-graph-edgeHint = Click a line to highlight its policy; double-click to edit it
access-graph-members =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    }
access-graph-online = { $n } online
access-graph-columnSource = Sources
access-graph-columnTarget = Destinations
access-graph-unusedGroups = Groups without policies: { $names }
access-graph-groupNodeLabel =
    Group { $group }, { $n ->
        [one] 1 node
       *[other] { $n } nodes
    }
access-graph-edgeLabel = Policy { $label } ({ $state })
access-graph-edgeEnabled = enabled
access-graph-edgeDisabled = disabled
access-graph-legendBoth = Both ways
access-graph-legendOneWay = One way
access-graph-legendDisabled = Disabled
access-graph-unacked = { $names }: new policies not applied yet, previous policies still in force
access-graph-unackedBadge =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    } pending
access-graph-loadFailed = Couldn't load the graph
access-graph-nodePick = Select a node
access-graph-nodePickLabel = Node
access-graph-reachableBy = Reached by ({ $n })
access-graph-canReach = Can reach ({ $n })
access-graph-nobody = None
access-graph-more = { $n } more
access-graph-focusLabel = Selected node { $name }
access-graph-peerLabel = { $name }, allowed by { $rules }
access-graph-nodePending = This node has not applied the new policies yet; previous policies still in force
access-graph-canvasGroup = Graph by group
access-graph-canvasNode = Graph by node
access-graph-flow-nodeDefault = Press Enter or Space to select, arrow keys to move, Escape to cancel
access-graph-flow-nodeKeyboardDisabled = Press Enter or Space to select, Escape to cancel
access-graph-flow-nodeMoved = Moved { $direction } to { $x }, { $y }
access-graph-flow-directions-up = up
access-graph-flow-directions-down = down
access-graph-flow-directions-left = left
access-graph-flow-directions-right = right
access-graph-flow-edgeDefault = Press Enter or Space to select, Escape to cancel
access-graph-flow-controls = Zoom
access-graph-flow-zoomIn = Zoom in
access-graph-flow-zoomOut = Zoom out
access-graph-flow-fitView = Fit to view
access-graph-flow-interactive = Lock canvas
access-graph-flow-minimap = Mini map
access-graph-flow-handle = Handle
access-checker-title = Check access
access-checker-from = From
access-checker-to = To
access-checker-swap = Swap
access-checker-pickTwo = Select two nodes
access-checker-same = Select two different nodes
access-checker-direction = { $from } → { $to }
access-checker-allowed = Allowed
access-checker-denied = Denied
access-checker-byRules = by { $labels }
access-checker-noRule = No enabled policy allows it
access-checker-groupsOf = { $node } groups: { $groups }
access-checker-noGroups = All only
access-checker-createRule = Create policy
access-checker-loadFailed = Couldn't check

## overview

overview-title = Overview
overview-loadFailed = Couldn't load overview
overview-statusOk = No issues
overview-statusAllOffline = All nodes offline
overview-statusIssues =
    { $n ->
        [one] 1 issue
       *[other] { $n } issues
    }
overview-attention = Issues
overview-howToFix = How to fix
overview-hideFix = Hide
overview-view = View
overview-viewNode = View node
overview-viewRules = View policies
overview-viewRoutes = View routes
overview-unreachableNoRelay = { $a } ⇄ { $b } unreachable: no relay in the network
overview-unreachableWithRelay = { $a } ⇄ { $b } unreachable
overview-fix-optionA = Enable relay on a node with a public address
overview-fix-optionB = Or add a node with a public address and declare it can relay
overview-fix-goNodes = Go to nodes
overview-fix-addNode = Add node
overview-relayOffline = Relay { $name } offline
overview-exitOffline = Exit { $name } offline
overview-forwardBlocked = Port forward { $name }: { LOWER_FIRST($state) }
overview-proxyBroken = Proxy { $name }: { LOWER_FIRST($state) }
overview-quotaNearly = Exit { $name }: { $percent }% of quota used
overview-quotaExhausted = Exit { $name }: quota used up
overview-exitDegraded = Exit { $name }: { LOWER_FIRST($state) }
overview-map-canvas = Access map
overview-map-view = View
overview-map-byNode = Node
overview-map-byGroup = Group
overview-map-pickNode = Switch node
overview-map-pickGroup = Switch group
overview-map-members =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    }
overview-map-both = Both ways
overview-map-oneWay = One way
overview-map-disabled = Disabled
overview-map-noRules = No policies apply
overview-map-ruleLabel = Policy { $rule }: { $how }
overview-map-flowBoth = { $a } and { $b } can reach each other
overview-map-flowOut = { $a } can reach { $b }
overview-map-flowIn = { $b } can reach { $a }
overview-map-groupLabel =
    Group { $group }, { $n ->
        [one] 1 node
       *[other] { $n } nodes
    }, view this group
overview-map-loadFailed = Couldn't load the access map
overview-guide-title = Connect the first two nodes
overview-guide-step1 = Add the first node
overview-guide-step2 = Add the second node
overview-guide-step3 = Check the connection
overview-guide-done = Done
overview-guide-current = Current step
overview-guide-step2Tip = On a machine with a public address, select "{ $option }"
overview-guide-step3Body = When both are online, this page becomes the overview
overview-guide-live = Live
overview-guide-slotFirst = First node
overview-guide-slotSecond = Second node
overview-guide-waiting = Waiting to join…
overview-guide-notYet = After step 1
overview-guide-joinedOnline = Online
overview-guide-joinedOffline = Joined, not online yet

## exits

exits-usersTip = Nodes that can reach this node can use it as an exit
exits-goNodes = View nodes
exits-health-ok = Healthy
exits-health-degraded = Degraded
exits-health-unknown = Unknown
exits-health-offline = Offline
exits-health-draining = Draining
exits-health-okDetail =
    { $requests ->
        [one] 1 request
       *[other] { $requests } requests
    } in 5 min, { $failures ->
        [one] 1 exit failure
       *[other] { $failures } exit failures
    }
exits-health-degradedDetail =
    { $failures } of { $requests ->
        [one] 1 request
       *[other] { $requests } requests
    } in 5 min failed at the exit (DNS or internal error)
exits-health-unknownDetail = No requests in 5 min
exits-health-offlineDetail = Connections through this exit fail
exits-health-drainingDetail =
    Not accepting new flows; { $active ->
        [one] 1 flow
       *[other] { $active } flows
    } still active
exits-health-degradedShort = { $failures }/{ $requests } failed in 5 min
exits-health-rule = Counts only failures at the exit, not target errors or refused requests
exits-quotaResets = Resets { $day }
exits-quotaLabel = Traffic quota of { $name }
exits-usageTraffic = Since start
exits-usageNone = No data yet
exits-usageNoneHint = Exits report every 10 s
exits-usageTip = ↑ to targets, ↓ from targets, since the exit started
exits-rowTraffic = Traffic
exits-rowRequests = Requests
exits-rowActive = Active
exits-rowFailedTarget = Target failures
exits-rowRefused = Refused
exits-rowRefusedHint = Access policies, egress policy, draining, quota, connection budget or concurrency limit
exits-rowFailedExit = Exit failures
exits-rowAborted = Aborted
exits-rowAge = Reported
exits-hold-title = Company exit grants paused
exits-hold-body = Node { $name } confirmed an exit grant the controller has no record of, so the database may have been restored from an older backup. The backup may contain grants that were later revoked or forwarding scopes that were later narrowed, so this network’s exit grants are not being sent: clients keep blocking direct egress and gateways do not forward. Review each exit’s groups, subnets, ports and DNS, then confirm.
exits-hold-detected = Detected { $age }
exits-hold-resume = Confirm and resume
exits-hold-resumeTitle = Resume company exit grants for { $name }?
exits-hold-resumeBody = Company exit grants will be sent to all nodes with the current settings. Review each exit’s settings first.
exits-hold-resumeConfirm = Resume grants
exits-hold-resumed = Company exit grants resumed

exits-split-title = Split routing
exits-split-notice = You can manage and preview rules on the controller. Nodes still use their existing exit settings and do not apply these rules yet.
exits-split-loadFailed = Could not load routing rules
exits-split-revision = Rule version { $n }
exits-split-baseRevision = Draft based on version { $n }
exits-split-conflict = The saved rules have changed. Your draft is still here. Copy any changes you want to keep before reloading.
exits-split-reload = Reload rules
exits-split-discardAndReload = Discard draft and reload
exits-split-previewChanged = The rules have changed. Review the latest rules and check again.
exits-split-nodesChanged = The source node or gateway has changed. Review the latest state and check again.
exits-split-order = The first matching rule wins. Mesh destinations stay on the mesh. If the selected gateway is unavailable, the rule blocks traffic.
exits-split-empty = No rules. Existing exit settings apply.
exits-split-add = Add rule
exits-split-clear = Clear rules
exits-split-rule = Rule { $n }
exits-split-up = Move up
exits-split-down = Move down
exits-split-match = Match
exits-split-cidr = IPv4 CIDR
exits-split-domain = Domain
exits-split-application = Application ID
exits-split-otherwise = All other traffic
exits-split-action = Action
exits-split-gateways = Gateways
exits-split-direct = Direct
exits-split-block = Block
exits-split-gateway = Via gateway
exits-split-mesh = Mesh destination
exits-split-legacy = Existing exit settings
exits-split-reason-unavailable = Gateway unavailable
exits-split-reason-unauthorized = Not authorized
exits-split-reason-offline = Gateway offline
exits-split-reason-no_vnet = Virtual adapter unavailable
exits-split-preview = Preview saved rules
exits-split-beforePreview = Save your changes to preview the result.
exits-split-source = Source node
exits-split-via = Traffic source
exits-split-vnet = Virtual adapter
exits-split-proxy = Proxy
exits-split-target = Target IPv4 or domain
exits-split-check = Check

## forwards

forwards-title = Port forwards
forwards-subtitle = Forward a port on one node to another node
forwards-create = Create forward
forwards-loadFailed = Couldn't load port forwards
forwards-colStatus = Status
forwards-colName = Name
forwards-colListen = Listen
forwards-colTarget = Target
forwards-colEnabled = Enabled
forwards-colUse = Usage
forwards-picked = Auto port { $port }
forwards-pickedPending = Waiting for a port
forwards-pickedHint = Set to 0: the node picks a free port and keeps it across restarts
forwards-focusMissing = Forward #{ $id } was deleted
forwards-unnamed = Unnamed
forwards-toggle = Enable forward { $name }
forwards-toggleBlocked = Target node hasn't declared it; can't enable
forwards-status-active = Active
forwards-status-activeDetail = Deployed; both ends online
forwards-status-disabled = Disabled
forwards-status-targetNotDeclared = Target not declared
forwards-status-targetNotDeclaredDetail = { $target } hasn't declared it can be a forward target
forwards-status-targetOff = Target off
forwards-status-targetOffDetail = Port forwarding is off on { $target }; resumes when it's on
forwards-status-unknown = Unknown
forwards-status-accessDenied = Blocked by policies
forwards-status-accessDeniedDetail = { $listen } is not allowed to reach { $target }
forwards-status-targetNotAllowed = Target not allowed
forwards-status-targetNotAllowedDetail = The target is a cloud metadata address or inside the network's range; not deployed
forwards-status-listenerOffline = Listen node offline
forwards-status-listenerOfflineDetail = Resumes when { $listen } is online
forwards-status-targetOffline = Target offline
forwards-status-targetOfflineDetail = Resumes when { $target } is online
forwards-statusCaveat = Status updates every 10 s; whether the target accepts connections isn't checked
forwards-menuEdit = Edit…
forwards-menuCopy = Copy address
forwards-menuDelete = Delete…
forwards-addressCopied = Address copied
forwards-enabledToast = Forward { $name } enabled
forwards-disabledToast = Forward { $name } disabled
forwards-deleteTitle = Delete forward { $name }?
forwards-deleteBody = { $listen } stops listening on { $bind }; its connections close.
forwards-deleteActive =
    { $n ->
        [one] 1 connection is
       *[other] { $n } connections are
    } open now.
forwards-deleteConfirm = Delete forward
forwards-deleted = Forward { $name } deleted
forwards-emptyTitle = No port forwards yet
forwards-emptyBody = Connecting to the port on the listen node reaches the service on the target node
forwards-flow-device = Device
forwards-flow-listen = Listen node
forwards-flow-target = Target node
forwards-flow-service = Service
forwards-emptyNoNodes = The network has no nodes yet
forwards-noTargets = No node can be a forward target
forwards-noTargetsSwitchBody = Turn on the switch in the target node's Port forwarding tab.
forwards-noTargetsBody = On the target node, run this, then restart i3t:
forwards-dialog-createTitle = Create forward
forwards-dialog-editTitle = Edit forward { $name }
forwards-dialog-listenSide = Listen
forwards-dialog-targetSide = Target
forwards-dialog-node = Node
forwards-dialog-who = Reachable by
forwards-dialog-whoSelf = This node only
forwards-dialog-whoSelfDesc = 127.0.0.1: only programs on this node can use it
forwards-dialog-whoMesh = Mesh nodes
forwards-dialog-whoMeshDesc = Virtual IP { $ip }; access policies apply
forwards-dialog-whoMeshDescNoNode = Virtual IP; access policies apply
forwards-dialog-whoOpen = LAN or internet
forwards-dialog-openWarning = No authentication: anyone who can reach this port can use it
forwards-dialog-address = Listen address
forwards-dialog-addressHint = 0.0.0.0 means all addresses
forwards-dialog-allowFrom = Allowed sources
forwards-dialog-allowFromHint = One range per line; empty allows any
forwards-dialog-port = Port
forwards-dialog-portPlaceholder = Auto
forwards-dialog-portMeshRequired = Required when listening on the virtual IP
forwards-dialog-classLabel = QoS
forwards-dialog-protocol = Protocol
forwards-dialog-tcp = TCP
forwards-dialog-udp = UDP
forwards-dialog-targetOff = { $name } is not allowed as a port forward target yet; the forward will be created disabled
forwards-dialog-targetTurnOn = Allow
forwards-dialog-targetHowTo = { $name } hasn't declared it; the forward is created disabled
forwards-dialog-targetAddress = Address
forwards-dialog-targetSelf = Target node itself
forwards-dialog-targetLan = Another machine on its LAN
forwards-dialog-targetIp = IP address
forwards-dialog-targetPort = Port
forwards-dialog-name = Name
forwards-dialog-checkAllowed = { $listen } can reach { $target } ({ $rules })
forwards-dialog-checkDenied = { $listen } can't reach { $target }; the forward won't work
forwards-dialog-submitCreate = Create forward
forwards-dialog-submitEdit = Save
forwards-dialog-created = Forward created: { $listen } { $bind }
forwards-dialog-createdPicked = Forward created; waiting for { $listen } to pick a port
forwards-dialog-createdDisabled = Forward created (disabled)
forwards-dialog-saved = Forward saved
forwards-dialog-arrow = forwards to

## listen

listen-pending = Waiting for report
listen-pendingDetail = Sent to { $node }; waiting for its report
listen-offline = Node offline
listen-offlineDetail = Updates when { $node } is online
listen-listening = Listening
listen-virtual = Virtual IP
listen-virtualDetail = Other nodes can use it; the node's virtual network isn't installed, so the OS has no such port yet
listen-portInUse = Port in use
listen-portInUseDetail = Port { $port } on { $node } is in use; retrying every 10 s
listen-failed = Bind failed
listen-failedDetail = { $node } can't bind { $bind }; retrying every 10 s
listen-unsupported = Unsupported
listen-unsupportedDetail = { $node } doesn't support this configuration
listen-unknown = Unknown
listen-unknownDetail = Unknown state reported by the node
listen-connections =
    { $n ->
        [one] 1 connection
       *[other] { $n } connections
    }
listen-sessions =
    { $n ->
        [one] 1 session
       *[other] { $n } sessions
    }
listen-trafficTip = ↑ from clients, ↓ to clients, since the node started
listen-builtin = Built-in
listen-builtinTip = Opened by the node from its own config.toml, for local programs only; change it on that node

## serviceClass

serviceClass-auto = Auto
serviceClass-interactive = Low latency
serviceClass-reliable = No loss
serviceClass-bulk = Background
serviceClass-autoDesc = Small requests first; big downloads yield; nothing dropped
serviceClass-interactiveDesc = Lowest latency; stale UDP packets are dropped
serviceClass-reliableDesc = Not even a UDP packet is lost; latency second
serviceClass-bulkDesc = Yields to other traffic; throughput first
serviceClass-inheritNetwork = Network default ({ $value })
serviceClass-value = QoS { $name }

## pairs

pairs-title = Node pairs
pairs-subtitle = The connection between every two nodes: keep alive and congestion control; pairs without settings use the defaults
pairs-loadFailed = Couldn't load node pairs
pairs-colPair = Pair
pairs-colKeepAlive = Keep alive
pairs-keepAliveHint = Stays connected when idle (by default it closes after 5 idle minutes)
pairs-toggle = Keep alive between { $a } and { $b }
pairs-on = { $a } ⇄ { $b }: keep alive on
pairs-off = { $a } ⇄ { $b }: keep alive off
pairs-colCongestion = Congestion control
pairs-congestionTip = How fast the connection between this pair sends: proxies, port forwards and virtual network packets all travel on it. BBR does not treat random loss as congestion; CUBIC slows down on every loss. Applies to connections opened afterwards
pairs-congestion-default = Default (BBR)
pairs-congestion-bbr = BBR
pairs-congestion-cubic = CUBIC
pairs-congestionSelect = Congestion control between { $a } and { $b }
pairs-congestionChanged = { $a } ⇄ { $b }: congestion control { $value }
pairs-colSetting = Settings
pairs-settingDefault = Default
pairs-settingCustom = Custom
pairs-remove = Reset to default
pairs-removeFor = Reset { $a } ⇄ { $b } to default
pairs-removed = { $a } ⇄ { $b } reset to default
pairs-emptyTitle = Needs at least two nodes
pairs-defaultNote = Defaults: no keep alive, and the node's default congestion control (BBR)
pairs-searchPlaceholder = Search nodes
pairs-showLabel = Show
pairs-showAll = All
pairs-showCustom = With settings
pairs-noMatches = No node pairs match

## settings

settings-title = Settings
settings-subtitle = Sign-in, MCP tokens, node updates and activity log
settings-tabsLabel = Settings sections
settings-tabSession = Sign-in
settings-tabMcp = MCP tokens
settings-tabLog = Activity log
settings-tabAbout = About
settings-session-title = Admin token
settings-session-stored = The token is kept in this browser until sign-out
settings-session-tabOnly = The token is kept for this tab only; closing it signs you out
settings-session-signOut = Sign out
settings-session-resetTitle = Reset admin token
settings-session-resetService = Run on the machine the controller is on. The new token is printed in the terminal; the old one stops working.
settings-mcp-endpointTitle = MCP endpoint
settings-mcp-endpointBody = The controller has a built-in MCP server. AI agents (Claude Code, Codex, Cursor and the like) connect to this address with an MCP token; its scopes decide what it may do.
settings-mcp-title = MCP tokens
settings-mcp-body = A token is shown only once, when it is issued. After revoking, its next call is refused.
settings-mcp-issue = Issue token
settings-mcp-loadFailed = Couldn't load MCP tokens
settings-mcp-emptyTitle = No MCP tokens yet
settings-mcp-emptyBody = Issue a token and give it to the agent that will connect
settings-mcp-colName = Name
settings-mcp-colState = State
settings-mcp-colScopes = Scopes
settings-mcp-colNetwork = Network
settings-mcp-colExpires = Expires
settings-mcp-state-active = Active
settings-mcp-state-expired = Expired
settings-mcp-state-revoked = Revoked
settings-mcp-revokedAt = Revoked { $time }
settings-mcp-anyNetwork = Any network
settings-mcp-networkGone = Network #{ $id }
settings-mcp-remaining = { $remaining } left
settings-mcp-scopeNames-read = Read-only
settings-mcp-scopeNames-nodes_enroll = Add nodes
settings-mcp-scopeNames-nodes_write = Manage nodes
settings-mcp-scopeNames-config_write = Change configuration
settings-mcp-scopeNames-tests_run = Run tests
settings-mcp-scopeNames-updates_write = Node updates
settings-mcp-scopeNames-networks_write = Manage networks
settings-mcp-scopeHints-read = View status, networks, nodes, routes and paths, exits, access checks, test results, statistics, the activity log and all configuration (proxies without passwords)
settings-mcp-scopeHints-nodes_enroll = Create, list and revoke enrollment tokens; see which node joined with one
settings-mcp-scopeHints-nodes_write = Change and delete nodes, replace nodes, switch relays and exits on and off
settings-mcp-scopeHints-config_write = Groups and members, policies, proxies, port forwards, node-pair settings
settings-mcp-scopeHints-tests_run = Start and cancel tests
settings-mcp-scopeHints-updates_write = Change update settings, check for updates, order node updates
settings-mcp-scopeHints-networks_write = Create, change and delete networks
settings-mcp-scopeTip = { $name }: { $hint }
settings-mcp-revoke = Revoke
settings-mcp-revokeFor = Revoke { $name }
settings-mcp-revokeTitle = Revoke MCP token { $name }?
settings-mcp-revokeBody = The agent using it is refused on its next call. This can't be undone; issue a new token instead.
settings-mcp-revokeConfirm = Revoke token
settings-mcp-revoked = MCP token { $name } revoked
settings-mcp-dialog-title = Issue MCP token
settings-mcp-dialog-submit = Issue
settings-mcp-dialog-name = Name
settings-mcp-dialog-nameHint = Who it is for. Recorded with every change it makes
settings-mcp-dialog-namePlaceholder = claude-code
settings-mcp-dialog-network = Network
settings-mcp-dialog-networkHint = With a network chosen, the token sees and changes only that network
settings-mcp-dialog-scopes = Scopes
settings-mcp-dialog-globalOnly = Acts on the whole controller; only for tokens not limited to a network
settings-mcp-dialog-lifetime = Expires in
settings-mcp-dialog-lifetimeHint = At most { $days } days; issue a new token after it expires
settings-mcp-issued-title = MCP token issued
settings-mcp-issued-summary = { $name } · scopes { $scopes } · network { $network } only · expires { $expires }
settings-mcp-issued-summaryAnyNetwork = { $name } · scopes { $scopes } · any network · expires { $expires }
settings-mcp-issued-token = Token
settings-mcp-issued-copyToken = Copy token
settings-mcp-issued-shownOnce = Shown only once; it cannot be viewed again after closing
settings-mcp-issued-claude = Add to Claude Code
settings-mcp-issued-copyCommand = Copy command
settings-mcp-issued-otherClients = Other clients: URL { $endpoint }, header Authorization: Bearer <token>
settings-mcp-errors-nameMalformed = At most { $max } characters, no control characters
settings-mcp-errors-scopesEmpty = Select at least one scope
settings-mcp-errors-scopesGlobal = Node updates and Manage networks act on the whole controller and cannot go to a token limited to one network
settings-mcp-errors-scopesUnknown = The controller does not know one of the scopes
settings-mcp-errors-networkGone = Network not found
settings-mcp-errors-lifetime = At most { $days } days
settings-log-title = Activity log
settings-log-loadFailed = Couldn't load the activity log
settings-log-colTime = Time
settings-log-colNetwork = Network
settings-log-colEvent = Action
settings-log-global = Global
settings-log-deletedNetwork = #{ $id } (deleted)
settings-log-searchPlaceholder = Search entries
settings-log-filterNetwork = Filter by network
settings-log-allNetworks = All networks
settings-log-filterAction = Filter by action
settings-log-allActions = All actions
settings-log-kindAll = { $kind }: all
settings-log-refChip = Object: { $label }
settings-log-refRemove = Remove filter: { $label }
settings-log-filterByRef = Only { $label }
settings-log-refLabels-network = Network #{ $id }
settings-log-refLabels-networkNamed = Network { $name }
settings-log-refLabels-node = Node #{ $id }
settings-log-refLabels-nodeNamed = Node { $name }
settings-log-refLabels-group = Group #{ $id }
settings-log-refLabels-token = Token #{ $id }
settings-log-refLabels-rule = Policy #{ $id }
settings-log-refLabels-credential = Credential #{ $id }
settings-log-refLabels-proxy = Proxy #{ $id }
settings-log-refLabels-forward = Forward #{ $id }
settings-log-refsLabel = Related objects
settings-log-actor-mcp = MCP token { $name }
settings-log-actor-jti = JTI { $jti }
settings-log-kinds-admin = Admin token
settings-log-kinds-mcp = MCP token
settings-log-kinds-network = Network
settings-log-kinds-node = Node
settings-log-kinds-token = Enrollment token
settings-log-kinds-rule = Policy
settings-log-kinds-credential = Credential
settings-log-kinds-proxy = Proxy
settings-log-kinds-forward = Port forward
settings-log-kinds-pair = Node pair
settings-log-kinds-group = Group
settings-log-kinds-update = Node update
settings-log-actions-admin_token = Admin token reset
settings-log-actions-mcp_token_create = MCP token issued
settings-log-actions-mcp_token_revoke = MCP token revoked
settings-log-actions-mcp_key_rotate = MCP signing key changed
settings-log-actions-network_create = Network created
settings-log-actions-network_update = Network updated
settings-log-actions-network_delete = Network deleted
settings-log-actions-network_exit_hold = Exit grants paused (database older than a node)
settings-log-actions-network_exit_confirm = Exit grants confirmed and resumed
settings-log-actions-network_split_routes_update = Split routing updated
settings-log-actions-node_enroll = Node joined
settings-log-actions-node_update = Node updated
settings-log-actions-node_delete = Node deleted
settings-log-actions-node_succeed = Node replaced
settings-log-actions-node_relay_enable = Relay enabled
settings-log-actions-node_relay_disable = Relay disabled
settings-log-actions-node_relay_withdrawn = Relay disabled (declaration withdrawn)
settings-log-actions-node_exit_enable = Exit enabled
settings-log-actions-node_exit_disable = Exit disabled
settings-log-actions-node_exit_withdrawn = Exit disabled (declaration withdrawn)
settings-log-actions-node_forward_withdrawn = Forwards disabled (declaration withdrawn)
settings-log-actions-token_create = Enrollment token created
settings-log-actions-token_delete = Enrollment token revoked
settings-log-actions-rule_create = Policy created
settings-log-actions-rule_update = Policy updated
settings-log-actions-rule_delete = Policy deleted
settings-log-actions-credential_create = Credential created
settings-log-actions-credential_update = Credential limits updated
settings-log-actions-credential_revoke = Credential revoked
settings-log-actions-credential_exhausted = Credential traffic exhausted
settings-log-actions-credential_delete = Credential deleted
settings-log-actions-listener_create = Listener created
settings-log-actions-listener_update = Listener updated
settings-log-actions-listener_delete = Listener deleted
settings-log-actions-proxy_create = Proxy created
settings-log-actions-proxy_update = Proxy updated
settings-log-actions-proxy_delete = Proxy deleted
settings-log-actions-forward_create = Port forward created
settings-log-actions-forward_update = Port forward updated
settings-log-actions-forward_delete = Port forward deleted
settings-log-actions-pair_set = Node pair set
settings-log-actions-pair_delete = Node pair removed
settings-log-actions-group_create = Group created
settings-log-actions-group_rename = Group renamed
settings-log-actions-group_delete = Group deleted
settings-log-actions-group_members = Group members changed
settings-log-actions-update_settings = Update settings changed
settings-log-actions-update_release = New release found
settings-log-actions-update_pause = Version paused
settings-log-actions-update_failure = Node update failed
settings-log-actions-update_resume = Updates resumed
settings-log-actions-update_force = Node update ordered
settings-log-actions-update_force_all = Update of all nodes ordered
settings-log-actions-geo_install = Install city database
settings-log-actions-geo_remove = Remove city database
settings-log-sentences-mcpTokenCreate = MCP token #{ $id } issued ({ $name }), scopes { $scopes }, network { $network } only
settings-log-sentences-mcpTokenCreateAnyNetwork = MCP token #{ $id } issued ({ $name }), scopes { $scopes }, any network
settings-log-sentences-mcpTokenRevoke = MCP token #{ $id } revoked ({ $name })
settings-log-sentences-mcpKeyRotate =
    MCP signing key changed; { $revoked ->
        [one] 1 token issued before is void
       *[other] { $revoked } tokens issued before are void
    }
settings-log-loaded =
    { $n ->
        [one] 1 entry
       *[other] { $n } entries
    } loaded
settings-log-emptyTitle = No activity yet
settings-log-noMatches = No matching entries
settings-about-title = About
settings-about-loadFailed = Couldn't load controller status
settings-about-key = Controller key
settings-about-publicAddr = Public address
settings-about-publicAddrHint = Must be reachable from the nodes
settings-about-dataDir = Data directory
settings-about-dataDirHint = Holds the controller key. A backup is this key plus a dump of the database (pg_dump)
settings-about-dataDirNone = None (test mode)
settings-about-totals = Totals
settings-about-totalsValue =
    { $networks ->
        [one] 1 network
       *[other] { $networks } networks
    } · { $nodes ->
        [one] 1 node
       *[other] { $nodes } nodes
    } · { $online } online
settings-about-offline = If the controller is offline
settings-about-offlineBody = Connected nodes keep working; nodes cannot join and settings cannot change
settings-about-geoip = IP database
settings-about-geoipSource = IP Geolocation by DB-IP
settings-about-city-label = City database
settings-about-city-none = Not installed; nodes are located by country only
settings-about-city-installed = { $kind }, built { $date }, { $size }
settings-about-city-installedManual = { $kind }, built { $date }, { $size }, added by hand
settings-about-city-unused = The downloaded one, built { $date }, is older and not in use
settings-about-city-hint = Used by the globe in Topology. The controller downloads it from db-ip.com: about 60 MB, 120 MB on disk
settings-about-city-download = Download and install
settings-about-city-update = Update
settings-about-city-remove = Remove
settings-about-city-removed = Downloaded city database removed
settings-about-city-removeTitle = Remove the city database?
settings-about-city-removeBody = Only the downloaded file is removed, and you can download it again. Nodes are then located by country only, or by a city database you added by hand.
settings-about-city-removeConfirm = Remove database
settings-about-city-downloading = Downloading, { $received } received
settings-about-city-downloadingOf = Downloading { $received } of { $total }
settings-about-city-failure-fetch = Download failed
settings-about-city-failure-invalid = The downloaded file is not a usable city database
settings-about-city-failure-storage = Couldn't write to the data directory
settings-about-city-failure-unknown = Installation failed

## updates

updates-tab = Node updates
updates-loadFailed = Couldn't load update status
updates-pausedDot = Paused version
updates-paused-title = { $version } paused: update failed on { $node }
updates-paused-titleNodeGone = { $version } paused: update failed on a deleted node
updates-paused-titleMany =
    { $version } paused in { $networks ->
        [one] 1 network
       *[other] { $networks } networks
    }
updates-paused-scope = Paused only in { $networks }; other networks keep updating
updates-paused-reason = Show reason
updates-paused-hideReason = Hide reason
updates-paused-entry = { $node } ({ $network })
updates-paused-entryNodeGone = Deleted node ({ $network })
updates-paused-networkGone = #{ $id } (deleted)
updates-paused-resume = Resume updates
updates-paused-resumeTitle = Resume automatic updates to { $version }?
updates-paused-resumeBody = Other nodes update to { $version } when idle.
updates-paused-resumeBodyNode = Other nodes update to { $version } when idle. { $node } is not retried automatically.
updates-paused-resumeBodyMany = Other nodes in { $networks } update to { $version } when idle. Nodes that failed are not retried automatically.
updates-paused-resumeConfirm = Resume updates
updates-paused-resumed = Updates to { $version } resumed
updates-release-title = Release
updates-release-latest = Latest { $version }
updates-release-none = No release yet
updates-release-published = Published { $age }
updates-release-checkedAt = Checked { $age }
updates-release-neverChecked = Never checked
updates-release-check = Check now
updates-release-checking = Checking…
updates-release-upToDate = Up to date
updates-release-found =
    Latest is { $version }; { $n ->
        [one] 1 node
       *[other] { $n } nodes
    } can update
updates-release-nothingPublished = No stable release published yet
updates-release-checkFailed = Check failed
updates-release-checkFailedHint = Showing the last known release
updates-release-controllerNewer = Controller { $controller } can be updated to { $version } manually
updates-release-controllerTooOld = This release needs controller { $min } or later (running { $controller }); nodes won't get it until then
updates-release-packages = Packages
updates-release-colPlatform = Platform
updates-release-colFile = File
updates-release-colSize = Size
updates-release-colState = Status
updates-release-packageState-not_needed = Not needed
updates-release-packageState-fetching = Downloading
updates-release-packageState-cached = Cached
updates-release-packageState-failed = Failed
updates-release-packageState-unknown = Unknown
updates-release-packageStateHint-not_needed = No node needs this platform
updates-release-packageStateHint-fetching = Downloading from the release source
updates-release-packageStateHint-cached = Downloaded and verified
updates-release-packageStateHint-failed = Retried at the next check
updates-release-packageStateHint-unknown = Unrecognized state
updates-auto-title = Automatic updates
updates-auto-label = Update nodes automatically
updates-auto-on = Nodes update when idle, without dropping connections; relays one at a time
updates-auto-off = New versions are flagged, not installed
updates-auto-turnedOn = Automatic updates on
updates-auto-turnedOff = Automatic updates off
updates-source-title = Release source
updates-source-summaryDefault = Default (GitHub Releases)
updates-source-summaryUrl = Mirror { $url }
updates-source-summaryDir = Local directory { $dir }
updates-source-trust = Packages and manifests are signature-checked, so mirrors and directories need not be trusted
updates-source-kindLabel = Release source
updates-source-kindDefault = Default
updates-source-kindDefaultHint = GitHub Releases, checked hourly
updates-source-kindUrl = Mirror
updates-source-kindUrlHint = HTTP(S) URL with the same layout as Releases
updates-source-kindDir = Local directory
updates-source-kindDirHint = A directory on the controller host
updates-source-urlLabel = Mirror URL
updates-source-urlPlaceholder = https://mirror.example.com/ice3tier/releases
updates-source-dirLabel = Directory path
updates-source-dirPlaceholder = /srv/ice3tier/releases
updates-source-urlInvalid = Must start with http:// or https://
updates-source-dirInvalid = Must be an absolute path
updates-source-required = Required
updates-source-save = Save
updates-source-saved = Release source saved
updates-source-layout = Must contain latest/download/manifest.json(.sig) and download/v<version>/
updates-nodes-title = Nodes
updates-nodes-summaryTotal =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    }
updates-nodes-summaryUpToDate = { $n } up to date
updates-nodes-summaryUpdating = { $n } updating
updates-nodes-summaryOutdated = { $n } with update
updates-nodes-summaryFailed = { $n } failed
updates-nodes-summaryManual = { $n } manual
updates-nodes-filter = Filter by update status
updates-nodes-filterAll = All
updates-nodes-filterBehind = Outdated ({ $n })
updates-nodes-colNode = Node
updates-nodes-colVersion = Version
updates-nodes-colState = Status
updates-nodes-empty = No nodes yet
updates-nodes-noneBehind = All nodes up to date
updates-nodes-updateAll = Update all…
updates-nodes-updateAllDisabled = No nodes can be updated now
updates-state-neverConnected = Never connected
updates-state-upToDate = Up to date
updates-state-behind = Behind { $version }
updates-state-behindNoPackage = { $version } has no { $platform } package; update manually
updates-state-behindControllerTooOld = { $version } needs controller { $min } or later
updates-state-behindUnknown = Latest release { $version }; no update offered
updates-state-available = { $version } available
updates-state-availableAuto = Updates automatically when idle
updates-state-availableManual = Automatic updates off
updates-state-availableOffline = Offline; updates when back online
updates-state-availablePaused = Automatic updates to { $version } paused
updates-state-cannotSelf = Manual update
updates-state-downloading = Downloading { $percent }%
updates-state-downloadingDetail = { $version }: { $received } / { $total }
updates-state-verifying = Verifying
updates-state-selfCheck = Self-checking
updates-state-installing = Installing
updates-state-stepDetail = Updating to { $version }
updates-state-waitingForIdle = Waiting for idle
updates-state-waitingForIdleDetail = { $version } ready; waiting for the node to be idle
updates-state-draining = Draining
updates-state-drainingDetail = { $version } ready; waiting for active flows to end
updates-state-restarting = Restarting
updates-state-restartingDetail = Now on { $version }; restarting
updates-state-confirmed = Updated to { $version }
updates-state-failed = Update failed
updates-state-failedRejected = { $version } can't run on this node; it won't be installed automatically
updates-state-failedNotInstalled = Install didn't finish; retried at the next check
updates-state-unknownState = Unknown state
updates-state-ordered =
    Update to { $version } { $when ->
        [idle] when idle
        [now] now
       *[after_drain] after draining
    }
updates-state-orderedLabel = Ordered
updates-state-waitingPackage = Waiting for package
updates-state-waitingPackageDetail = Controller is downloading the { $platform } package
updates-state-waitingRelayTurn = Queued
updates-state-waitingRelayTurnDetail = Relays update one at a time
updates-state-waitingUnknown = Waiting
updates-state-lastFailed = Last update failed
updates-state-lastFailedDetail = Installing { $version } failed { $age }; not retried automatically
updates-blocker-container = Running in a container
updates-blocker-containerHow = Update the image and recreate the container
updates-blocker-package_manager = Installed by a package manager
updates-blocker-package_managerHow = Update it with that package manager
updates-blocker-read_only_dir = Program directory is read-only
updates-blocker-read_only_dirHow = Replace the binary on the machine, then restart i3t
updates-blocker-unknown = Can't update itself
updates-blocker-unknownHow = Replace the binary, then restart i3t
updates-blocker-tooOld = Too old to update itself
updates-blocker-tooOldHow = Replace the binary and restart i3t; later updates are automatic
updates-blocker-able = Can update itself
updates-force-button = Update now…
updates-force-buttonFor = Update { $name } now…
updates-force-menu = Update now…
updates-force-cannot-none = No update available
updates-force-cannot-offline = Node is offline
updates-force-cannot-busy = Update in progress
updates-force-cannot-alreadyNow = Already ordered
updates-force-title = Update { $name } to { $version }?
updates-force-timingLabel = When to update
updates-force-now = Now
updates-force-nowFlows =
    { $flows ->
        [one] 1 active flow
       *[other] { $flows } active flows
    } will drop
updates-force-afterDrain = After flows end
updates-force-afterDrainHint = New flows are refused meanwhile
updates-force-idleBody = No active flows. i3t restarts and is back in a few seconds.
updates-force-relayOthers =
    Relayed connections move to the other { $relays ->
        [one] 1 relay
       *[other] { $relays } relays
    }
updates-force-relayOnly =
    { $pairs ->
        [0] It is the only relay; nodes without a direct path are unreachable during the restart
       *[other] It is the only relay; { $pairs ->
            [one] 1 relayed pair
           *[other] { $pairs } relayed pairs
        } will disconnect
    }
updates-force-controllerNote = Ignores the automatic update setting, pauses and past failures
updates-force-loadingDetail = Loading active flows
updates-force-confirmNow = Update now
updates-force-confirmDrain = Update after draining
updates-force-ordered = { $name } updating to { $version }
updates-force-orderedWaitingPackage = { $name } updates once the package is ready
updates-forceAll-title = Update all nodes to { $version }?
updates-forceAll-body =
    { $n ->
        [one] 1 node
       *[other] { $n } nodes
    } can update. Offline nodes are skipped; relays update one at a time.
updates-forceAll-flowsUnknown = "Now" drops all active flows
updates-forceAll-confirmNow = Update all now
updates-forceAll-confirmDrain = Update all after draining
updates-forceAll-result = { $ordered } ordered, { $queued } queued, { $skipped } skipped
updates-forceAll-resultTitle = Update all: result
updates-forceAll-resultOrdered = Ordered
updates-forceAll-resultQueued = Queued
updates-forceAll-resultSkipped = Skipped
updates-forceAll-resultNoVersion = No version to roll out
updates-forceAll-dismiss = Dismiss
updates-detail-upgrade = Upgrade to { $version }
updates-detail-securityTip = This version fixes a security problem. Upgrade soon
updates-detail-securityBadge = Security issue
updates-detail-securityManual = This version has a known security problem and the release has no package for this machine; update it by hand
updates-detail-manualTitle = Update { $name } to { $version } by hand
updates-detail-manualDownload = On the machine ({ $platform }), run:
updates-detail-manualNoPlatform = Download the binary from the releases page and replace the current one
updates-icon-available = { $version } available
updates-issue-failed = Update failed
updates-issue-manual = { $version } needs a manual update ({ $why })

## routes

routes-direct = Direct
routes-via = Via { $hops }
routes-none = Unreachable
routes-noData = No data
routes-addr = Peer address { $addr }
routes-hopSeparator = {" → "}
routes-factSeparator = {" · "}
routes-rtt = { $ms } ms
routes-unmeasured = Not measured
routes-unmeasuredHint = The leg from this node's own relay to the peer hasn't been measured yet
routes-rttUnknown = Latency unknown
routes-stale = Stale
routes-age = Reported { $age }
routes-classEmpty = No connection
routes-noneOffline = Peer offline
routes-symbolNone = ✕
routes-symbolEmpty = ·
routes-legendLabel = Legend
routes-directKind-lan = LAN
routes-directKind-ipv6 = IPv6
routes-directKind-reachable = open port
routes-directKind-punched = hole punched
routes-directKind-unknown = unknown method
routes-directKindHint-lan = Both nodes are on the same LAN
routes-directKindHint-ipv6 = Uses the peer's IPv6 address
routes-directKindHint-reachable = Came up without hole punching (public address, port mapping, etc.)
routes-directKindHint-punched = Came up after hole punching
routes-directKindHint-unknown = The node reported an unknown method
routes-legTransport-udp = UDP
routes-legTransport-tcp = TCP
routes-legTransport-unknown = unknown transport
routes-relayLegTcpHint = UDP doesn't get through, so it uses TCP
routes-relayLegHint-udp = Reaches the relay over UDP, the normal case
routes-relayLegHint-tcp = UDP doesn't get through, so it uses TCP; works, a bit slower
routes-relayLegHint-unknown = Unknown
routes-protocol-quic = QUIC
routes-protocol-lane = ice3proxy
routes-protocol-over = { $app }/{ $transport }
routes-protocol-laneHint = A proxy with ice3proxy runs between this pair: its connections each get their own TCP. Open to see proxies
routes-directState-not_tried = Direct not tried yet: this pair hasn't talked, or one side limits direct
routes-directState-trying = Trying direct
routes-directState-verified = Direct works; the routing mode chose the relay
routes-directState-failed = Direct failed: { $cause }
routes-directState-unknown = Direct status unknown
routes-directCause-no_answer = none of the peer addresses answered
routes-directCause-no_candidates = no known peer address
routes-directCause-timeouts = probes kept timing out
routes-directCause-loss = loss above 20%
routes-directCause-stale = idle too long; retried on next use
routes-directCause-unknown = unknown reason
routes-withDetail = { $route } ({ $detail })
routes-ms = { $value } ms
routes-percent = { $value }%

## topology

topology-title = Topology
topology-subtitle = How traffic flows between nodes: direct or via a relay
topology-viewLabel = View
topology-viewGraph = Live graph
topology-viewGlobe = Globe
topology-viewMatrix = Route matrix
topology-viewBackbone = Backbone
topology-pickA = Node A
topology-pickB = Node B
topology-swap = Swap A and B
topology-clearPair = Clear
topology-pickHint = Select two nodes, or click two on the graph
topology-loadFailed = Couldn't load routes
topology-emptyTitle = Fewer than two nodes
topology-addNode = Add node
topology-noRoutesTitle = No routes reported yet
topology-noRoutesBody = Nodes connect and report routes once traffic flows between them
topology-canvas = Topology graph
topology-relayBadge = relay
topology-nodeLabelOnline = Node { $name }, online
topology-nodeLabelOffline = Node { $name }, offline
topology-relayLabelOnline = Relay { $name }, online
topology-relayLabelOffline = Relay { $name }, offline
topology-linkLabel = { $a } – { $b }: { LOWER_FIRST($what) }
topology-linkDirect = Direct, { $rtt }
topology-linkRelay = Via { $relays }, { $rtt }
topology-linkLane = ice3proxy
topology-linkStale = Stale
topology-linkUnreachable = Unreachable
topology-udp = UDP
topology-tcp = TCP
topology-laneInUse = { $n } in use
topology-laneIdle = { $n } idle
topology-laneStandby = Standby
topology-session = Relay session
topology-tipSession = { $a } ⇄ { $b } · relay session
topology-tipSessionHint = { $peer } holds a session on { $relay }'s relay; traffic uses it directly, with no node in between
topology-tipDirect = { $a } ⇄ { $b } · direct
topology-tipRelay = { $a } ⇄ { $b } · via { $relays }
topology-tipLane = { $a } ⇄ { $b } · ice3proxy
topology-tipLegs = Legs: { $legs }
topology-tipLeg = { $from } → { $to } { $rtt }
topology-tipProtocolDirect = Protocol: QUIC/UDP
topology-tipProtocolRelay = Protocol: QUIC, { $transport } to the first relay
topology-tipProtocolRelayUnknown = Protocol: QUIC
topology-tipLaneCounts = ice3proxy/TCP: { $inUse } in use, { $idle } idle
topology-tipLaneControlUp = Control connection up
topology-tipLaneControlDown = Control connection down: new TCP streams use the shared connection
topology-showLatency = Latency
topology-showLatencyLabel = Show latency on the lines
topology-legendDirect = Direct
topology-legendRelay = Via relay
topology-legendLane = ice3proxy
topology-legendStale = Stale
topology-legendNone = Unreachable
topology-legendForward = A → B
topology-legendReverse = B → A
topology-legendOffline = Offline node
topology-legendLeftover = Stale (offline nodes: on hover)
topology-showRegions = By region
topology-showRegionsLabel = Merge nodes by country or region
topology-regionUnknown = Unknown region
topology-regionOnline = { $online }/{ $total } online
topology-regionInside = { $ms } ms inside
topology-regionLabel =
    { $unreachable ->
        [0] { $name }: { $total } nodes, { $online } online. Show nodes
       *[other] { $name }: { $total } nodes, { $online } online, { $unreachable } unreachable. Show nodes
    }
topology-regionClose = Close
topology-bundleUnreachable = { $n } unreachable
topology-bundleTitle = { $a } ⇄ { $b }
topology-bundleKinds = { $direct } direct, { $relayed } relayed
topology-bundleMedian = Median latency { $rtt }
topology-bundleStale = { $n } with stale data
topology-panelTitle = Both directions
topology-forward = { $a } → { $b }
topology-legNoData = No data
topology-legNoDataHint = No policy connects the nodes, or the sender has not reported yet
topology-legStale = Stale, reported { $age }
topology-toPath = Path diagnosis
topology-matrixCaption = Route matrix: rows send, columns receive
topology-matrixFrom = From ↓  To →
topology-cellLabel = { $from } → { $to }: { LOWER_FIRST($what) }
topology-cellSelf = Same node
topology-backbone-caption = Backbone matrix: rows are the measuring relay, columns the peer relay
topology-backbone-from = From ↓  To →
topology-backbone-query = Query again
topology-backbone-querying = Querying…
topology-backbone-queryingHint = Up to about 3 s
topology-backbone-queried = Queried { $age }
topology-backbone-loadFailed = Couldn't load the backbone
topology-backbone-noRelaysTitle = No relays
topology-backbone-oneRelay = Only one relay, so no links between relays
topology-backbone-nobody = No node answered: none is online with a recent enough version
topology-backbone-answered = Answered by { $names }
topology-backbone-state-serving = Serving
topology-backbone-state-overloaded = Overloaded
topology-backbone-state-draining = Draining
topology-backbone-state-unknown = Unknown
topology-backbone-stateHint-serving = Accepting new relayed traffic
topology-backbone-stateHint-overloaded = At its bandwidth limit; nodes move to other relays
topology-backbone-stateHint-draining = Going offline; nodes move to other relays
topology-backbone-stateHint-unknown = Unrecognized state
topology-backbone-noRow = No data
topology-backbone-noRowHint = No answering node has data for this relay
topology-backbone-load = Load { $percent }%
topology-backbone-rowAge = Updated { $age }
topology-backbone-reportedBy = from { $name }
topology-backbone-unreachable = Unreachable
topology-backbone-noLink = No data
topology-backbone-cell = { $rtt } ms, jitter { $jitter } ms, loss { $loss }
topology-backbone-detail = jitter { $jitter } ms · loss { $loss }

# topology-globe

topology-globe-label = Globe. Drag or use the arrow keys to rotate, plus and minus to zoom
topology-globe-zoomIn = Zoom in
topology-globe-zoomOut = Zoom out
topology-globe-reset = Show all nodes
topology-globe-clusterLabel =
    { $total ->
        [one] { $name }: 1 node, { $online } online
       *[other] { $name }: { $total } nodes, { $online } online
    }
topology-globe-placesMore = { $places } and more
topology-globe-inside = Between nodes here
topology-globe-zoomHere = Zoom in here
topology-globe-close = Close
topology-globe-lost = Unknown location: { $names }
topology-globe-source = Locations are derived from exit IP addresses, down to the country or region.
topology-globe-sourceCity = Locations are derived from exit IP addresses, roughly down to the city.
topology-globe-install = Install the city database
topology-globe-noWebGl = This browser can't show the globe
topology-globe-noWebGlHint = It needs WebGL. Use the live graph or the route matrix instead

## path

path-title = Path diagnosis
path-subtitle = Diagnose a pair of nodes: connectivity, paths, latency, throughput and both hosts
path-swap = Swap A and B
path-same = Select two different nodes
path-query = Query again
path-querying = Querying both nodes…
path-queryingHint = Up to about 3 s
path-queried = Queried { $age }
path-loadFailed = Couldn't load the path
path-nowTitle = Current route
path-forward = { $a } → { $b }
path-source-query = Live
path-source-report = Last report
path-source-not_peers = Not connected
path-source-none = No data
path-source-unknown = Unknown source
path-sourceHint-query = The sender answered just now
path-sourceHint-report = The sender didn't answer (offline, old version or timeout); showing its last report
path-sourceHint-not_peers = The peer isn't in the sender's config: no policy connects them, or the config hasn't arrived
path-sourceHint-none = The sender has never reported a route to this peer
path-sourceHint-unknown = The controller reported an unknown source
path-age = Data from { $age }
path-sinceLabel = Switched
path-sinceUnknown = Not since start
path-reasonLabel = Reason
path-notPeersTitle = No policy connects these nodes
path-toAccess = Check access
path-toTopology = View in topology
path-mode-direct_first = Auto routing
path-mode-lowest_cost = Lowest latency
path-modeLabel = Routing mode
path-modeHint-direct_first = Favors direct paths when quality is similar. Can switch to a significantly faster or more reliable relay and avoids overloaded relays when possible.
path-modeHint-lowest_cost = Switches when the combined cost of latency, jitter, packet loss and relay load stays lower.
path-autoFaster = Auto routing reduced RTT from { $before } to { $after }, saving { $saved }
path-autoReliable = The relay is more reliable. Outbound probe loss was { $direct }/{ $probes } on the direct path and { $relay }/{ $probes } via relay.
path-candidatesTitle = Candidate paths
path-direction = Direction
path-costHint = Leg latency + 4 × jitter + loss penalty; +1 ms per relay, plus a penalty for busy relays
path-candidatesEmpty = The sender has no measurements yet
path-colRoute = Path
path-colCost = Cost
path-colLegs = Legs (latency · jitter · loss)
path-colLoad = Relay load
path-current = Current
path-legLine = { $from } → { $to }: { $rtt } · ±{ $jitter } · { $loss } loss
path-offline = { $name } offline: its direction shows data from before it went offline

## tests

tests-title = Test
tests-subtitle = Sends probes: can they connect directly, and the latency and loss of each path
tests-none = This pair has not been tested yet
tests-throughput = Measure throughput
tests-throughputHint = Up to 5 seconds or 20 MB each way; uses bandwidth
tests-start = Start test
tests-started = Testing { $a } and { $b }
tests-cancel = Cancel
tests-cancelled = Test cancelled
tests-state-running = Running
tests-state-done = Done
tests-state-failed = Failed
tests-state-cancelled = Cancelled
tests-pending = Measuring…
tests-skipped = Not tested
tests-failed = No result
tests-tookSecs = took { $secs } s
tests-directTitle = Direct
tests-directOk = Direct works
tests-directNo = No direct path
tests-directAlready = Already direct
tests-directIn = up in { $ms } ms
tests-udpOk = UDP works
tests-udpBlocked = UDP blocked
tests-udpUnknown = UDP unknown
tests-natVaries = Symmetric NAT
tests-candidates =
    { $n ->
        [one] 1 candidate address
       *[other] { $n } candidate addresses
    }
tests-qualityTitle = Paths
tests-qualityDirect = Direct
tests-qualityRelay = Via relay
tests-latency = Latency
tests-latencyHint = Min / avg / p95
tests-latencyValue = { $min } / { $avg } / { $p95 }
tests-answered = { $answered } of { $probes } probes answered
tests-jitter = Jitter
tests-loss = Loss
tests-lossSplit = out { $up }, back { $down }
tests-cost = Cost
tests-costHint = The number routing compares paths by: latency, jitter and loss combined
tests-hops = Hops
tests-hopSource-measured = measured
tests-hopSource-backbone = backbone
tests-hopSource-reported = reported
tests-hopSource-unknown = unknown
tests-pickedBy-direct = Direct
tests-pickedBy-direct_first = Auto routing would use
tests-pickedBy-lowest_cost = Lowest latency would use
tests-pickedBy-admin = Chosen path
tests-throughputTitle = Throughput
tests-up = Up
tests-down = Down
tests-throughputNote = { $congestion }, { $duration } each
tests-throughputSeconds = { $seconds } s
tests-throughputCaveat = Short runs catch congestion control still ramping up, so numbers read low
tests-stoppedBy-bytes = hit 20 MB
tests-stoppedBy-time = hit 5 s
tests-stoppedBy-finished = finished
tests-noRoute = No path
tests-problems-not_supported = too old for tests
tests-problems-node_offline = offline
tests-problems-not_connected = no policy connects these two nodes
tests-problems-relay_only = relay only, skips direct tests
tests-problems-direct_only = direct only, skips relay tests
tests-problems-throughput_off = throughput tests turned off locally
tests-problems-no_relay = no usable relay path
tests-problems-no_direct = no usable direct path
tests-problems-no_candidates = no known peer address
tests-problems-udp_blocked = UDP blocked
tests-problems-mapping_varies = port mapping varies by peer (symmetric NAT), cannot punch
tests-problems-dial_out_only = both nodes only dial out
tests-problems-timeout = did not succeed in time
tests-problems-unreachable = this path is not usable right now
tests-problems-refused = peer refused the measurement
tests-problems-busy = too many tests at once
tests-problems-too_soon = tested just now, try again shortly
tests-problems-cancelled = test cancelled
tests-problems-no_report = did not report in time
tests-problems-stream_failed = measurement stream broke
tests-problems-invalid_path = the chosen path cannot be used
tests-problems-internal = internal error
tests-problems-unknown = unknown reason
tests-problemOf = { $node }: { $text }
tests-testGone = Test #{ $id } is gone

## diagnosis

diagnosis-nodeA = A
diagnosis-nodeB = B
diagnosis-online = Online
diagnosis-offline = Offline
diagnosis-relay = Relay
diagnosis-live = Live
diagnosis-liveHint = Both directions were just asked from the two nodes; diagnosis figures are from when the diagnosis ran
diagnosis-toNode = Node details
diagnosis-pickA = Pick node A
diagnosis-pickB = Pick node B
diagnosis-pickHint = Pick a node on each side, or click two below
diagnosis-nodesTitle = Nodes
diagnosis-nodesHint = The first you click is A, the second is B
diagnosis-nodesSearch = Search name, virtual IP or group
diagnosis-nodesEmpty = No matching nodes
diagnosis-picked = Picked as { $label }
diagnosis-run = Run diagnosis
diagnosis-rerun = Run again
diagnosis-stop = Stop
diagnosis-never = This pair has not been diagnosed yet
diagnosis-neverHint = Measures direct reachability, latency and loss on each path, what both routing modes would pick, and both hosts, in about 10 s; throughput adds about 20 s
diagnosis-started = Diagnosing { $a } and { $b }
diagnosis-stopped = Diagnosis stopped
diagnosis-number = #{ $id }
diagnosis-steps-direct = Direct
diagnosis-steps-direct_quality = Direct quality
diagnosis-steps-relay_quality = Relay quality
diagnosis-steps-route = Routing
diagnosis-steps-throughput = Throughput
diagnosis-steps-host = Hosts
diagnosis-stepState-pending = Running
diagnosis-stepState-done = Done
diagnosis-stepState-skipped = Skipped
diagnosis-stepState-failed = Failed
diagnosis-progress = { $done } / { $total }
diagnosis-find-cheaper = { $direction }: in lowest-latency mode { $route } is faster (cost { $cost }, current { $current }), but not by enough to switch
diagnosis-find-testFailed = The diagnosis could not run: { $why }
diagnosis-modeNow = Uses { $mode } now
diagnosis-reason-lan = Prefers a healthy direct LAN path
diagnosis-reason-direct = Favors the direct path
diagnosis-reason-auto_faster = Relay RTT is significantly lower
diagnosis-reason-auto_reliable = Persistent loss on the direct path makes the relay more reliable
diagnosis-reason-auto_return = The direct path is stable and the relay offers little benefit
diagnosis-reason-auto_overload = Avoids an overloaded relay
diagnosis-reason-peer_is_relay = The peer is a relay itself
diagnosis-reason-own_relay = The peer is attached to our own relay
diagnosis-reason-peer_relay = Via the peer's relay
diagnosis-reason-no_shared_relay = No relay both sides can use; the cheapest chain of relays
diagnosis-reason-lowest_cost = Lowest cost among candidates
diagnosis-reason-within_margin = A cheaper path exists but not by enough to switch; stays on the current one
diagnosis-reason-pending_verification = Waiting for a stable session and end-to-end verification
diagnosis-reason-no_path = No usable path
diagnosis-cheaperLine = Cheaper: { $route }, { $cost }
diagnosis-latencyNone = Latency, jitter and loss for each path appear after a diagnosis
diagnosis-congestion = Congestion control
diagnosis-hostLive = Node report
diagnosis-hostTest = During diagnosis
diagnosis-hostNoTest = Shown after a diagnosis
diagnosis-hostTooOld = Nodes of this version do not report host data (from 0.1.24)
diagnosis-hostNotReported = This diagnosis has no host data (controller and nodes from 0.1.24)
diagnosis-hostSection-node = Node
diagnosis-hostSection-system = System
diagnosis-hostSection-resources = Resources
diagnosis-hostSection-connections = Connections
diagnosis-hostSection-peer = Connection to the peer
diagnosis-hostSection-network = Network
diagnosis-host-virtualIp = Virtual IP
diagnosis-host-version = Version
diagnosis-host-platform = Platform
diagnosis-host-hostname = Hostname
diagnosis-host-reported = Last report
diagnosis-host-os = OS
diagnosis-host-kernel = Kernel
diagnosis-host-cpuModel = CPU
diagnosis-host-cores = { $n } cores
diagnosis-host-uptime = Uptime
diagnosis-host-cpu = CPU
diagnosis-host-cpuValue = system { $system } · i3t { $process }
diagnosis-host-cpuPeak = CPU peak
diagnosis-host-load = Load
diagnosis-host-memory = Memory
diagnosis-host-memoryValue = { $available } free of { $total }
diagnosis-host-rss = i3t memory
diagnosis-host-processUptime = i3t running
diagnosis-host-threads = Threads
diagnosis-host-profile = Performance profile
diagnosis-host-peers = Node connections
diagnosis-host-relays = Relay connections
diagnosis-host-relayClients = Relay sessions served
diagnosis-host-streams = Streams
diagnosis-host-lanes = ice3proxy
diagnosis-host-lanesValue = { $inUse } in use · { $idle } idle
diagnosis-host-traffic = Traffic
diagnosis-host-trafficValue = sent { $tx } · received { $rx }
diagnosis-host-route = Current route
diagnosis-host-rtt = Smoothed RTT
diagnosis-host-minRtt = Minimum RTT
diagnosis-host-cwnd = Congestion window
diagnosis-host-mtu = MTU
diagnosis-host-congestion = Congestion control
diagnosis-host-packets = Sent / lost
diagnosis-host-packetsValue = { $sent } / { $lost } ({ $loss })
diagnosis-host-congestionEvents = Congestion events
diagnosis-host-bytesDuring = During diagnosis
diagnosis-host-connectionAge = Connection open
diagnosis-host-peerFlows = Streams with the peer
diagnosis-host-peerTraffic = Traffic with the peer
diagnosis-host-since = On this route for
diagnosis-host-egress = Egress IP
diagnosis-host-endpoints = Candidate addresses
diagnosis-host-observed = Seen by the controller
diagnosis-host-nat = NAT
diagnosis-host-natVaries = Symmetric (mapping changes per peer)
diagnosis-host-natStable = Mapping stays the same per peer
diagnosis-host-udp = UDP
diagnosis-host-udpOk = Usable
diagnosis-host-udpNo = Unusable: TCP via a relay
diagnosis-host-attached = Attached relays
diagnosis-host-none = None
diagnosis-verdict-ok = Healthy
diagnosis-verdict-warn =
    { $n ->
        [one] { $n } needs attention
       *[other] { $n } need attention
    }
diagnosis-verdict-fail =
    { $n ->
        [one] { $n } problem
       *[other] { $n } problems
    }
diagnosis-verdict-pending = Diagnosing
diagnosis-verdict-none = Not diagnosed yet
diagnosis-verdict-noneHint = Below is what is known now; run a diagnosis for a result on every check
diagnosis-passed = { $passed } of { $total } checks passed
diagnosis-status-pass = Pass
diagnosis-status-warn = Warning
diagnosis-status-fail = Problem
diagnosis-status-info = Note
diagnosis-status-skip = Not measured
diagnosis-status-pending = Running
diagnosis-colReference = Reference
diagnosis-sections-result = Result
diagnosis-sections-path = Path
diagnosis-sections-paths = Paths
diagnosis-sections-routing = Routing
diagnosis-sections-hosts = Hosts
diagnosis-sections-raw = Raw data
diagnosis-check-connectivity = Connectivity
diagnosis-check-direct = Direct connection
diagnosis-check-routing = Route choice
diagnosis-check-latency = Latency
diagnosis-check-jitter = Jitter
diagnosis-check-loss = Loss
diagnosis-check-throughput = Throughput
diagnosis-check-transport = Transport to relay
diagnosis-check-nat = NAT & UDP
diagnosis-check-cpu = CPU
diagnosis-check-memory = Memory
diagnosis-check-connection = Connection to peer
diagnosis-check-version = Version
diagnosis-check-report = Node reports
diagnosis-reference-jitter = < 10 ms
diagnosis-reference-loss = < 1%
diagnosis-reference-cpu = i3t < 85%
diagnosis-reference-memory = free > 10%
diagnosis-reference-connection = loss per side < 2%
diagnosis-reference-report = < 60 s
diagnosis-value-leg = { $direction } { $route } { $rtt }
diagnosis-value-noRoute = { $direction } has no route
diagnosis-value-offline = { $name } offline
diagnosis-value-notPeers = Not connected by policy
diagnosis-value-routingOk = Both directions take the route the rules pick
diagnosis-value-directUnused = { $direction } { $route }, not direct
diagnosis-value-best = { $value } ({ $path })
diagnosis-value-latency = { $avg } ({ $path }, P95 { $p95 })
diagnosis-value-throughput = up { $up } · down { $down } ({ $path })
diagnosis-value-noRelay = No relay in use
diagnosis-value-udp = Over UDP
diagnosis-value-tcp = { $direction } over TCP
diagnosis-value-natOk = UDP works on both sides; mapping stays the same per peer
diagnosis-value-udpBlocked = { $name }: UDP blocked
diagnosis-value-symmetric = { $name }: symmetric NAT
diagnosis-value-side = { $name } { $value }
diagnosis-value-sent = { $name } sends { $loss } lost
diagnosis-value-memory = { $name } { $free } free of { $total }
diagnosis-value-versionSame = Both on { $version }
diagnosis-value-versionDiffer = { $a } { $av } · { $b } { $bv }
diagnosis-value-reported = slowest side { $age }
diagnosis-note-notTested = Not diagnosed yet
diagnosis-note-noThroughput = Not measured this time; tick "Measure throughput" and run again
diagnosis-note-directNo = Only via relays, usually with higher latency
diagnosis-note-tcp = Falls back to TCP when UDP is blocked; latency and throughput suffer
diagnosis-note-jitter = High jitter makes real-time audio, video and games stutter
diagnosis-note-loss = High loss slows TCP and makes real-time streams stutter
diagnosis-note-cpu = Near 100% means this side’s CPU cannot keep up
diagnosis-note-memory = Low memory makes the system reclaim and slow down
diagnosis-note-connection = Packets sent from this side were lost during the diagnosis: this direction of the line is poor
diagnosis-note-version = Some checks cannot run when the versions differ
diagnosis-note-stale = Reports are slow; the node data may be stale
diagnosis-groups-link = Connectivity & routing
diagnosis-groups-quality = Link quality
diagnosis-groups-host = Hosts
diagnosis-groupCount = { $passed }/{ $total }
diagnosis-adviceTitle = What to do
diagnosis-summary-pass = passed
diagnosis-summary-warn = warning
diagnosis-summary-fail = problem
diagnosis-summary-info = note
diagnosis-summary-pending = running
diagnosis-summary-skip = not measured
diagnosis-advice-offline = Make sure i3t is running on { $name } and can reach the controller
diagnosis-advice-notPeers = Allow these two nodes (or their groups) in Policies
diagnosis-advice-noRoute = Both are online but there is no route: query again; if it persists, check both nodes’ logs
diagnosis-advice-direct = Hole punching fails when both sides are behind strict NATs: forward a UDP port to one of them, or move it to a network with public IPv6
diagnosis-advice-directUnused = Check the routing reason for this direction under Path, along with direct path quality and routing restrictions.
diagnosis-advice-jitter = Find the jittery segment under Path; if it is a relay segment, pin the node to another relay
diagnosis-advice-loss = Find the lossy segment under Path: a relay segment means pinning another relay, the first segment means the local network
diagnosis-advice-tcp = UDP from { $name } to its relay is blocked: allow outbound UDP there; proxies through it can turn on ice3proxy
diagnosis-advice-nat = { $name } is behind a symmetric NAT: forward a port to it or change networks to go direct
diagnosis-advice-udp = UDP is blocked on { $name }: check its firewall and whether the ISP restricts UDP
diagnosis-advice-cpu = i3t on { $name } used a full core: raise its performance profile (node details → Advanced) or use a faster machine
diagnosis-advice-memory = { $name } is low on memory: close unused programs or add memory
diagnosis-advice-connection = { $direction } lost { $loss } of the packets it sent: compare loss per segment of this direction under Path
diagnosis-advice-version = Upgrade both sides to the same version (Settings → Updates)
diagnosis-advice-stale = { $name } reports slowly: check its network to the controller
diagnosis-chart-hop = Segment
diagnosis-chart-direction = Direction
diagnosis-chart-cumulative = Cumulative
diagnosis-chart-colPath = Path
diagnosis-chart-colCost = Cost
diagnosis-chart-colLoad = Relay load
diagnosis-chart-pickDefault = Auto routing picks
diagnosis-chart-pickLowest = Lowest latency picks
diagnosis-chart-rangeKey = min – P95
diagnosis-chart-avgKey = average
diagnosis-chart-current = current
diagnosis-chart-cpuTitle = CPU
diagnosis-chart-cpuStart = Start
diagnosis-chart-cpuPeak = Busiest
diagnosis-chart-cpuSystem = { $name } system
diagnosis-chart-cpuProcess = { $name } i3t
diagnosis-chart-memoryTitle = Memory
diagnosis-chart-memoryI3t = i3t
diagnosis-chart-memoryOther = Other used
diagnosis-chart-memoryFree = Available
diagnosis-chart-memoryValue = { $free } / { $total }
diagnosis-chart-notMeasured = Not measured
diagnosis-chart-up = Up { $rate }
diagnosis-chart-down = Down { $rate }
diagnosis-outputText = Text report
diagnosis-outputJson = JSON
diagnosis-copy = Copy
diagnosis-download = Download
diagnosis-outputHint = Includes both nodes' details, the current route in each direction and every result of this diagnosis
diagnosis-report-title = ice3tier path diagnosis report
diagnosis-report-generated = Generated { $at }
diagnosis-report-node = Node { $label }: { $name } ({ $facts })
diagnosis-report-findings = Findings
diagnosis-report-now = Current routes
diagnosis-report-test = Diagnosis #{ $id }: { $state }
diagnosis-report-started = Started { $at }
diagnosis-report-direct = Direct
diagnosis-report-paths = Paths
diagnosis-report-decisions = Routing
diagnosis-report-hosts = Hosts
diagnosis-report-noTest = Not diagnosed yet
diagnosis-report-line = { $label }: { $value }
diagnosis-report-heading = { $label }:
diagnosis-report-section = == { $title } ==
diagnosis-report-paren = {" "}({ $text })
diagnosis-report-comma = {", "}
diagnosis-report-semicolon = {"; "}

## proxies

proxies-title = Proxies
proxies-subtitle = Open a proxy on one node; traffic leaves through another
proxies-create = Create proxy
proxies-loadFailed = Couldn't load proxies
proxies-emptyTitle = No proxies yet
proxies-emptyBody = Phones, TVs and other devices point their proxy at the entry node; traffic leaves through the exit node
proxies-flow-device = Device
proxies-flow-entry = Entry node
proxies-flow-exit = Exit node
proxies-flow-internet = Internet
proxies-colName = Name
proxies-colEntry = Entry
proxies-colExit = Exit
proxies-colAuth = Auth
proxies-colStatus = Status
proxies-colUsage = Usage
proxies-noAuth = No password
proxies-protocol-mixed = SOCKS5 + HTTP
proxies-protocol-socks5 = SOCKS5
proxies-protocol-http = HTTP
proxies-status-listening = Listening
proxies-status-disabled = Disabled
proxies-status-pending = Pending
proxies-status-node_offline = Entry node offline
proxies-status-port_in_use = Port in use
proxies-status-bind_failed = Bind failed
proxies-status-exit_disabled = Exit is off
proxies-status-exit_offline = Exit offline
proxies-status-access_denied = Blocked by policies
proxies-status-exit_missing = No exit chosen
proxies-status-unknown = Unknown
proxies-backOnline = Resumes when { $node } is online
proxies-exitOffDetail = The exit is off on { $exit }; resumes when it's on
proxies-accessDeniedDetail = { $entry } is not allowed to reach { $exit }
proxies-exitMissingDetail = Edit this proxy and pick an exit
proxies-exitIp = Exit IP
proxies-lanHost = LAN IP
proxies-switchLabel = Enable proxy { $name }
proxies-enabledToast = Proxy { $name } enabled
proxies-disabledToast = Proxy { $name } disabled
proxies-menuEdit = Edit…
proxies-menuCopy = Copy proxy address
proxies-menuDelete = Delete…
proxies-copied = Proxy address copied
proxies-deleteTitle = Delete proxy { $name }?
proxies-deleteBody = Devices using this proxy are disconnected
proxies-deleteConfirm = Delete proxy
proxies-deleted = Proxy { $name } deleted
proxies-dialog-createTitle = Create proxy
proxies-dialog-editTitle = Edit proxy { $name }
proxies-dialog-exit = Exit
proxies-dialog-exitHint = Traffic leaves through this node's network. Turn its exit on in node detail first
proxies-dialog-exitOff = Exit is off
proxies-dialog-entry = Entry
proxies-dialog-entryHint = Open the proxy port on this node
proxies-dialog-entrySame = Cannot be the exit node
proxies-dialog-protocol = Protocol
proxies-dialog-protocolMixed = Auto
proxies-dialog-mixedHint = SOCKS5 and HTTP on the same port
proxies-dialog-address = Listen address
proxies-dialog-whereLocal = This machine
proxies-dialog-whereAll = All addresses
proxies-dialog-whereMesh = Virtual IP
proxies-dialog-whereCustom = Specific IP
proxies-dialog-whereHint-local = 127.0.0.1: only programs on the entry node can use it
proxies-dialog-whereHint-all = 0.0.0.0: phones, TVs and other devices on the LAN can use it too
proxies-dialog-whereHint-mesh = Only nodes allowed by a policy can use it
proxies-dialog-whereHint-custom = Listen on this one address only
proxies-dialog-port = Port
proxies-dialog-name = Name
proxies-dialog-namePlaceholder = e.g. home phone
proxies-dialog-username = Username
proxies-dialog-password = Password
proxies-dialog-generate = Generate
proxies-dialog-showPassword = Show password
proxies-dialog-hidePassword = Hide password
proxies-dialog-authRequired = Off this machine, both a username and a password are required
proxies-dialog-authOptional = On this machine only, a password is optional
proxies-dialog-authIncomplete = Fill in both the username and the password, or neither
proxies-dialog-preview = On the device
proxies-dialog-accessDenied = Policies don't let { $entry } reach { $exit }; the proxy won't work
proxies-dialog-goPolicies = Policies
proxies-dialog-submitCreate = Create proxy
proxies-dialog-created = Proxy { $name } created
proxies-dialog-saved = Proxy { $name } saved
proxies-lane-title = ice3proxy
proxies-lane-tip = When on, each connection of this proxy gets a TCP connection of its own between the listening node and the exit, instead of sharing the connection between the two nodes; it falls back to the shared connection when none can be opened. Needs relay enabled on one of the two nodes.
proxies-lane-switchHint = This proxy's streams always use ice3proxy: a TCP connection of their own each, falling back to the shared connection when none can be opened. Needs relay on one of the two nodes
proxies-lane-on = On
proxies-lane-off = Off
proxies-lane-detailsTitle = ice3proxy between { $a } and { $b }
proxies-lane-sharedNote = The counts belong to these two nodes and are shared by every proxy with ice3proxy between them
proxies-lane-effective = In effect
proxies-lane-inUse = In use
proxies-lane-blocked = No effect
proxies-lane-dials = { $name } dials
proxies-lane-bothDial = Both dial
proxies-lane-colInUse = In use
proxies-lane-colIdle = Idle
proxies-lane-colFallbacks = Fallbacks
proxies-lane-fallbacksTip = Streams meant for ice3proxy that went over the shared connection instead
proxies-lane-colDialFailures = Failed dials
proxies-lane-countsTip = Both nodes, since they started
proxies-lane-reason-noRelay = Neither { $a } nor { $b } has relay enabled
proxies-lane-reason-noTcpAddress = { $node }'s relay has no TCP address
proxies-lane-reason-nodeTooOld = { $node } runs a version without ice3proxy
proxies-lane-reason-notConnected = No access policy lets { $a } reach { $b }
proxies-lane-fix-enableRelay = Enable relay on { $node }
proxies-lane-fix-tcpAddress = Add a TCP address for { $node }
proxies-lane-fix-update = Update { $node }
proxies-lane-fix-access = Check access
proxies-lane-details = Details
proxies-lane-detailsHide = Hide
proxies-lane-detailsFor = ice3proxy details for { $a } ⇄ { $b }
proxies-lane-notReported = —
proxies-lane-row-udpPath = UDP
proxies-lane-row-udpPathTip = Whether the path to the other node has UDP
proxies-lane-row-udpPathYes = Yes
proxies-lane-row-udpPathNo = No
proxies-lane-row-control = Control connection
proxies-lane-row-controlTip = While it is down, new TCP streams use the shared connection
proxies-lane-row-controlUp = Connected
proxies-lane-row-controlDown = Not connected
proxies-lane-row-dialling = Dialling
proxies-lane-row-claims = Claims
proxies-lane-row-claimsTip = Lanes taken from those the peer dialled and parked here
proxies-lane-row-waited = Waited for a dial
proxies-lane-row-waitedValue = { $n }, { $wait } in total
proxies-lane-row-claimsFailed = Failed claims
proxies-lane-row-refused = Refused
proxies-lane-row-refusedTip = Closed after the handshake because of their purpose or count
proxies-lane-row-sealed = Encrypted
proxies-lane-row-sealedTip = Bytes carried inside the ice3proxy TLS, both directions
proxies-lane-row-passthrough = Passthrough
proxies-lane-row-passthroughTip = Data that already was TLS, carried as is by the program
proxies-lane-row-spliced = Kernel splice
proxies-lane-row-splicedTip = Data that already was TLS, carried as is by the kernel
proxies-lane-row-handshake = Failed handshakes
proxies-lane-row-handshakeTip = Incoming connections to this node that failed the handshake. Whole node, not per peer
proxies-lane-handshakeCause-deadline = Timed out
proxies-lane-handshakeCause-unknown_key = Unknown key
proxies-lane-handshakeCause-tls = TLS error
proxies-lane-handshakeCause-protocol = Protocol error
proxies-lane-handshakeCause-busy = Busy
proxies-lane-causeCount = { $cause } { $n }
