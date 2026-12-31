// 由 `pnpm i18n` 从 locales/zh-CN.ftl 生成，不要手改。`locales.test.ts` 检查它和 zh-CN.ftl 对得上。

/** 消息里一个变量的值：字符串原样写进去，数照 `${n}` 那样写（不分千位），也能按单复数选。 */
export type Arg = string | number

/** 全部界面文字的形状：`zh-CN.ftl` 的键按 `-` 分成路径。用到变量的消息是函数，变量按名字给。 */
export interface Messages {
  language: {
    name: string
  }
  common: {
    searchShortcut: string
    appName: string
    language: string
    appearance: string
    themes: {
      system: string
      light: string
      dark: string
    }
    close: string
    done: string
    cancel: string
    save: string
    saved: string
    create: string
    edit: string
    delete: string
    dismiss: string
    notifications: string
    copy: string
    copied: string
    copyFailed: string
    viewPolicies: string
    clickToCopy: string
    copyValue: (args: { value: Arg }) => string
    online: string
    offline: string
    none: string
    moreItems: (args: { list: Arg; n: Arg }) => string
    unlimited: string
    modified: string
    defaultIs: (args: { value: Arg }) => string
    restoreDefault: string
    restoreDefaultOf: (args: { name: Arg }) => string
    optional: string
    clearFilters: string
    retry: string
    loading: string
    sortBy: string
    moreActions: string
    actionsFor: (args: { name: Arg }) => string
    viewDetails: string
    details: string
    default: string
    enabled: string
    disabled: string
    yes: string
    no: string
    back: string
    search: string
    all: string
    discardTitle: string
    discardConfirm: string
    discardCancel: string
    node: string
    nodeMissing: (args: { id: Arg }) => string
    pageOf: (args: { page: Arg; pages: Arg }) => string
    pagination: string
    prevPage: string
    nextPage: string
    rowsTotal: (args: { n: Arg }) => string
    updatedEvery: (args: { secs: Arg }) => string
    mbps: string
    ms: (args: { n: Arg }) => string
    percent: (args: { n: Arg }) => string
    trafficUpDown: (args: { down: Arg; up: Arg }) => string
    trafficUpDownLabel: (args: { down: Arg; up: Arg }) => string
    usageOf: (args: { limit: Arg; used: Arg }) => string
    reportedAgo: (args: { age: Arg }) => string
    listSeparator: string
    sentences: (args: { first: Arg; second: Arg }) => string
    colon: (args: { label: Arg; text: Arg }) => string
    paren: (args: { note: Arg; text: Arg }) => string
    comma: (args: { first: Arg; second: Arg }) => string
  }
  errors: {
    network: string
    http: (args: { status: Arg }) => string
    badResponse: string
    unknown: string
    loadFailed: string
    notFoundTitle: string
    backHome: string
    connectionLost: string
    crashedTitle: string
    reload: string
    codes: {
      unauthorized: string
      not_found: string
      invalid_request: string
      address_out_of_range: string
      name_taken: string
      name_cooling_down: string
      address_taken: string
      address_cooling_down: string
      range_overlaps: string
      range_exhausted: string
      range_not_superset: string
      network_not_empty: string
      not_declared: string
      forward_target_off: string
      predecessor_online: string
      conflict: string
      node_offline: string
      cannot_self_update: string
      no_update: string
      too_soon: string
      busy: string
      exit_not_enabled: string
      exit_is_node: string
      access_denied: string
      credentials_incomplete: string
      internal: string
    }
    group: {
      notFound: string
      nameTaken: string
      builtin: string
    }
  }
  confirm: {
    typeName: (args: { name: Arg }) => string
  }
  validate: {
    nameRequired: string
    nameTooLong: (args: { max: Arg }) => string
    nameCharset: string
    nameHyphen: string
    nameAllDigits: string
    groupRequired: string
    groupTooLong: (args: { max: Arg }) => string
    groupCharset: string
    titleRequired: string
    titleTooLong: (args: { max: Arg }) => string
    cidrRequired: string
    cidrFormat: string
    cidrTooSmall: (args: { maxPrefix: Arg }) => string
    ipFormat: string
    ipOutOfRange: (args: { cidr: Arg }) => string
    ipReserved: string
    portFormat: string
    socketAddrFormat: string
    socketAddrUnspecified: string
    cidrListItem: (args: { item: Arg }) => string
    portListItem: (args: { item: Arg }) => string
    portListEmpty: string
    positiveInt: string
    byteSize: string
    dayOfMonth: (args: { max: Arg }) => string
    required: string
    pickNode: string
  }
  time: {
    justNow: string
    now: string
    secondsAgo: (args: { n: Arg }) => string
    minutesAgo: (args: { n: Arg }) => string
    hoursAgo: (args: { n: Arg }) => string
    daysAgo: (args: { n: Arg }) => string
    lessThanMinute: string
    minutes: (args: { n: Arg }) => string
    hours: (args: { n: Arg }) => string
    days: (args: { n: Arg }) => string
  }
  select: {
    nodePlaceholder: string
    nodeSearch: string
    nodeEmpty: string
  }
  signIn: {
    title: string
    tokenLabel: string
    show: string
    hide: string
    remember: string
    submit: string
    empty: string
    expired: string
    signedOut: string
    lostTitle: string
    lostBody: string
    lostCommand: string
  }
  nav: {
    label: string
    console: string
    overview: string
    nodes: string
    groupControl: string
    groups: string
    access: string
    groupAccess: string
    proxies: string
    forwards: string
    groupDiagnose: string
    topology: string
    diagnosis: string
    groupManage: string
    pairs: string
    network: string
    settings: string
    collapse: string
    expand: string
    openMenu: string
    closeMenu: string
    expandGroup: (args: { name: Arg }) => string
    collapseGroup: (args: { name: Arg }) => string
    signOut: string
    skipToContent: string
    breadcrumb: string
  }
  switcher: {
    label: string
    current: string
    nodes: (args: { n: Arg }) => string
    manage: string
    heading: string
    switched: (args: { name: Arg }) => string
  }
  version: {
    footerController: (args: { version: Arg }) => string
    footerWeb: (args: { version: Arg }) => string
    mismatch: (args: { controller: Arg; web: Arg }) => string
    mismatchShort: string
    newer: (args: { version: Arg }) => string
    newerHint: (args: { version: Arg }) => string
    newerLink: string
    aboutController: string
    aboutWeb: string
    metrics: string
    metricsHint: string
  }
  capability: {
    relay: {
      name: string
      full: string
      short: string
    }
    exit: {
      name: string
      full: string
      short: string
    }
    forward: {
      name: string
      full: string
      short: string
    }
  }
  declare: {
    howTo: string
    hide: string
    notDeclared: (args: { node: Arg }) => string
    step1: (args: { node: Arg }) => string
    step2: string
    step3: string
    orConfig: string
    waiting: string
    arrived: string
    copyCommand: string
  }
  networks: {
    title: string
    subtitle: string
    sectionsLabel: string
    modifiedCount: (args: { n: Arg }) => string
    switchTo: (args: { name: Arg }) => string
    nodes: (args: { n: Arg }) => string
    createdAt: string
    create: string
    welcomeTitle: string
    createTitle: string
    createSubmit: string
    created: (args: { name: Arg }) => string
    nameLabel: string
    nameHint: (args: { suffix: Arg }) => string
    namePlaceholder: string
    cidrLabel: string
    cidrHint: string
    cidrOverlaps: (args: { other: Arg; otherCidr: Arg }) => string
    cidrShared: string
    noteDefaultRule: string
    noteIsolation: string
    basics: string
    domainLabel: string
    expand: string
    expandTitle: (args: { name: Arg }) => string
    expandLead: (args: { cidr: Arg }) => string
    expandLabel: string
    expandNotSuperset: (args: { cidr: Arg }) => string
    expandSubmit: string
    expanded: (args: { cidr: Arg }) => string
    routing: string
    routingLabel: string
    routingOverridden: (args: { n: Arg }) => string
    routingDirectFirst: string
    routingDirectFirstDesc: string
    routingLowestCost: string
    routingLowestCostDesc: string
    othersTitle: string
    nodesLabel: string
    hopsDesc: string
    hopsLabel: string
    hops: (args: { n: Arg }) => string
    reachLabel: string
    reachAny: string
    reachAnyDesc: string
    reachDirectOnly: string
    reachDirectOnlyDesc: string
    reachRelayOnly: string
    reachRelayOnlyDesc: string
    classLabel: string
    classHint: string
    saveSettings: string
    settingsSaved: string
    connection: string
    ackThresholdLabel: string
    ackThresholdDesc: string
    ackThresholdHint: string
    ackThresholdUnit: string
    ackDelayLabel: string
    ackDelayDesc: string
    ackDelayHint: string
    ackDelayUnit: string
    adapter: string
    adapterUnsupported: string
    offloadLabel: string
    offloadDesc: string
    offloadHint: string
    mtuLabel: string
    mtuDesc: string
    mtuHint: string
    mtuUnit: string
    bundleLabel: string
    bundleDesc: string
    bundleHint: string
    switchOn: string
    switchOff: string
    wholeNumberBetween: (args: { max: Arg; min: Arg }) => string
    danger: string
    dangerTitle: string
    dangerBody: string
    dangerNotEmpty: (args: { n: Arg }) => string
    viewNodes: string
    deleteButton: string
    deleteTitle: (args: { name: Arg }) => string
    deleteBody: (args: { proxies: Arg; rules: Arg; tokens: Arg }) => string
    deleteConfirm: string
    deleted: (args: { name: Arg }) => string
    notFoundTitle: string
    goTo: (args: { name: Arg }) => string
  }
  nodes: {
    title: string
    subtitle: string
    add: string
    searchPlaceholder: string
    filterAll: string
    filterOnline: string
    filterOffline: string
    filterStatus: string
    filter: string
    filterGroups: string
    filterRoles: string
    filterPlatforms: string
    filterNoGroups: string
    activeFilters: string
    removeFilter: (args: { label: Arg }) => string
    chipGroup: (args: { group: Arg }) => string
    chipRole: (args: { role: Arg }) => string
    chipPlatform: (args: { platform: Arg }) => string
    chipSearch: (args: { text: Arg }) => string
    clearAll: string
    colName: string
    colAddress: string
    colGroups: string
    colSeen: string
    colVersion: string
    selectAll: string
    selectOne: (args: { name: Arg }) => string
    addGroups: string
    editGroupsOf: (args: { name: Arg }) => string
    never: string
    neverTip: string
    roleRelay: string
    roleRelayAttached: (args: { n: Arg }) => string
    roleExit: string
    noUdp: string
    noUdpTip: string
    roleExitUsers: (args: { n: Arg }) => string
    emptyTitle: string
    noMatches: string
    loadFailed: string
    menuDetails: string
    menuRename: string
    menuGroups: string
    menuDelete: string
    selected: (args: { n: Arg }) => string
    batchAddGroup: string
    batchRemoveGroup: string
    batchDelete: string
    batchCancel: string
    batchAddTitle: (args: { n: Arg }) => string
    batchRemoveTitle: (args: { n: Arg }) => string
    batchGroupLabel: string
    batchNotInGroups: string
    batchRemoveNote: string
    batchAddSubmit: string
    batchRemoveSubmit: string
    batchAdded: (args: { group: Arg; n: Arg }) => string
    batchRemoved: (args: { group: Arg; n: Arg }) => string
    batchDeleteTitle: (args: { n: Arg }) => string
    batchDeleteBody: string
    batchDeleteConfirm: string
    batchDeleted: (args: { n: Arg }) => string
    batchDeleteFailed: (args: { failed: Arg; ok: Arg; reason: Arg }) => string
    renameTitle: (args: { name: Arg }) => string
    renameLabel: string
    renameHint: string
    renameSubmit: string
    renamed: (args: { name: Arg }) => string
    rename: string
    groupsTitle: (args: { name: Arg }) => string
    groupsHint: string
    groupsSaved: string
    groupsDone: string
    deleteTitle: (args: { name: Arg }) => string
    deleteLead: string
    deleteRefs: (args: { list: Arg }) => string
    deleteRefsForwards: (args: { n: Arg }) => string
    deleteRefsProxies: (args: { n: Arg }) => string
    deleteRefsPairs: (args: { n: Arg }) => string
    deleteCooldown: (args: { days: Arg; ip: Arg; name: Arg }) => string
    deleteConfirm: string
    deleted: (args: { name: Arg }) => string
    issue: {
      relayOffline: string
      exitOffline: string
      pinnedGone: (args: { names: Arg }) => string
    }
    detail: {
      notFoundTitle: string
      backToList: string
      loadFailed: string
      tabOverview: string
      tabRelay: string
      tabExit: string
      tabForward: string
      tabRoutes: string
      more: string
      succeed: string
      info: string
      hostname: string
      hostnameNone: string
      hostnameHint: string
      fqdn: string
      virtualIp: string
      editIp: string
      key: string
      system: string
      egressIp: string
      region: string
      version: string
      joined: string
      lastSeen: string
      onlineNow: string
      config: string
      configSynced: (args: { version: Arg }) => string
      configPending: (args: { acked: Arg; current: Arg }) => string
      configPendingOffline: string
      configPendingOnline: string
      mappingVaries: string
      mappingVariesNoRelay: string
      groups: string
      groupsDesc: string
      advanced: string
      vnet: {
        title: string
        state: {
          installed: string
          off: string
          failed: string
          unsupported: string
          unknown: string
        }
        unknownOffline: string
        unknownWaiting: string
        unknownOld: string
        offDesc: string
        unsupportedDesc: string
        failedDesc: string
        device: string
        mtu: string
        mtuValue: (args: { bytes: Arg }) => string
        mtuHint: string
        cause: string
        names: string
        namesResolved: string
        namesNoResolver: string
        namesNoResolverHint: string
        namesFailed: (args: { cause: Arg }) => string
        traffic: string
        sent: (args: { bytes: Arg; packets: Arg }) => string
        received: (args: { bytes: Arg; packets: Arg }) => string
        dropped: string
        drop: {
          bad_source: string
          bad_destination: string
          not_allowed: string
          unreachable: string
          malformed: string
        }
        dropHint: {
          bad_source: string
          bad_destination: string
          not_allowed: string
          unreachable: string
          malformed: string
        }
        dropValue: (args: { count: Arg; label: Arg }) => string
        howOff: string
        howOn: string
        causes: {
          administrator: string
          root: string
          missing: (args: { what: Arg }) => string
          noDevice: (args: { detail: Arg }) => string
          driverMissing: (args: { path: Arg }) => string
          deviceFailed: (args: { detail: Arg }) => string
          programMissing: (args: { program: Arg }) => string
          programPackage: {
            nft: string
            ip: string
          }
          programMissingPackage: (args: { pkg: Arg; program: Arg }) => string
          commandFailed: (args: { detail: Arg; program: Arg }) => string
          portInUse: (args: { address: Arg }) => string
          bindFailed: (args: { address: Arg; detail: Arg }) => string
          rangeInUse: (args: { what: Arg }) => string
          unknown: string
        }
      }
      declaredReady: string
      offlineNote: string
      enabled: string
      save: string
      relayTitle: string
      relayDesc: string
      relaySwitch: (args: { name: Arg }) => string
      relayUdp: string
      relayTcp: string
      relayBandwidth: (args: { mbps: Arg }) => string
      relayUnlimited: string
      relayAttachedTip: string
      relayChecking: string
      reachTitle: string
      reachOk: (args: { addr: Arg; protocol: Arg; rtt: Arg }) => string
      reachFail: (args: { addr: Arg; error: Arg; protocol: Arg }) => string
      reachSomeFail: string
      reachDismiss: string
      statAddress: string
      relayConnectedTitle: string
      relayRankTip: string
      relayRankFirst: string
      relayRankBackup: string
      statState: string
      relayPairsTitle: (args: { name: Arg }) => string
      relayPairsTip: string
      relayPairsNone: (args: { name: Arg }) => string
      relayPairsMatrix: string
      relayBoth: string
      relayOneWay: string
      relayLinksTitle: string
      relayLinksTip: string
      relayLinksBackbone: string
      relayLinkDown: string
      relayVia: (args: { path: Arg }) => string
      relayLinkStats: (args: { jitter: Arg; loss: Arg }) => string
      relayConnectedNone: string
      relayPinnedTag: string
      relayNotConnected: string
      relayNoAddressYet: string
      relayDeclareBefore: (args: { name: Arg }) => string
      relayDeclareArg: string
      relayDeclareAfter: string
      relayBandwidthEdit: string
      relayBandwidthSaved: string
      relayAddressLabel: string
      relayAddressAuto: string
      relayNoAddress: string
      relayFormBandwidth: string
      relayPortReminder: (args: { port: Arg }) => string
      relayEnable: string
      relayEnabledToast: (args: { name: Arg }) => string
      relayDisabledToast: (args: { name: Arg }) => string
      relayOffTitle: (args: { name: Arg }) => string
      relayOffOnly: (args: { name: Arg }) => string
      relayOffAttached: (args: { n: Arg }) => string
      relayOffPinned: (args: { n: Arg }) => string
      relayOffGeneric: string
      relayOffConfirm: string
      exitProxies: (args: { n: Arg }) => string
      exitTitle: string
      exitDesc: string
      exitSwitch: (args: { name: Arg }) => string
      exitPortsAny: string
      exitPorts: (args: { ports: Arg }) => string
      exitLanOn: string
      exitLanOff: string
      exitUpstream: (args: { addr: Arg }) => string
      exitQuota: (args: { day: Arg; limit: Arg }) => string
      exitFamilyIpv4: string
      exitFamilyIpv6: string
      exitConnects: (args: { n: Arg }) => string
      exitFormPorts: string
      exitFormPortsLimited: string
      exitFormPortsAny: string
      exitFormPortsHint: string
      exitDns: string
      exitDnsHint: string
      exitDnsLegacy: string
      exitInternet: string
      exitInternetHint: string
      exitInterface: string
      exitInterfaceHint: string
      exitNoInterfaces: string
      exitMissingInterface: string
      exitLocalInterface: string
      exitNoInterface: string
      exitSubnets: string
      exitSubnetsHint: string
      exitSubnetsInvalid: string
      exitDomains: string
      exitDomainsHint: string
      exitDomainsInvalid: string
      exitFormLan: string
      exitFormLanHint: string
      exitFormQuota: string
      exitFormQuotaHint: string
      exitFormQuotaUnit: string
      exitFormResetDay: string
      exitFormResetDayHint: string
      exitFormFamily: string
      exitFormFamilyAny: string
      exitFormFamilyIpv4: string
      exitFormFamilyIpv6: string
      exitFormFamilyHint: string
      exitFormConnects: string
      exitFormConnectsUnit: string
      exitFormConnectsHint: string
      exitFormClass: string
      exitFormClassNone: string
      exitFormMore: string
      exitFormUpstream: string
      exitFormUpstreamHint: string
      exitEnable: string
      exitEnabledToast: (args: { name: Arg }) => string
      exitSavedToast: string
      exitDisabledToast: (args: { name: Arg }) => string
      exitLanTitle: (args: { name: Arg }) => string
      exitLanBody: (args: { name: Arg }) => string
      exitLanConfirm: string
      exitOffTitle: (args: { name: Arg }) => string
      exitOffBody: string
      exitOffConfirm: string
      exitOffActive: (args: { n: Arg }) => string
      exitResetBefore: string
      exitResetAfter: string
      exitUsageTitle: string
      exitUsersTitle: string
      exitUsersRules: string
      exitUsersNone: string
      exitNotAllowed: string
      exitPortsTitle: string
      exitPortsDesc: string
      exitPortsSwitch: (args: { name: Arg }) => string
      exitPortsAdd: string
      exitPortsCommon: string
      exitPortsRemove: (args: { port: Arg }) => string
      exitPortsHelp: string
      upstreamTitle: string
      upstreamDesc: string
      upstreamSwitch: (args: { name: Arg }) => string
      upstreamAddr: string
      upstreamAddrHint: string
      upstreamDiagUsers: string
      upstreamDiagProxy: string
      upstreamDiagSeesProxy: string
      upstreamDiagOn: string
      forwardTitle: string
      forwardDesc: string
      forwardDeclared: string
      forwardNotDeclared: string
      forwardSwitch: (args: { name: Arg }) => string
      forwardOnToast: (args: { name: Arg }) => string
      forwardOffToast: (args: { name: Arg }) => string
      forwardOffTitle: (args: { name: Arg }) => string
      forwardOffBody: (args: { n: Arg }) => string
      forwardOffConfirm: string
      forwardPaused: (args: { n: Arg }) => string
      forwardCount: (args: { n: Arg }) => string
      rowBandwidth: string
      withdrawnNote: string
      routingLabel: string
      routingInherit: (args: { value: Arg }) => string
      routingDirectFirst: string
      routingLowestCost: string
      routingHint: string
      reachLabel: string
      reachInherit: (args: { value: Arg }) => string
      reachAny: string
      reachDirectOnly: string
      reachRelayOnly: string
      reachHint: string
      dialOutOnly: string
      dialOutOnlyHint: string
      autoUpdate: string
      autoUpdateHint: string
      autoUpdateGlobalOff: string
      autoUpdateSettings: string
      pinnedLabel: string
      pinnedHint: (args: { max: Arg }) => string
      pinnedAuto: string
      pinnedSearch: string
      pinnedNone: string
      pinnedNotRelay: string
      settingSaved: string
      ipTitle: (args: { name: Arg }) => string
      ipLabel: string
      ipHint: (args: { cidr: Arg }) => string
      ipWarning: string
      ipSubmit: string
      ipChanged: (args: { ip: Arg }) => string
      succeedTitle: (args: { name: Arg }) => string
      succeedLabel: string
      succeedPlaceholder: string
      succeedOnline: string
      succeedInherits: (args: { predecessor: Arg; successor: Arg }) => string
      succeedNotInherits: string
      succeedDeletes: (args: { predecessor: Arg }) => string
      succeedSubmit: string
      succeedConfirmTitle: (args: { predecessor: Arg; successor: Arg }) => string
      succeedConfirm: string
      succeeded: (args: { name: Arg }) => string
      colSince: string
      colSinceTip: string
      rowStale: (args: { age: Arg }) => string
      routesOffline: string
      routesEmpty: string
      routesLoadFailed: string
      routesModeLabel: string
      routesColMode: string
      routesColVia: string
      routesColNextHopIp: string
      routesViaChain: (args: { chain: Arg }) => string
      routesView: string
      routesViewTable: string
      routesViewStar: string
      routesStar: (args: { name: Arg }) => string
      routesStarPeer: (args: { how: Arg; name: Arg }) => string
      routesColProtocol: string
      routesColLength: string
      routesGroupNow: (args: { mode: Arg }) => string
      routesDelta: (args: { delta: Arg }) => string
      routesColOther: (args: { mode: Arg }) => string
      routesGroupOtherTip: string
      routesRecompute: (args: { mode: Arg }) => string
      routesP2P: string
      routesRelay: string
      routesColTraffic: string
      colPeer: string
      colPath: string
      colRtt: string
      viaDirect: string
      viaRelay: (args: { names: Arg }) => string
      viaNone: string
      rttUnknown: string
      routesOnTopology: string
      routesDiagnose: string
      nodeLog: string
      relatedManage: string
    }
  }
  addNode: {
    title: string
    optionsTitle: string
    groupsLabel: string
    groupsHint: string
    declareLabel: string
    declareRelay: string
    declareRelayHint: string
    declareExit: string
    declareNote: string
    ttlLabel: string
    ttl1h: string
    ttl24h: string
    ttl7d: string
    ipLabel: string
    ipHint: string
    successorLabel: string
    successorClear: string
    successorHint: string
    successorPlaceholder: string
    successorEmpty: string
    successorNoIp: string
    lockedNote: string
    platformLabel: string
    platform: {
      linux_x86_64: string
      linux_aarch64: string
      macos_aarch64: string
      macos_x86_64: string
      windows_x86_64: string
    }
    step1: string
    step1Windows: string
    step1Releases: string
    copyInstall: string
    step2: string
    generate: string
    generated: (args: { remaining: Arg }) => string
    shownOnce: string
    regenerate: string
    regenerateHint: string
    regenerated: string
    revoke: string
    revokeHint: string
    revoked: string
    step3: string
    step3Join: string
    step3Run: string
    step3RunHint: string
    tokenPlaceholder: string
    copyCommand: string
    copyToken: string
    copyDisabled: string
    joinCommandLabel: string
    waiting: string
    stuck: string
    stuckCommand: string
    stuckController: string
    stuckToken: string
    joined: (args: { ip: Arg; name: Arg }) => string
    joinedHostname: (args: { hostname: Arg }) => string
    joinedHint: string
    viewNode: string
    addAnother: string
    expired: string
    gone: string
    done: string
    closeWhileWaitingTitle: string
    closeWhileWaitingBody: string
    closeWhileWaitingConfirm: string
    closeWhileWaitingCancel: string
  }
  groups: {
    title: string
    subtitle: string
    create: string
    loadFailed: string
    colName: string
    colNodes: string
    colRules: string
    searchPlaceholder: string
    noMatch: string
    builtin: string
    builtinTip: string
    membersOf: (args: { name: Arg }) => string
    allMembers: string
    noMembers: string
    addMember: string
    addMemberTo: (args: { name: Arg }) => string
    noCandidates: string
    removeMember: (args: { group: Arg; node: Arg }) => string
    added: (args: { group: Arg; node: Arg }) => string
    removed: (args: { group: Arg; node: Arg }) => string
    menuMembers: string
    rulesOf: (args: { name: Arg }) => string
    noRules: string
    menuRename: string
    menuDelete: string
    nameLabel: string
    createTitle: string
    createSubmit: string
    created: (args: { name: Arg }) => string
    renameTitle: (args: { name: Arg }) => string
    renameSubmit: string
    renamed: (args: { from: Arg; to: Arg }) => string
    deleteTitle: (args: { name: Arg }) => string
    deleteImpactNodes: (args: { nodes: Arg }) => string
    deleteImpactRules: (args: { rules: Arg }) => string
    deleteImpactBoth: (args: { nodes: Arg; rules: Arg }) => string
    deleteConfirm: string
    deleted: (args: { name: Arg }) => string
    focusMissing: (args: { id: Arg }) => string
    picker: {
      pickOne: string
      search: string
      options: string
      remove: (args: { group: Arg }) => string
      allTip: string
      noneFound: string
      noGroups: string
      nodes: (args: { n: Arg }) => string
      manage: string
    }
  }
  rules: {
    bothSr: string
    oneWaySr: string
  }
  access: {
    title: string
    subtitle: string
    check: string
    newRule: string
    loadFailed: string
    viewLabel: string
    viewList: string
    viewGraph: string
    searchPlaceholder: string
    noMatch: string
    clearGroupFilter: (args: { group: Arg }) => string
    colName: string
    colEnabled: string
    colSource: string
    colDirection: string
    colTarget: string
    unnamed: string
    directionBoth: string
    directionOneWay: string
    members: (args: { n: Arg }) => string
    unconnectedNotice: (args: { n: Arg; names: Arg }) => string
    ruleSwitch: (args: { label: Arg }) => string
    ruleActions: (args: { label: Arg }) => string
    defaultBadge: string
    defaultTip: string
    allOpenNotice: string
    emptyTitle: string
    restoreDefault: string
    restored: string
    menuEdit: string
    menuDelete: string
    enabledToast: (args: { label: Arg }) => string
    disabledToast: (args: { label: Arg }) => string
    deletedToast: (args: { label: Arg }) => string
    disableTitle: (args: { label: Arg }) => string
    deleteTitle: (args: { label: Arg }) => string
    lossBody: (args: { pairs: Arg }) => string
    lossAll: string
    disableConfirm: string
    deleteConfirm: string
    dialog: {
      createTitle: string
      editTitle: string
      srcLabel: string
      dstLabel: string
      directionLabel: string
      both: string
      oneWay: string
      nodesOf: (args: { group: Arg; n: Arg }) => string
      nodesOfAll: (args: { n: Arg }) => string
      sentenceBoth: (args: { a: Arg; b: Arg }) => string
      sentenceSame: (args: { a: Arg }) => string
      sentenceOneWay: (args: { a: Arg; b: Arg }) => string
      oneWayNote: string
      impactGain: (args: { pairs: Arg }) => string
      impactLoss: (args: { pairs: Arg }) => string
      impactBoth: (args: { gain: Arg; loss: Arg }) => string
      impactNone: string
      impactDisabled: string
      emptyGroup: string
      duplicate: (args: { label: Arg }) => string
      nameLabel: string
      enabledLabel: string
      submitCreate: string
      submitEdit: string
      created: (args: { label: Arg }) => string
      saved: (args: { label: Arg }) => string
      groupRequired: string
    }
    graph: {
      title: string
      viewLabel: string
      byGroup: string
      byNode: string
      edgeHint: string
      members: (args: { n: Arg }) => string
      online: (args: { n: Arg }) => string
      columnSource: string
      columnTarget: string
      unusedGroups: (args: { names: Arg }) => string
      groupNodeLabel: (args: { group: Arg; n: Arg }) => string
      edgeLabel: (args: { label: Arg; state: Arg }) => string
      edgeEnabled: string
      edgeDisabled: string
      legendBoth: string
      legendOneWay: string
      legendDisabled: string
      unacked: (args: { names: Arg }) => string
      unackedBadge: (args: { n: Arg }) => string
      loadFailed: string
      nodePick: string
      nodePickLabel: string
      reachableBy: (args: { n: Arg }) => string
      canReach: (args: { n: Arg }) => string
      nobody: string
      more: (args: { n: Arg }) => string
      focusLabel: (args: { name: Arg }) => string
      peerLabel: (args: { name: Arg; rules: Arg }) => string
      nodePending: string
      canvasGroup: string
      canvasNode: string
      flow: {
        nodeDefault: string
        nodeKeyboardDisabled: string
        nodeMoved: (args: { direction: Arg; x: Arg; y: Arg }) => string
        directions: {
          up: string
          down: string
          left: string
          right: string
        }
        edgeDefault: string
        controls: string
        zoomIn: string
        zoomOut: string
        fitView: string
        interactive: string
        minimap: string
        handle: string
      }
    }
    checker: {
      title: string
      from: string
      to: string
      swap: string
      pickTwo: string
      same: string
      direction: (args: { from: Arg; to: Arg }) => string
      allowed: string
      denied: string
      byRules: (args: { labels: Arg }) => string
      noRule: string
      groupsOf: (args: { groups: Arg; node: Arg }) => string
      noGroups: string
      createRule: string
      loadFailed: string
    }
  }
  overview: {
    title: string
    loadFailed: string
    statusOk: string
    statusAllOffline: string
    statusIssues: (args: { n: Arg }) => string
    attention: string
    howToFix: string
    hideFix: string
    view: string
    viewNode: string
    viewRules: string
    viewRoutes: string
    unreachableNoRelay: (args: { a: Arg; b: Arg }) => string
    unreachableWithRelay: (args: { a: Arg; b: Arg }) => string
    fix: {
      optionA: string
      optionB: string
      goNodes: string
      addNode: string
    }
    relayOffline: (args: { name: Arg }) => string
    exitOffline: (args: { name: Arg }) => string
    forwardBlocked: (args: { name: Arg; state: Arg }) => string
    proxyBroken: (args: { name: Arg; state: Arg }) => string
    quotaNearly: (args: { name: Arg; percent: Arg }) => string
    quotaExhausted: (args: { name: Arg }) => string
    exitDegraded: (args: { name: Arg; state: Arg }) => string
    map: {
      canvas: string
      view: string
      byNode: string
      byGroup: string
      pickNode: string
      pickGroup: string
      members: (args: { n: Arg }) => string
      both: string
      oneWay: string
      disabled: string
      noRules: string
      ruleLabel: (args: { how: Arg; rule: Arg }) => string
      flowBoth: (args: { a: Arg; b: Arg }) => string
      flowOut: (args: { a: Arg; b: Arg }) => string
      flowIn: (args: { a: Arg; b: Arg }) => string
      groupLabel: (args: { group: Arg; n: Arg }) => string
      loadFailed: string
    }
    guide: {
      title: string
      step1: string
      step2: string
      step3: string
      done: string
      current: string
      step2Tip: (args: { option: Arg }) => string
      step3Body: string
      live: string
      slotFirst: string
      slotSecond: string
      waiting: string
      notYet: string
      joinedOnline: string
      joinedOffline: string
    }
  }
  exits: {
    usersTip: string
    goNodes: string
    health: {
      ok: string
      degraded: string
      unknown: string
      offline: string
      draining: string
      okDetail: (args: { failures: Arg; requests: Arg }) => string
      degradedDetail: (args: { failures: Arg; requests: Arg }) => string
      unknownDetail: string
      offlineDetail: string
      drainingDetail: (args: { active: Arg }) => string
      degradedShort: (args: { failures: Arg; requests: Arg }) => string
      rule: string
    }
    quotaResets: (args: { day: Arg }) => string
    quotaLabel: (args: { name: Arg }) => string
    usageTraffic: string
    usageNone: string
    usageNoneHint: string
    usageTip: string
    rowTraffic: string
    rowRequests: string
    rowActive: string
    rowFailedTarget: string
    rowRefused: string
    rowRefusedHint: string
    rowFailedExit: string
    rowAborted: string
    rowAge: string
    hold: {
      title: string
      body: (args: { name: Arg }) => string
      detected: (args: { age: Arg }) => string
      resume: string
      resumeTitle: (args: { name: Arg }) => string
      resumeBody: string
      resumeConfirm: string
      resumed: string
    }
    split: {
      title: string
      notice: string
      loadFailed: string
      revision: (args: { n: Arg }) => string
      baseRevision: (args: { n: Arg }) => string
      conflict: string
      reload: string
      discardAndReload: string
      previewChanged: string
      nodesChanged: string
      order: string
      empty: string
      add: string
      clear: string
      rule: (args: { n: Arg }) => string
      up: string
      down: string
      match: string
      cidr: string
      domain: string
      application: string
      otherwise: string
      action: string
      gateways: string
      direct: string
      block: string
      gateway: string
      mesh: string
      legacy: string
      reason: {
        unavailable: string
        unauthorized: string
        offline: string
        no_vnet: string
      }
      preview: string
      beforePreview: string
      source: string
      via: string
      vnet: string
      proxy: string
      target: string
      check: string
    }
  }
  forwards: {
    title: string
    subtitle: string
    create: string
    loadFailed: string
    colStatus: string
    colName: string
    colListen: string
    colTarget: string
    colEnabled: string
    colUse: string
    picked: (args: { port: Arg }) => string
    pickedPending: string
    pickedHint: string
    focusMissing: (args: { id: Arg }) => string
    unnamed: string
    toggle: (args: { name: Arg }) => string
    toggleBlocked: string
    status: {
      active: string
      activeDetail: string
      disabled: string
      targetNotDeclared: string
      targetNotDeclaredDetail: (args: { target: Arg }) => string
      targetOff: string
      targetOffDetail: (args: { target: Arg }) => string
      unknown: string
      accessDenied: string
      accessDeniedDetail: (args: { listen: Arg; target: Arg }) => string
      targetNotAllowed: string
      targetNotAllowedDetail: string
      listenerOffline: string
      listenerOfflineDetail: (args: { listen: Arg }) => string
      targetOffline: string
      targetOfflineDetail: (args: { target: Arg }) => string
    }
    statusCaveat: string
    menuEdit: string
    menuCopy: string
    menuDelete: string
    addressCopied: string
    enabledToast: (args: { name: Arg }) => string
    disabledToast: (args: { name: Arg }) => string
    deleteTitle: (args: { name: Arg }) => string
    deleteBody: (args: { bind: Arg; listen: Arg }) => string
    deleteActive: (args: { n: Arg }) => string
    deleteConfirm: string
    deleted: (args: { name: Arg }) => string
    emptyTitle: string
    emptyBody: string
    flow: {
      device: string
      listen: string
      target: string
      service: string
    }
    emptyNoNodes: string
    noTargets: string
    noTargetsSwitchBody: string
    noTargetsBody: string
    dialog: {
      createTitle: string
      editTitle: (args: { name: Arg }) => string
      listenSide: string
      targetSide: string
      node: string
      who: string
      whoSelf: string
      whoSelfDesc: string
      whoMesh: string
      whoMeshDesc: (args: { ip: Arg }) => string
      whoMeshDescNoNode: string
      whoOpen: string
      openWarning: string
      address: string
      addressHint: string
      allowFrom: string
      allowFromHint: string
      port: string
      portPlaceholder: string
      portMeshRequired: string
      classLabel: string
      protocol: string
      tcp: string
      udp: string
      targetOff: (args: { name: Arg }) => string
      targetTurnOn: string
      targetHowTo: (args: { name: Arg }) => string
      targetAddress: string
      targetSelf: string
      targetLan: string
      targetIp: string
      targetPort: string
      name: string
      checkAllowed: (args: { listen: Arg; rules: Arg; target: Arg }) => string
      checkDenied: (args: { listen: Arg; target: Arg }) => string
      submitCreate: string
      submitEdit: string
      created: (args: { bind: Arg; listen: Arg }) => string
      createdPicked: (args: { listen: Arg }) => string
      createdDisabled: string
      saved: string
      arrow: string
    }
  }
  listen: {
    pending: string
    pendingDetail: (args: { node: Arg }) => string
    offline: string
    offlineDetail: (args: { node: Arg }) => string
    listening: string
    virtual: string
    virtualDetail: string
    portInUse: string
    portInUseDetail: (args: { node: Arg; port: Arg }) => string
    failed: string
    failedDetail: (args: { bind: Arg; node: Arg }) => string
    unsupported: string
    unsupportedDetail: (args: { node: Arg }) => string
    unknown: string
    unknownDetail: string
    connections: (args: { n: Arg }) => string
    sessions: (args: { n: Arg }) => string
    trafficTip: string
    builtin: string
    builtinTip: string
  }
  serviceClass: {
    auto: string
    interactive: string
    reliable: string
    bulk: string
    autoDesc: string
    interactiveDesc: string
    reliableDesc: string
    bulkDesc: string
    inheritNetwork: (args: { value: Arg }) => string
    value: (args: { name: Arg }) => string
  }
  pairs: {
    title: string
    subtitle: string
    loadFailed: string
    colPair: string
    colKeepAlive: string
    keepAliveHint: string
    toggle: (args: { a: Arg; b: Arg }) => string
    on: (args: { a: Arg; b: Arg }) => string
    off: (args: { a: Arg; b: Arg }) => string
    colCongestion: string
    congestionTip: string
    congestion: {
      default: string
      bbr: string
      cubic: string
    }
    congestionSelect: (args: { a: Arg; b: Arg }) => string
    congestionChanged: (args: { a: Arg; b: Arg; value: Arg }) => string
    colSetting: string
    settingDefault: string
    settingCustom: string
    remove: string
    removeFor: (args: { a: Arg; b: Arg }) => string
    removed: (args: { a: Arg; b: Arg }) => string
    emptyTitle: string
    defaultNote: string
    searchPlaceholder: string
    showLabel: string
    showAll: string
    showCustom: string
    noMatches: string
  }
  settings: {
    title: string
    subtitle: string
    tabsLabel: string
    tabSession: string
    tabMcp: string
    tabLog: string
    tabAbout: string
    session: {
      title: string
      stored: string
      tabOnly: string
      signOut: string
      resetTitle: string
      resetService: string
    }
    mcp: {
      endpointTitle: string
      endpointBody: string
      title: string
      body: string
      issue: string
      loadFailed: string
      emptyTitle: string
      emptyBody: string
      colName: string
      colState: string
      colScopes: string
      colNetwork: string
      colExpires: string
      state: {
        active: string
        expired: string
        revoked: string
      }
      revokedAt: (args: { time: Arg }) => string
      anyNetwork: string
      networkGone: (args: { id: Arg }) => string
      remaining: (args: { remaining: Arg }) => string
      scopeNames: {
        read: string
        nodes_enroll: string
        nodes_write: string
        config_write: string
        tests_run: string
        updates_write: string
        networks_write: string
      }
      scopeHints: {
        read: string
        nodes_enroll: string
        nodes_write: string
        config_write: string
        tests_run: string
        updates_write: string
        networks_write: string
      }
      scopeTip: (args: { hint: Arg; name: Arg }) => string
      revoke: string
      revokeFor: (args: { name: Arg }) => string
      revokeTitle: (args: { name: Arg }) => string
      revokeBody: string
      revokeConfirm: string
      revoked: (args: { name: Arg }) => string
      dialog: {
        title: string
        submit: string
        name: string
        nameHint: string
        namePlaceholder: string
        network: string
        networkHint: string
        scopes: string
        globalOnly: string
        lifetime: string
        lifetimeHint: (args: { days: Arg }) => string
      }
      issued: {
        title: string
        summary: (args: { expires: Arg; name: Arg; network: Arg; scopes: Arg }) => string
        summaryAnyNetwork: (args: { expires: Arg; name: Arg; scopes: Arg }) => string
        token: string
        copyToken: string
        shownOnce: string
        claude: string
        copyCommand: string
        otherClients: (args: { endpoint: Arg }) => string
      }
      errors: {
        nameMalformed: (args: { max: Arg }) => string
        scopesEmpty: string
        scopesGlobal: string
        scopesUnknown: string
        networkGone: string
        lifetime: (args: { days: Arg }) => string
      }
    }
    log: {
      title: string
      loadFailed: string
      colTime: string
      colNetwork: string
      colEvent: string
      global: string
      deletedNetwork: (args: { id: Arg }) => string
      searchPlaceholder: string
      filterNetwork: string
      allNetworks: string
      filterAction: string
      allActions: string
      kindAll: (args: { kind: Arg }) => string
      refChip: (args: { label: Arg }) => string
      refRemove: (args: { label: Arg }) => string
      filterByRef: (args: { label: Arg }) => string
      refLabels: {
        network: (args: { id: Arg }) => string
        networkNamed: (args: { name: Arg }) => string
        node: (args: { id: Arg }) => string
        nodeNamed: (args: { name: Arg }) => string
        group: (args: { id: Arg }) => string
        token: (args: { id: Arg }) => string
        rule: (args: { id: Arg }) => string
        credential: (args: { id: Arg }) => string
        proxy: (args: { id: Arg }) => string
        forward: (args: { id: Arg }) => string
      }
      refsLabel: string
      actor: {
        mcp: (args: { name: Arg }) => string
        jti: (args: { jti: Arg }) => string
      }
      kinds: {
        admin: string
        mcp: string
        network: string
        node: string
        token: string
        rule: string
        credential: string
        proxy: string
        forward: string
        pair: string
        group: string
        update: string
      }
      actions: {
        admin_token: string
        mcp_token_create: string
        mcp_token_revoke: string
        mcp_key_rotate: string
        network_create: string
        network_update: string
        network_delete: string
        network_exit_hold: string
        network_exit_confirm: string
        network_split_routes_update: string
        node_enroll: string
        node_update: string
        node_delete: string
        node_succeed: string
        node_relay_enable: string
        node_relay_disable: string
        node_relay_withdrawn: string
        node_exit_enable: string
        node_exit_disable: string
        node_exit_withdrawn: string
        node_forward_withdrawn: string
        token_create: string
        token_delete: string
        rule_create: string
        rule_update: string
        rule_delete: string
        credential_create: string
        credential_update: string
        credential_revoke: string
        credential_exhausted: string
        credential_delete: string
        listener_create: string
        listener_update: string
        listener_delete: string
        proxy_create: string
        proxy_update: string
        proxy_delete: string
        forward_create: string
        forward_update: string
        forward_delete: string
        pair_set: string
        pair_delete: string
        group_create: string
        group_rename: string
        group_delete: string
        group_members: string
        update_settings: string
        update_release: string
        update_pause: string
        update_failure: string
        update_resume: string
        update_force: string
        update_force_all: string
        geo_install: string
        geo_remove: string
      }
      sentences: {
        mcpTokenCreate: (args: { id: Arg; name: Arg; network: Arg; scopes: Arg }) => string
        mcpTokenCreateAnyNetwork: (args: { id: Arg; name: Arg; scopes: Arg }) => string
        mcpTokenRevoke: (args: { id: Arg; name: Arg }) => string
        mcpKeyRotate: (args: { revoked: Arg }) => string
      }
      loaded: (args: { n: Arg }) => string
      emptyTitle: string
      noMatches: string
    }
    about: {
      title: string
      loadFailed: string
      key: string
      publicAddr: string
      publicAddrHint: string
      dataDir: string
      dataDirHint: string
      dataDirNone: string
      totals: string
      totalsValue: (args: { networks: Arg; nodes: Arg; online: Arg }) => string
      offline: string
      offlineBody: string
      geoip: string
      geoipSource: string
      city: {
        label: string
        none: string
        installed: (args: { date: Arg; kind: Arg; size: Arg }) => string
        installedManual: (args: { date: Arg; kind: Arg; size: Arg }) => string
        unused: (args: { date: Arg }) => string
        hint: string
        download: string
        update: string
        remove: string
        removed: string
        removeTitle: string
        removeBody: string
        removeConfirm: string
        downloading: (args: { received: Arg }) => string
        downloadingOf: (args: { received: Arg; total: Arg }) => string
        failure: {
          fetch: string
          invalid: string
          storage: string
          unknown: string
        }
      }
    }
  }
  updates: {
    tab: string
    loadFailed: string
    pausedDot: string
    paused: {
      title: (args: { node: Arg; version: Arg }) => string
      titleNodeGone: (args: { version: Arg }) => string
      titleMany: (args: { networks: Arg; version: Arg }) => string
      scope: (args: { networks: Arg }) => string
      reason: string
      hideReason: string
      entry: (args: { network: Arg; node: Arg }) => string
      entryNodeGone: (args: { network: Arg }) => string
      networkGone: (args: { id: Arg }) => string
      resume: string
      resumeTitle: (args: { version: Arg }) => string
      resumeBody: (args: { version: Arg }) => string
      resumeBodyNode: (args: { node: Arg; version: Arg }) => string
      resumeBodyMany: (args: { networks: Arg; version: Arg }) => string
      resumeConfirm: string
      resumed: (args: { version: Arg }) => string
    }
    release: {
      title: string
      latest: (args: { version: Arg }) => string
      none: string
      published: (args: { age: Arg }) => string
      checkedAt: (args: { age: Arg }) => string
      neverChecked: string
      check: string
      checking: string
      upToDate: string
      found: (args: { n: Arg; version: Arg }) => string
      nothingPublished: string
      checkFailed: string
      checkFailedHint: string
      controllerNewer: (args: { controller: Arg; version: Arg }) => string
      controllerTooOld: (args: { controller: Arg; min: Arg }) => string
      packages: string
      colPlatform: string
      colFile: string
      colSize: string
      colState: string
      packageState: {
        not_needed: string
        fetching: string
        cached: string
        failed: string
        unknown: string
      }
      packageStateHint: {
        not_needed: string
        fetching: string
        cached: string
        failed: string
        unknown: string
      }
    }
    auto: {
      title: string
      label: string
      on: string
      off: string
      turnedOn: string
      turnedOff: string
    }
    source: {
      title: string
      summaryDefault: string
      summaryUrl: (args: { url: Arg }) => string
      summaryDir: (args: { dir: Arg }) => string
      trust: string
      kindLabel: string
      kindDefault: string
      kindDefaultHint: string
      kindUrl: string
      kindUrlHint: string
      kindDir: string
      kindDirHint: string
      urlLabel: string
      urlPlaceholder: string
      dirLabel: string
      dirPlaceholder: string
      urlInvalid: string
      dirInvalid: string
      required: string
      save: string
      saved: string
      layout: string
    }
    nodes: {
      title: string
      summaryTotal: (args: { n: Arg }) => string
      summaryUpToDate: (args: { n: Arg }) => string
      summaryUpdating: (args: { n: Arg }) => string
      summaryOutdated: (args: { n: Arg }) => string
      summaryFailed: (args: { n: Arg }) => string
      summaryManual: (args: { n: Arg }) => string
      filter: string
      filterAll: string
      filterBehind: (args: { n: Arg }) => string
      colNode: string
      colVersion: string
      colState: string
      empty: string
      noneBehind: string
      updateAll: string
      updateAllDisabled: string
    }
    state: {
      neverConnected: string
      upToDate: string
      behind: (args: { version: Arg }) => string
      behindNoPackage: (args: { platform: Arg; version: Arg }) => string
      behindControllerTooOld: (args: { min: Arg; version: Arg }) => string
      behindUnknown: (args: { version: Arg }) => string
      available: (args: { version: Arg }) => string
      availableAuto: string
      availableManual: string
      availableOffline: string
      availablePaused: (args: { version: Arg }) => string
      cannotSelf: string
      downloading: (args: { percent: Arg }) => string
      downloadingDetail: (args: { received: Arg; total: Arg; version: Arg }) => string
      verifying: string
      selfCheck: string
      installing: string
      stepDetail: (args: { version: Arg }) => string
      waitingForIdle: string
      waitingForIdleDetail: (args: { version: Arg }) => string
      draining: string
      drainingDetail: (args: { version: Arg }) => string
      restarting: string
      restartingDetail: (args: { version: Arg }) => string
      confirmed: (args: { version: Arg }) => string
      failed: string
      failedRejected: (args: { version: Arg }) => string
      failedNotInstalled: string
      unknownState: string
      ordered: (args: { version: Arg; when: Arg }) => string
      orderedLabel: string
      waitingPackage: string
      waitingPackageDetail: (args: { platform: Arg }) => string
      waitingRelayTurn: string
      waitingRelayTurnDetail: string
      waitingUnknown: string
      lastFailed: string
      lastFailedDetail: (args: { age: Arg; version: Arg }) => string
    }
    blocker: {
      container: string
      containerHow: string
      package_manager: string
      package_managerHow: string
      read_only_dir: string
      read_only_dirHow: string
      unknown: string
      unknownHow: string
      tooOld: string
      tooOldHow: string
      able: string
    }
    force: {
      button: string
      buttonFor: (args: { name: Arg }) => string
      menu: string
      cannot: {
        none: string
        offline: string
        busy: string
        alreadyNow: string
      }
      title: (args: { name: Arg; version: Arg }) => string
      timingLabel: string
      now: string
      nowFlows: (args: { flows: Arg }) => string
      afterDrain: string
      afterDrainHint: string
      idleBody: string
      relayOthers: (args: { relays: Arg }) => string
      relayOnly: (args: { pairs: Arg }) => string
      controllerNote: string
      loadingDetail: string
      confirmNow: string
      confirmDrain: string
      ordered: (args: { name: Arg; version: Arg }) => string
      orderedWaitingPackage: (args: { name: Arg }) => string
    }
    forceAll: {
      title: (args: { version: Arg }) => string
      body: (args: { n: Arg }) => string
      flowsUnknown: string
      confirmNow: string
      confirmDrain: string
      result: (args: { ordered: Arg; queued: Arg; skipped: Arg }) => string
      resultTitle: string
      resultOrdered: string
      resultQueued: string
      resultSkipped: string
      resultNoVersion: string
      dismiss: string
    }
    detail: {
      upgrade: (args: { version: Arg }) => string
      securityTip: string
      securityBadge: string
      securityManual: string
      manualTitle: (args: { name: Arg; version: Arg }) => string
      manualDownload: (args: { platform: Arg }) => string
      manualNoPlatform: string
    }
    icon: {
      available: (args: { version: Arg }) => string
    }
    issue: {
      failed: string
      manual: (args: { version: Arg; why: Arg }) => string
    }
  }
  routes: {
    direct: string
    via: (args: { hops: Arg }) => string
    none: string
    noData: string
    addr: (args: { addr: Arg }) => string
    hopSeparator: string
    factSeparator: string
    rtt: (args: { ms: Arg }) => string
    unmeasured: string
    unmeasuredHint: string
    rttUnknown: string
    stale: string
    age: (args: { age: Arg }) => string
    classEmpty: string
    noneOffline: string
    symbolNone: string
    symbolEmpty: string
    legendLabel: string
    directKind: {
      lan: string
      ipv6: string
      reachable: string
      punched: string
      unknown: string
    }
    directKindHint: {
      lan: string
      ipv6: string
      reachable: string
      punched: string
      unknown: string
    }
    legTransport: {
      udp: string
      tcp: string
      unknown: string
    }
    relayLegTcpHint: string
    relayLegHint: {
      udp: string
      tcp: string
      unknown: string
    }
    protocol: {
      quic: string
      lane: string
      over: (args: { app: Arg; transport: Arg }) => string
      laneHint: string
    }
    directState: {
      not_tried: string
      trying: string
      verified: string
      failed: (args: { cause: Arg }) => string
      unknown: string
    }
    directCause: {
      no_answer: string
      no_candidates: string
      timeouts: string
      loss: string
      stale: string
      unknown: string
    }
    withDetail: (args: { detail: Arg; route: Arg }) => string
    ms: (args: { value: Arg }) => string
    percent: (args: { value: Arg }) => string
  }
  topology: {
    title: string
    subtitle: string
    viewLabel: string
    viewGraph: string
    viewGlobe: string
    viewMatrix: string
    viewBackbone: string
    pickA: string
    pickB: string
    swap: string
    clearPair: string
    pickHint: string
    loadFailed: string
    emptyTitle: string
    addNode: string
    noRoutesTitle: string
    noRoutesBody: string
    canvas: string
    relayBadge: string
    nodeLabelOnline: (args: { name: Arg }) => string
    nodeLabelOffline: (args: { name: Arg }) => string
    relayLabelOnline: (args: { name: Arg }) => string
    relayLabelOffline: (args: { name: Arg }) => string
    linkLabel: (args: { a: Arg; b: Arg; what: Arg }) => string
    linkDirect: (args: { rtt: Arg }) => string
    linkRelay: (args: { relays: Arg; rtt: Arg }) => string
    linkLane: string
    linkStale: string
    linkUnreachable: string
    udp: string
    tcp: string
    laneInUse: (args: { n: Arg }) => string
    laneIdle: (args: { n: Arg }) => string
    laneStandby: string
    session: string
    tipSession: (args: { a: Arg; b: Arg }) => string
    tipSessionHint: (args: { peer: Arg; relay: Arg }) => string
    tipDirect: (args: { a: Arg; b: Arg }) => string
    tipRelay: (args: { a: Arg; b: Arg; relays: Arg }) => string
    tipLane: (args: { a: Arg; b: Arg }) => string
    tipLegs: (args: { legs: Arg }) => string
    tipLeg: (args: { from: Arg; rtt: Arg; to: Arg }) => string
    tipProtocolDirect: string
    tipProtocolRelay: (args: { transport: Arg }) => string
    tipProtocolRelayUnknown: string
    tipLaneCounts: (args: { idle: Arg; inUse: Arg }) => string
    tipLaneControlUp: string
    tipLaneControlDown: string
    showLatency: string
    showLatencyLabel: string
    legendDirect: string
    legendRelay: string
    legendLane: string
    legendStale: string
    legendNone: string
    legendForward: string
    legendReverse: string
    legendOffline: string
    legendLeftover: string
    showRegions: string
    showRegionsLabel: string
    regionUnknown: string
    regionOnline: (args: { online: Arg; total: Arg }) => string
    regionInside: (args: { ms: Arg }) => string
    regionLabel: (args: { name: Arg; online: Arg; total: Arg; unreachable: Arg }) => string
    regionClose: string
    bundleUnreachable: (args: { n: Arg }) => string
    bundleTitle: (args: { a: Arg; b: Arg }) => string
    bundleKinds: (args: { direct: Arg; relayed: Arg }) => string
    bundleMedian: (args: { rtt: Arg }) => string
    bundleStale: (args: { n: Arg }) => string
    panelTitle: string
    forward: (args: { a: Arg; b: Arg }) => string
    legNoData: string
    legNoDataHint: string
    legStale: (args: { age: Arg }) => string
    toPath: string
    matrixCaption: string
    matrixFrom: string
    cellLabel: (args: { from: Arg; to: Arg; what: Arg }) => string
    cellSelf: string
    backbone: {
      caption: string
      from: string
      query: string
      querying: string
      queryingHint: string
      queried: (args: { age: Arg }) => string
      loadFailed: string
      noRelaysTitle: string
      oneRelay: string
      nobody: string
      answered: (args: { names: Arg }) => string
      state: {
        serving: string
        overloaded: string
        draining: string
        unknown: string
      }
      stateHint: {
        serving: string
        overloaded: string
        draining: string
        unknown: string
      }
      noRow: string
      noRowHint: string
      load: (args: { percent: Arg }) => string
      rowAge: (args: { age: Arg }) => string
      reportedBy: (args: { name: Arg }) => string
      unreachable: string
      noLink: string
      cell: (args: { jitter: Arg; loss: Arg; rtt: Arg }) => string
      detail: (args: { jitter: Arg; loss: Arg }) => string
    }
    globe: {
      label: string
      zoomIn: string
      zoomOut: string
      reset: string
      clusterLabel: (args: { name: Arg; online: Arg; total: Arg }) => string
      placesMore: (args: { places: Arg }) => string
      inside: string
      zoomHere: string
      close: string
      lost: (args: { names: Arg }) => string
      source: string
      sourceCity: string
      install: string
      noWebGl: string
      noWebGlHint: string
    }
  }
  path: {
    title: string
    subtitle: string
    swap: string
    same: string
    query: string
    querying: string
    queryingHint: string
    queried: (args: { age: Arg }) => string
    loadFailed: string
    nowTitle: string
    forward: (args: { a: Arg; b: Arg }) => string
    source: {
      query: string
      report: string
      not_peers: string
      none: string
      unknown: string
    }
    sourceHint: {
      query: string
      report: string
      not_peers: string
      none: string
      unknown: string
    }
    age: (args: { age: Arg }) => string
    sinceLabel: string
    sinceUnknown: string
    reasonLabel: string
    notPeersTitle: string
    toAccess: string
    toTopology: string
    mode: {
      direct_first: string
      lowest_cost: string
    }
    modeLabel: string
    modeHint: {
      direct_first: string
      lowest_cost: string
    }
    autoFaster: (args: { after: Arg; before: Arg; saved: Arg }) => string
    autoReliable: (args: { direct: Arg; probes: Arg; relay: Arg }) => string
    candidatesTitle: string
    direction: string
    costHint: string
    candidatesEmpty: string
    colRoute: string
    colCost: string
    colLegs: string
    colLoad: string
    current: string
    legLine: (args: { from: Arg; jitter: Arg; loss: Arg; rtt: Arg; to: Arg }) => string
    offline: (args: { name: Arg }) => string
  }
  tests: {
    title: string
    subtitle: string
    none: string
    throughput: string
    throughputHint: string
    start: string
    started: (args: { a: Arg; b: Arg }) => string
    cancel: string
    cancelled: string
    state: {
      running: string
      done: string
      failed: string
      cancelled: string
    }
    pending: string
    skipped: string
    failed: string
    tookSecs: (args: { secs: Arg }) => string
    directTitle: string
    directOk: string
    directNo: string
    directAlready: string
    directIn: (args: { ms: Arg }) => string
    udpOk: string
    udpBlocked: string
    udpUnknown: string
    natVaries: string
    candidates: (args: { n: Arg }) => string
    qualityTitle: string
    qualityDirect: string
    qualityRelay: string
    latency: string
    latencyHint: string
    latencyValue: (args: { avg: Arg; min: Arg; p95: Arg }) => string
    answered: (args: { answered: Arg; probes: Arg }) => string
    jitter: string
    loss: string
    lossSplit: (args: { down: Arg; up: Arg }) => string
    cost: string
    costHint: string
    hops: string
    hopSource: {
      measured: string
      backbone: string
      reported: string
      unknown: string
    }
    pickedBy: {
      direct: string
      direct_first: string
      lowest_cost: string
      admin: string
    }
    throughputTitle: string
    up: string
    down: string
    throughputNote: (args: { congestion: Arg; duration: Arg }) => string
    throughputSeconds: (args: { seconds: Arg }) => string
    throughputCaveat: string
    stoppedBy: {
      bytes: string
      time: string
      finished: string
    }
    noRoute: string
    problems: {
      not_supported: string
      node_offline: string
      not_connected: string
      relay_only: string
      direct_only: string
      throughput_off: string
      no_relay: string
      no_direct: string
      no_candidates: string
      udp_blocked: string
      mapping_varies: string
      dial_out_only: string
      timeout: string
      unreachable: string
      refused: string
      busy: string
      too_soon: string
      cancelled: string
      no_report: string
      stream_failed: string
      invalid_path: string
      internal: string
      unknown: string
    }
    problemOf: (args: { node: Arg; text: Arg }) => string
    testGone: (args: { id: Arg }) => string
  }
  diagnosis: {
    nodeA: string
    nodeB: string
    online: string
    offline: string
    relay: string
    live: string
    liveHint: string
    toNode: string
    pickA: string
    pickB: string
    pickHint: string
    nodesTitle: string
    nodesHint: string
    nodesSearch: string
    nodesEmpty: string
    picked: (args: { label: Arg }) => string
    run: string
    rerun: string
    stop: string
    never: string
    neverHint: string
    started: (args: { a: Arg; b: Arg }) => string
    stopped: string
    number: (args: { id: Arg }) => string
    steps: {
      direct: string
      direct_quality: string
      relay_quality: string
      route: string
      throughput: string
      host: string
    }
    stepState: {
      pending: string
      done: string
      skipped: string
      failed: string
    }
    progress: (args: { done: Arg; total: Arg }) => string
    find: {
      cheaper: (args: { cost: Arg; current: Arg; direction: Arg; route: Arg }) => string
      testFailed: (args: { why: Arg }) => string
    }
    modeNow: (args: { mode: Arg }) => string
    reason: {
      lan: string
      direct: string
      auto_faster: string
      auto_reliable: string
      auto_return: string
      auto_overload: string
      peer_is_relay: string
      own_relay: string
      peer_relay: string
      no_shared_relay: string
      lowest_cost: string
      within_margin: string
      pending_verification: string
      no_path: string
    }
    cheaperLine: (args: { cost: Arg; route: Arg }) => string
    latencyNone: string
    congestion: string
    hostLive: string
    hostTest: string
    hostNoTest: string
    hostTooOld: string
    hostNotReported: string
    hostSection: {
      node: string
      system: string
      resources: string
      connections: string
      peer: string
      network: string
    }
    host: {
      virtualIp: string
      version: string
      platform: string
      hostname: string
      reported: string
      os: string
      kernel: string
      cpuModel: string
      cores: (args: { n: Arg }) => string
      uptime: string
      cpu: string
      cpuValue: (args: { process: Arg; system: Arg }) => string
      cpuPeak: string
      load: string
      memory: string
      memoryValue: (args: { available: Arg; total: Arg }) => string
      rss: string
      processUptime: string
      threads: string
      profile: string
      peers: string
      relays: string
      relayClients: string
      streams: string
      lanes: string
      lanesValue: (args: { idle: Arg; inUse: Arg }) => string
      traffic: string
      trafficValue: (args: { rx: Arg; tx: Arg }) => string
      route: string
      rtt: string
      minRtt: string
      cwnd: string
      mtu: string
      congestion: string
      packets: string
      packetsValue: (args: { loss: Arg; lost: Arg; sent: Arg }) => string
      congestionEvents: string
      bytesDuring: string
      connectionAge: string
      peerFlows: string
      peerTraffic: string
      since: string
      egress: string
      endpoints: string
      observed: string
      nat: string
      natVaries: string
      natStable: string
      udp: string
      udpOk: string
      udpNo: string
      attached: string
      none: string
    }
    verdict: {
      ok: string
      warn: (args: { n: Arg }) => string
      fail: (args: { n: Arg }) => string
      pending: string
      none: string
      noneHint: string
    }
    passed: (args: { passed: Arg; total: Arg }) => string
    status: {
      pass: string
      warn: string
      fail: string
      info: string
      skip: string
      pending: string
    }
    colReference: string
    sections: {
      result: string
      path: string
      paths: string
      routing: string
      hosts: string
      raw: string
    }
    check: {
      connectivity: string
      direct: string
      routing: string
      latency: string
      jitter: string
      loss: string
      throughput: string
      transport: string
      nat: string
      cpu: string
      memory: string
      connection: string
      version: string
      report: string
    }
    reference: {
      jitter: string
      loss: string
      cpu: string
      memory: string
      connection: string
      report: string
    }
    value: {
      leg: (args: { direction: Arg; route: Arg; rtt: Arg }) => string
      noRoute: (args: { direction: Arg }) => string
      offline: (args: { name: Arg }) => string
      notPeers: string
      routingOk: string
      directUnused: (args: { direction: Arg; route: Arg }) => string
      best: (args: { path: Arg; value: Arg }) => string
      latency: (args: { avg: Arg; p95: Arg; path: Arg }) => string
      throughput: (args: { down: Arg; path: Arg; up: Arg }) => string
      noRelay: string
      udp: string
      tcp: (args: { direction: Arg }) => string
      natOk: string
      udpBlocked: (args: { name: Arg }) => string
      symmetric: (args: { name: Arg }) => string
      side: (args: { name: Arg; value: Arg }) => string
      sent: (args: { loss: Arg; name: Arg }) => string
      memory: (args: { free: Arg; name: Arg; total: Arg }) => string
      versionSame: (args: { version: Arg }) => string
      versionDiffer: (args: { a: Arg; av: Arg; b: Arg; bv: Arg }) => string
      reported: (args: { age: Arg }) => string
    }
    note: {
      notTested: string
      noThroughput: string
      directNo: string
      tcp: string
      jitter: string
      loss: string
      cpu: string
      memory: string
      connection: string
      version: string
      stale: string
    }
    groups: {
      link: string
      quality: string
      host: string
    }
    groupCount: (args: { passed: Arg; total: Arg }) => string
    adviceTitle: string
    summary: {
      pass: string
      warn: string
      fail: string
      info: string
      pending: string
      skip: string
    }
    advice: {
      offline: (args: { name: Arg }) => string
      notPeers: string
      noRoute: string
      direct: string
      directUnused: string
      jitter: string
      loss: string
      tcp: (args: { name: Arg }) => string
      nat: (args: { name: Arg }) => string
      udp: (args: { name: Arg }) => string
      cpu: (args: { name: Arg }) => string
      memory: (args: { name: Arg }) => string
      connection: (args: { direction: Arg; loss: Arg }) => string
      version: string
      stale: (args: { name: Arg }) => string
    }
    chart: {
      hop: string
      direction: string
      cumulative: string
      colPath: string
      colCost: string
      colLoad: string
      pickDefault: string
      pickLowest: string
      rangeKey: string
      avgKey: string
      current: string
      cpuTitle: string
      cpuStart: string
      cpuPeak: string
      cpuSystem: (args: { name: Arg }) => string
      cpuProcess: (args: { name: Arg }) => string
      memoryTitle: string
      memoryI3t: string
      memoryOther: string
      memoryFree: string
      memoryValue: (args: { free: Arg; total: Arg }) => string
      notMeasured: string
      up: (args: { rate: Arg }) => string
      down: (args: { rate: Arg }) => string
    }
    outputText: string
    outputJson: string
    copy: string
    download: string
    outputHint: string
    report: {
      title: string
      generated: (args: { at: Arg }) => string
      node: (args: { facts: Arg; label: Arg; name: Arg }) => string
      findings: string
      now: string
      test: (args: { id: Arg; state: Arg }) => string
      started: (args: { at: Arg }) => string
      direct: string
      paths: string
      decisions: string
      hosts: string
      noTest: string
      line: (args: { label: Arg; value: Arg }) => string
      heading: (args: { label: Arg }) => string
      section: (args: { title: Arg }) => string
      paren: (args: { text: Arg }) => string
      comma: string
      semicolon: string
    }
  }
  proxies: {
    title: string
    subtitle: string
    create: string
    loadFailed: string
    emptyTitle: string
    emptyBody: string
    flow: {
      device: string
      entry: string
      exit: string
      internet: string
    }
    colName: string
    colEntry: string
    colExit: string
    colAuth: string
    colStatus: string
    colUsage: string
    noAuth: string
    protocol: {
      mixed: string
      socks5: string
      http: string
    }
    status: {
      listening: string
      disabled: string
      pending: string
      node_offline: string
      port_in_use: string
      bind_failed: string
      exit_disabled: string
      exit_offline: string
      access_denied: string
      exit_missing: string
      unknown: string
    }
    backOnline: (args: { node: Arg }) => string
    exitOffDetail: (args: { exit: Arg }) => string
    accessDeniedDetail: (args: { entry: Arg; exit: Arg }) => string
    exitMissingDetail: string
    exitIp: string
    lanHost: string
    switchLabel: (args: { name: Arg }) => string
    enabledToast: (args: { name: Arg }) => string
    disabledToast: (args: { name: Arg }) => string
    menuEdit: string
    menuCopy: string
    menuDelete: string
    copied: string
    deleteTitle: (args: { name: Arg }) => string
    deleteBody: string
    deleteConfirm: string
    deleted: (args: { name: Arg }) => string
    dialog: {
      createTitle: string
      editTitle: (args: { name: Arg }) => string
      exit: string
      exitHint: string
      exitOff: string
      entry: string
      entryHint: string
      entrySame: string
      protocol: string
      protocolMixed: string
      mixedHint: string
      address: string
      whereLocal: string
      whereAll: string
      whereMesh: string
      whereCustom: string
      whereHint: {
        local: string
        all: string
        mesh: string
        custom: string
      }
      port: string
      name: string
      namePlaceholder: string
      username: string
      password: string
      generate: string
      showPassword: string
      hidePassword: string
      authRequired: string
      authOptional: string
      authIncomplete: string
      preview: string
      accessDenied: (args: { entry: Arg; exit: Arg }) => string
      goPolicies: string
      submitCreate: string
      created: (args: { name: Arg }) => string
      saved: (args: { name: Arg }) => string
    }
    lane: {
      title: string
      tip: string
      switchHint: string
      on: string
      off: string
      detailsTitle: (args: { a: Arg; b: Arg }) => string
      sharedNote: string
      effective: string
      inUse: string
      blocked: string
      dials: (args: { name: Arg }) => string
      bothDial: string
      colInUse: string
      colIdle: string
      colFallbacks: string
      fallbacksTip: string
      colDialFailures: string
      countsTip: string
      reason: {
        noRelay: (args: { a: Arg; b: Arg }) => string
        noTcpAddress: (args: { node: Arg }) => string
        nodeTooOld: (args: { node: Arg }) => string
        notConnected: (args: { a: Arg; b: Arg }) => string
      }
      fix: {
        enableRelay: (args: { node: Arg }) => string
        tcpAddress: (args: { node: Arg }) => string
        update: (args: { node: Arg }) => string
        access: string
      }
      details: string
      detailsHide: string
      detailsFor: (args: { a: Arg; b: Arg }) => string
      notReported: string
      row: {
        udpPath: string
        udpPathTip: string
        udpPathYes: string
        udpPathNo: string
        control: string
        controlTip: string
        controlUp: string
        controlDown: string
        dialling: string
        claims: string
        claimsTip: string
        waited: string
        waitedValue: (args: { n: Arg; wait: Arg }) => string
        claimsFailed: string
        refused: string
        refusedTip: string
        sealed: string
        sealedTip: string
        passthrough: string
        passthroughTip: string
        spliced: string
        splicedTip: string
        handshake: string
        handshakeTip: string
      }
      handshakeCause: {
        deadline: string
        unknown_key: string
        tls: string
        protocol: string
        busy: string
      }
      causeCount: (args: { cause: Arg; n: Arg }) => string
    }
  }
}

/** 用到变量的消息：运行时把它们做成函数。 */
export const PARAMETERIZED: ReadonlySet<string> = new Set([
  'common-copyValue',
  'common-moreItems',
  'common-defaultIs',
  'common-restoreDefaultOf',
  'common-actionsFor',
  'common-nodeMissing',
  'common-pageOf',
  'common-rowsTotal',
  'common-updatedEvery',
  'common-ms',
  'common-percent',
  'common-trafficUpDown',
  'common-trafficUpDownLabel',
  'common-usageOf',
  'common-reportedAgo',
  'common-sentences',
  'common-colon',
  'common-paren',
  'common-comma',
  'errors-http',
  'confirm-typeName',
  'validate-nameTooLong',
  'validate-groupTooLong',
  'validate-titleTooLong',
  'validate-cidrTooSmall',
  'validate-ipOutOfRange',
  'validate-cidrListItem',
  'validate-portListItem',
  'validate-dayOfMonth',
  'time-secondsAgo',
  'time-minutesAgo',
  'time-hoursAgo',
  'time-daysAgo',
  'time-minutes',
  'time-hours',
  'time-days',
  'nav-expandGroup',
  'nav-collapseGroup',
  'switcher-nodes',
  'switcher-switched',
  'version-footerController',
  'version-footerWeb',
  'version-mismatch',
  'version-newer',
  'version-newerHint',
  'declare-notDeclared',
  'declare-step1',
  'networks-modifiedCount',
  'networks-switchTo',
  'networks-nodes',
  'networks-created',
  'networks-nameHint',
  'networks-cidrOverlaps',
  'networks-expandTitle',
  'networks-expandLead',
  'networks-expandNotSuperset',
  'networks-expanded',
  'networks-routingOverridden',
  'networks-hops',
  'networks-wholeNumberBetween',
  'networks-dangerNotEmpty',
  'networks-deleteTitle',
  'networks-deleteBody',
  'networks-deleted',
  'networks-goTo',
  'nodes-removeFilter',
  'nodes-chipGroup',
  'nodes-chipRole',
  'nodes-chipPlatform',
  'nodes-chipSearch',
  'nodes-selectOne',
  'nodes-editGroupsOf',
  'nodes-roleRelayAttached',
  'nodes-roleExitUsers',
  'nodes-selected',
  'nodes-batchAddTitle',
  'nodes-batchRemoveTitle',
  'nodes-batchAdded',
  'nodes-batchRemoved',
  'nodes-batchDeleteTitle',
  'nodes-batchDeleted',
  'nodes-batchDeleteFailed',
  'nodes-renameTitle',
  'nodes-renamed',
  'nodes-groupsTitle',
  'nodes-deleteTitle',
  'nodes-deleteRefs',
  'nodes-deleteRefsForwards',
  'nodes-deleteRefsProxies',
  'nodes-deleteRefsPairs',
  'nodes-deleteCooldown',
  'nodes-deleted',
  'nodes-issue-pinnedGone',
  'nodes-detail-configSynced',
  'nodes-detail-configPending',
  'nodes-detail-vnet-mtuValue',
  'nodes-detail-vnet-namesFailed',
  'nodes-detail-vnet-sent',
  'nodes-detail-vnet-received',
  'nodes-detail-vnet-dropValue',
  'nodes-detail-vnet-causes-missing',
  'nodes-detail-vnet-causes-noDevice',
  'nodes-detail-vnet-causes-driverMissing',
  'nodes-detail-vnet-causes-deviceFailed',
  'nodes-detail-vnet-causes-programMissing',
  'nodes-detail-vnet-causes-programMissingPackage',
  'nodes-detail-vnet-causes-commandFailed',
  'nodes-detail-vnet-causes-portInUse',
  'nodes-detail-vnet-causes-bindFailed',
  'nodes-detail-vnet-causes-rangeInUse',
  'nodes-detail-relaySwitch',
  'nodes-detail-relayBandwidth',
  'nodes-detail-reachOk',
  'nodes-detail-reachFail',
  'nodes-detail-relayPairsTitle',
  'nodes-detail-relayPairsNone',
  'nodes-detail-relayVia',
  'nodes-detail-relayLinkStats',
  'nodes-detail-relayDeclareBefore',
  'nodes-detail-relayPortReminder',
  'nodes-detail-relayEnabledToast',
  'nodes-detail-relayDisabledToast',
  'nodes-detail-relayOffTitle',
  'nodes-detail-relayOffOnly',
  'nodes-detail-relayOffAttached',
  'nodes-detail-relayOffPinned',
  'nodes-detail-exitProxies',
  'nodes-detail-exitSwitch',
  'nodes-detail-exitPorts',
  'nodes-detail-exitUpstream',
  'nodes-detail-exitQuota',
  'nodes-detail-exitConnects',
  'nodes-detail-exitEnabledToast',
  'nodes-detail-exitDisabledToast',
  'nodes-detail-exitLanTitle',
  'nodes-detail-exitLanBody',
  'nodes-detail-exitOffTitle',
  'nodes-detail-exitOffActive',
  'nodes-detail-exitPortsSwitch',
  'nodes-detail-exitPortsRemove',
  'nodes-detail-upstreamSwitch',
  'nodes-detail-forwardSwitch',
  'nodes-detail-forwardOnToast',
  'nodes-detail-forwardOffToast',
  'nodes-detail-forwardOffTitle',
  'nodes-detail-forwardOffBody',
  'nodes-detail-forwardPaused',
  'nodes-detail-forwardCount',
  'nodes-detail-routingInherit',
  'nodes-detail-reachInherit',
  'nodes-detail-pinnedHint',
  'nodes-detail-ipTitle',
  'nodes-detail-ipHint',
  'nodes-detail-ipChanged',
  'nodes-detail-succeedTitle',
  'nodes-detail-succeedInherits',
  'nodes-detail-succeedDeletes',
  'nodes-detail-succeedConfirmTitle',
  'nodes-detail-succeeded',
  'nodes-detail-rowStale',
  'nodes-detail-routesViaChain',
  'nodes-detail-routesStar',
  'nodes-detail-routesStarPeer',
  'nodes-detail-routesGroupNow',
  'nodes-detail-routesDelta',
  'nodes-detail-routesColOther',
  'nodes-detail-routesRecompute',
  'nodes-detail-viaRelay',
  'addNode-generated',
  'addNode-joined',
  'addNode-joinedHostname',
  'groups-membersOf',
  'groups-addMemberTo',
  'groups-removeMember',
  'groups-added',
  'groups-removed',
  'groups-rulesOf',
  'groups-created',
  'groups-renameTitle',
  'groups-renamed',
  'groups-deleteTitle',
  'groups-deleteImpactNodes',
  'groups-deleteImpactRules',
  'groups-deleteImpactBoth',
  'groups-deleted',
  'groups-focusMissing',
  'groups-picker-remove',
  'groups-picker-nodes',
  'access-clearGroupFilter',
  'access-members',
  'access-unconnectedNotice',
  'access-ruleSwitch',
  'access-ruleActions',
  'access-enabledToast',
  'access-disabledToast',
  'access-deletedToast',
  'access-disableTitle',
  'access-deleteTitle',
  'access-lossBody',
  'access-dialog-nodesOf',
  'access-dialog-nodesOfAll',
  'access-dialog-sentenceBoth',
  'access-dialog-sentenceSame',
  'access-dialog-sentenceOneWay',
  'access-dialog-impactGain',
  'access-dialog-impactLoss',
  'access-dialog-impactBoth',
  'access-dialog-duplicate',
  'access-dialog-created',
  'access-dialog-saved',
  'access-graph-members',
  'access-graph-online',
  'access-graph-unusedGroups',
  'access-graph-groupNodeLabel',
  'access-graph-edgeLabel',
  'access-graph-unacked',
  'access-graph-unackedBadge',
  'access-graph-reachableBy',
  'access-graph-canReach',
  'access-graph-more',
  'access-graph-focusLabel',
  'access-graph-peerLabel',
  'access-graph-flow-nodeMoved',
  'access-checker-direction',
  'access-checker-byRules',
  'access-checker-groupsOf',
  'overview-statusIssues',
  'overview-unreachableNoRelay',
  'overview-unreachableWithRelay',
  'overview-relayOffline',
  'overview-exitOffline',
  'overview-forwardBlocked',
  'overview-proxyBroken',
  'overview-quotaNearly',
  'overview-quotaExhausted',
  'overview-exitDegraded',
  'overview-map-members',
  'overview-map-ruleLabel',
  'overview-map-flowBoth',
  'overview-map-flowOut',
  'overview-map-flowIn',
  'overview-map-groupLabel',
  'overview-guide-step2Tip',
  'exits-health-okDetail',
  'exits-health-degradedDetail',
  'exits-health-drainingDetail',
  'exits-health-degradedShort',
  'exits-quotaResets',
  'exits-quotaLabel',
  'exits-hold-body',
  'exits-hold-detected',
  'exits-hold-resumeTitle',
  'exits-split-revision',
  'exits-split-baseRevision',
  'exits-split-rule',
  'forwards-picked',
  'forwards-focusMissing',
  'forwards-toggle',
  'forwards-status-targetNotDeclaredDetail',
  'forwards-status-targetOffDetail',
  'forwards-status-accessDeniedDetail',
  'forwards-status-listenerOfflineDetail',
  'forwards-status-targetOfflineDetail',
  'forwards-enabledToast',
  'forwards-disabledToast',
  'forwards-deleteTitle',
  'forwards-deleteBody',
  'forwards-deleteActive',
  'forwards-deleted',
  'forwards-dialog-editTitle',
  'forwards-dialog-whoMeshDesc',
  'forwards-dialog-targetOff',
  'forwards-dialog-targetHowTo',
  'forwards-dialog-checkAllowed',
  'forwards-dialog-checkDenied',
  'forwards-dialog-created',
  'forwards-dialog-createdPicked',
  'listen-pendingDetail',
  'listen-offlineDetail',
  'listen-portInUseDetail',
  'listen-failedDetail',
  'listen-unsupportedDetail',
  'listen-connections',
  'listen-sessions',
  'serviceClass-inheritNetwork',
  'serviceClass-value',
  'pairs-toggle',
  'pairs-on',
  'pairs-off',
  'pairs-congestionSelect',
  'pairs-congestionChanged',
  'pairs-removeFor',
  'pairs-removed',
  'settings-mcp-revokedAt',
  'settings-mcp-networkGone',
  'settings-mcp-remaining',
  'settings-mcp-scopeTip',
  'settings-mcp-revokeFor',
  'settings-mcp-revokeTitle',
  'settings-mcp-revoked',
  'settings-mcp-dialog-lifetimeHint',
  'settings-mcp-issued-summary',
  'settings-mcp-issued-summaryAnyNetwork',
  'settings-mcp-issued-otherClients',
  'settings-mcp-errors-nameMalformed',
  'settings-mcp-errors-lifetime',
  'settings-log-deletedNetwork',
  'settings-log-kindAll',
  'settings-log-refChip',
  'settings-log-refRemove',
  'settings-log-filterByRef',
  'settings-log-refLabels-network',
  'settings-log-refLabels-networkNamed',
  'settings-log-refLabels-node',
  'settings-log-refLabels-nodeNamed',
  'settings-log-refLabels-group',
  'settings-log-refLabels-token',
  'settings-log-refLabels-rule',
  'settings-log-refLabels-credential',
  'settings-log-refLabels-proxy',
  'settings-log-refLabels-forward',
  'settings-log-actor-mcp',
  'settings-log-actor-jti',
  'settings-log-sentences-mcpTokenCreate',
  'settings-log-sentences-mcpTokenCreateAnyNetwork',
  'settings-log-sentences-mcpTokenRevoke',
  'settings-log-sentences-mcpKeyRotate',
  'settings-log-loaded',
  'settings-about-totalsValue',
  'settings-about-city-installed',
  'settings-about-city-installedManual',
  'settings-about-city-unused',
  'settings-about-city-downloading',
  'settings-about-city-downloadingOf',
  'updates-paused-title',
  'updates-paused-titleNodeGone',
  'updates-paused-titleMany',
  'updates-paused-scope',
  'updates-paused-entry',
  'updates-paused-entryNodeGone',
  'updates-paused-networkGone',
  'updates-paused-resumeTitle',
  'updates-paused-resumeBody',
  'updates-paused-resumeBodyNode',
  'updates-paused-resumeBodyMany',
  'updates-paused-resumed',
  'updates-release-latest',
  'updates-release-published',
  'updates-release-checkedAt',
  'updates-release-found',
  'updates-release-controllerNewer',
  'updates-release-controllerTooOld',
  'updates-source-summaryUrl',
  'updates-source-summaryDir',
  'updates-nodes-summaryTotal',
  'updates-nodes-summaryUpToDate',
  'updates-nodes-summaryUpdating',
  'updates-nodes-summaryOutdated',
  'updates-nodes-summaryFailed',
  'updates-nodes-summaryManual',
  'updates-nodes-filterBehind',
  'updates-state-behind',
  'updates-state-behindNoPackage',
  'updates-state-behindControllerTooOld',
  'updates-state-behindUnknown',
  'updates-state-available',
  'updates-state-availablePaused',
  'updates-state-downloading',
  'updates-state-downloadingDetail',
  'updates-state-stepDetail',
  'updates-state-waitingForIdleDetail',
  'updates-state-drainingDetail',
  'updates-state-restartingDetail',
  'updates-state-confirmed',
  'updates-state-failedRejected',
  'updates-state-ordered',
  'updates-state-waitingPackageDetail',
  'updates-state-lastFailedDetail',
  'updates-force-buttonFor',
  'updates-force-title',
  'updates-force-nowFlows',
  'updates-force-relayOthers',
  'updates-force-relayOnly',
  'updates-force-ordered',
  'updates-force-orderedWaitingPackage',
  'updates-forceAll-title',
  'updates-forceAll-body',
  'updates-forceAll-result',
  'updates-detail-upgrade',
  'updates-detail-manualTitle',
  'updates-detail-manualDownload',
  'updates-icon-available',
  'updates-issue-manual',
  'routes-via',
  'routes-addr',
  'routes-rtt',
  'routes-age',
  'routes-protocol-over',
  'routes-directState-failed',
  'routes-withDetail',
  'routes-ms',
  'routes-percent',
  'topology-nodeLabelOnline',
  'topology-nodeLabelOffline',
  'topology-relayLabelOnline',
  'topology-relayLabelOffline',
  'topology-linkLabel',
  'topology-linkDirect',
  'topology-linkRelay',
  'topology-laneInUse',
  'topology-laneIdle',
  'topology-tipSession',
  'topology-tipSessionHint',
  'topology-tipDirect',
  'topology-tipRelay',
  'topology-tipLane',
  'topology-tipLegs',
  'topology-tipLeg',
  'topology-tipProtocolRelay',
  'topology-tipLaneCounts',
  'topology-regionOnline',
  'topology-regionInside',
  'topology-regionLabel',
  'topology-bundleUnreachable',
  'topology-bundleTitle',
  'topology-bundleKinds',
  'topology-bundleMedian',
  'topology-bundleStale',
  'topology-forward',
  'topology-legStale',
  'topology-cellLabel',
  'topology-backbone-queried',
  'topology-backbone-answered',
  'topology-backbone-load',
  'topology-backbone-rowAge',
  'topology-backbone-reportedBy',
  'topology-backbone-cell',
  'topology-backbone-detail',
  'topology-globe-clusterLabel',
  'topology-globe-placesMore',
  'topology-globe-lost',
  'path-queried',
  'path-forward',
  'path-age',
  'path-autoFaster',
  'path-autoReliable',
  'path-legLine',
  'path-offline',
  'tests-started',
  'tests-tookSecs',
  'tests-directIn',
  'tests-candidates',
  'tests-latencyValue',
  'tests-answered',
  'tests-lossSplit',
  'tests-throughputNote',
  'tests-throughputSeconds',
  'tests-problemOf',
  'tests-testGone',
  'diagnosis-picked',
  'diagnosis-started',
  'diagnosis-number',
  'diagnosis-progress',
  'diagnosis-find-cheaper',
  'diagnosis-find-testFailed',
  'diagnosis-modeNow',
  'diagnosis-cheaperLine',
  'diagnosis-host-cores',
  'diagnosis-host-cpuValue',
  'diagnosis-host-memoryValue',
  'diagnosis-host-lanesValue',
  'diagnosis-host-trafficValue',
  'diagnosis-host-packetsValue',
  'diagnosis-verdict-warn',
  'diagnosis-verdict-fail',
  'diagnosis-passed',
  'diagnosis-value-leg',
  'diagnosis-value-noRoute',
  'diagnosis-value-offline',
  'diagnosis-value-directUnused',
  'diagnosis-value-best',
  'diagnosis-value-latency',
  'diagnosis-value-throughput',
  'diagnosis-value-tcp',
  'diagnosis-value-udpBlocked',
  'diagnosis-value-symmetric',
  'diagnosis-value-side',
  'diagnosis-value-sent',
  'diagnosis-value-memory',
  'diagnosis-value-versionSame',
  'diagnosis-value-versionDiffer',
  'diagnosis-value-reported',
  'diagnosis-groupCount',
  'diagnosis-advice-offline',
  'diagnosis-advice-tcp',
  'diagnosis-advice-nat',
  'diagnosis-advice-udp',
  'diagnosis-advice-cpu',
  'diagnosis-advice-memory',
  'diagnosis-advice-connection',
  'diagnosis-advice-stale',
  'diagnosis-chart-cpuSystem',
  'diagnosis-chart-cpuProcess',
  'diagnosis-chart-memoryValue',
  'diagnosis-chart-up',
  'diagnosis-chart-down',
  'diagnosis-report-generated',
  'diagnosis-report-node',
  'diagnosis-report-test',
  'diagnosis-report-started',
  'diagnosis-report-line',
  'diagnosis-report-heading',
  'diagnosis-report-section',
  'diagnosis-report-paren',
  'proxies-backOnline',
  'proxies-exitOffDetail',
  'proxies-accessDeniedDetail',
  'proxies-switchLabel',
  'proxies-enabledToast',
  'proxies-disabledToast',
  'proxies-deleteTitle',
  'proxies-deleted',
  'proxies-dialog-editTitle',
  'proxies-dialog-accessDenied',
  'proxies-dialog-created',
  'proxies-dialog-saved',
  'proxies-lane-detailsTitle',
  'proxies-lane-dials',
  'proxies-lane-reason-noRelay',
  'proxies-lane-reason-noTcpAddress',
  'proxies-lane-reason-nodeTooOld',
  'proxies-lane-reason-notConnected',
  'proxies-lane-fix-enableRelay',
  'proxies-lane-fix-tcpAddress',
  'proxies-lane-fix-update',
  'proxies-lane-detailsFor',
  'proxies-lane-row-waitedValue',
  'proxies-lane-causeCount',
])
