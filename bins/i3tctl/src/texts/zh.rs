//! 简体中文。

use i3t_lang::Lang;
use i3t_model::admin::{LogEntry, action};
use i3t_model::control::LaneCounts;
use i3t_model::update::UpdateCause;

use super::{Help, Params, Texts, Ui, Values};

pub(super) static TEXTS: Texts = Texts { help: HELP, values: VALUES, ui: UI, log };

const HELP: Help = Help {
    about: "ice3tier 管理命令行",
    url: "管理 API 地址",
    token: "管理令牌",
    network: "网络（名字或编号）。只有一个网络时可省略",
    json: "输出 API 的 JSON",
    status: "controller 状态",
    overview: "网络总览",
    log: "操作记录",
    log_limit: "条数",
    log_action: "操作，或它的前缀（如 node）",
    log_ref: "关联的对象，如 node:3",
    log_before: "只看编号更小的（翻页）",
    network_group: "网络",
    network_list: "网络列表",
    network_create: "新建网络",
    network_name: "建好之后不能改",
    network_show: "网络设置",
    network_set: "修改网络设置",
    network_delete: "删除网络（要先删掉其中的节点）",
    network_cidr: "地址段。有节点之后只能扩大",
    network_max_relay_hops: "最大中转级数，1 到 4",
    network_ack_eliciting_threshold: "确认阈值，1 到 100，默认 3：对端累积超过该数量的包后才单独发送确认。大于 3 时吞吐受对端定时器精度影响。仅对新建连接生效",
    network_max_ack_delay_ms: "确认最长等待时间，1 到 25 毫秒：未达阈值时对端最多等待该时长。仅对新建连接生效",
    network_bundle_small_packets: "合并小包，默认 on：节点直连时将发往同一对端的多个小包合并发送以减少发包数。高频小包场景下单个小包可能增加 1–2 毫秒延迟",
    network_vnet_offload: "虚拟网卡分段卸载，默认 on：Linux 节点与内核批量交接数据以在高流量下降低 CPU 占用。设为 off 时全网关闭；节点收到配置后自动重建虚拟网卡",
    network_vnet_mtu: "虚拟网卡默认 MTU，576 到 1500 字节，默认 1280：未单独配置本机 MTU 的节点将使用此值，收到后自动重建虚拟网卡",
    routing: "direct-first 为自动选路（默认），表现相近时优先直连。lowest-cost 为延迟优先，按综合代价选路",
    reach: "路径限制",
    class: "QoS：auto 自动、interactive 低延迟、reliable 不丢包、bulk 后台",
    node_group: "节点",
    node_list: "节点列表",
    node_show: "节点详情",
    node_rename: "节点改名",
    node_groups: "设置节点所属分组。未指定时仅保留在 All 分组中",
    node_set: "修改节点设置",
    node_ip: "虚拟 IP。引用旧地址的配置会失效",
    node_dial_out_only: "只主动连接",
    node_routing: "本节点发送时的选路模式。direct-first 为自动选路，lowest-cost 为延迟优先，default 沿用网络设置",
    node_reach: "路径限制；设为 default 表示沿用网络默认设置",
    node_profile: "性能档位；设为 default 表示使用节点本地配置",
    node_forward_target: "允许作为端口转发目标：其他节点可通过端口转发访问其回环及局域网地址",
    node_auto_update: "启用该节点的自动更新；需同时开启全局自动更新才会生效",
    node_pin: "固定挂靠的中继，可写多次",
    node_unpin: "不再固定挂靠的中继",
    node_delete: "删除节点。名字和虚拟 IP 90 天内不再分配",
    node_succeed: "让节点继任一个已下线的节点",
    node_routes: "节点的路由",
    node_access: "节点的访问关系",
    node_listeners: "节点上的监听",
    relay_group: "中继",
    relay_enable: "启用中继或修改设置。节点要先声明：i3t set can-relay on",
    relay_disable: "停用中继",
    relay_list: "中继列表及可达节点数",
    bandwidth: "带宽上限",
    exit_group: "出口",
    internet_interface: "指定 Linux 网关的公网出口网卡，可用网卡见 node show",
    internet_subnets: "公司内网的私有 IPv4 网段，可多次指定",
    internet_domains: "仅内网模式下交给公司 DNS 的域名后缀，可多次指定",
    internet_dns: "公网或公司内网 IPv4 DNS，控制台选卡后默认使用网关的系统解析器",
    internet_groups: "允许此分组经网关上网和访问全部公司网段，可多次指定。省略将清空授权",
    exit_enable: "启用出口或修改设置。节点要先声明：i3t set can-exit on",
    exit_ports: "允许的公网和公司内网端口。默认 any 不限，可填写 80,443 这样的端口列表",
    exit_lan: "允许访问它的局域网",
    exit_upstream: "上游 SOCKS5 代理",
    exit_quota: "每个账期的流量配额，如 500G",
    exit_reset_day: "账期起始日（UTC），1 到 28",
    exit_family: "地址族",
    exit_connects: "每分钟新建连接上限（每个发起节点、每个目标）",
    exit_disable: "停用出口",
    exit_list: "出口列表",
    exit_test: "让出口节点按其策略测试访问指定目标：执行解析、连接及 443 端口 TLS 握手",
    exit_test_target: "主机[:端口]，端口默认 443",
    exit_confirm: "核对出口的分组、网段、端口和 DNS 之后，确认按当前配置恢复下发公司出口授权（数据库恢复到旧备份后授权会暂停）",
    split_group: "分流规则（仅在 controller 上预览，节点尚未执行）",
    split_show: "显示规则表版本和按匹配顺序排列的规则，可用 --json 导出",
    split_set: "替换整张分流规则表，非空时最后一条必须是默认规则",
    split_file: "用 show --json 导出，或用 - 从标准输入读取。仅含 rules 时自动读取当前版本。可同时指定 --revision 和 --etag 覆盖文件中的版本",
    split_revision: "仅当规则表仍是第 N 版时才提交，须与 --etag 一起使用",
    split_etag: "与 --revision 同时读到的规则表标识",
    split_clear: "清空当前网络的分流规则。未指定版本时自动读取当前版本",
    split_preview: "在 controller 上预览从指定节点访问目标时首条命中的规则及出口",
    split_target: "目标 IPv4 地址或域名，不带端口",
    split_via: "按虚拟网卡或代理的授权预览",
    split_application: "用于匹配的应用标识",
    group_group: "分组",
    group_list: "分组列表",
    group_show: "分组详情：成员和用到它的规则",
    group_create: "新建分组",
    group_rename: "分组改名",
    group_delete: "删除分组，连同用到它的规则",
    group_add: "把节点加入分组",
    group_remove: "把节点移出分组",
    token_group: "注册令牌",
    token_list: "注册令牌列表",
    token_all: "包含已使用和已过期的令牌",
    token_create: "新建注册令牌。令牌只显示这一次",
    token_expires: "有效期，如 30m、24h、7d",
    token_groups: "加入的节点所在的分组，可写多次",
    token_ip: "预设的虚拟 IP",
    token_successor_of: "要继任的已下线节点",
    token_delete: "删除注册令牌",
    mcp_group: "给 AI Agent 用的 MCP Server",
    mcp_token_group: "MCP 令牌：Agent 连 controller 的 MCP 端点时带的 JWT",
    mcp_token_list: "MCP 令牌列表",
    mcp_token_create: "签发 MCP 令牌。JWT 只显示这一次。写了 --network 就只限这一个网络，没写不限",
    mcp_token_name: "给谁用的，会记在它做的每一条操作上",
    mcp_token_scope: "权限，用逗号隔开或者写多次：read、nodes:enroll、nodes:write、config:write、tests:run、updates:write、networks:write",
    mcp_token_expires_in: "有效期，如 12h、30d，最长 90d",
    mcp_token_revoke: "撤销 MCP 令牌：它的下一次调用就被拒绝",
    rule_group: "访问规则",
    rule_list: "规则列表",
    rule_add: "新建规则：两个分组的节点互相可以访问",
    rule_one_way: "只有源分组能发起",
    rule_enable: "启用规则",
    rule_disable: "停用规则",
    rule_delete: "删除规则",
    name: "名字",
    create_disabled: "新建为停用",
    proxy_group: "代理：在节点上监听，经出口节点出去",
    proxy_list: "代理列表",
    proxy_list_node: "只看监听在这个节点上的",
    proxy_show: "一个代理，带用户名和密码",
    proxy_add: "新建代理。非回环监听地址且未指定用户名密码时将自动生成凭据",
    proxy_bind: "监听地址，端口不能是 0",
    proxy_exit: "出口节点：另一个启用了出口的节点",
    proxy_name: "名字；不写时是 <节点名>-<端口>",
    proxy_protocol: "代理协议，默认 mixed（同时支持 SOCKS5 和 HTTP）",
    proxy_username: "用户名，和密码一起写",
    proxy_password: "密码，和用户名一起写",
    allow_from: "来源白名单，可写多次",
    proxy_optimistic: "乐观回复：on 时不等对端应答",
    exit_optimistic: "乐观回复：on 时不等出口应答（代理自己设了的以代理为准）",
    proxy_set: "修改代理设置（仅更新指定的字段）",
    proxy_set_node: "换到另一个节点上监听",
    proxy_set_credentials: "新的用户名和密码；均留空时，回环地址关闭认证，其他地址重新生成凭据",
    proxy_set_allow_from: "新的来源白名单，可指定多次；仅传入 --allow-from 且不带值表示不限制",
    proxy_set_class: "QoS 类别：auto、interactive、reliable、bulk；设为 default 表示取消单独指定",
    proxy_set_optimistic: "乐观回复：on、off；设为 default 表示取消单独指定",
    proxy_enabled: "启用或停用",
    proxy_ice3proxy: "TCP 流启用 ice3proxy（每条流独占一条到出口的 TCP 连接）。未指定时在交互终端中确认",
    proxy_set_ice3proxy: "是否启用 ice3proxy",
    proxy_delete: "删除代理",
    forward_group: "端口转发",
    forward_list: "端口转发列表",
    forward_add: "新建端口转发。监听端口填 0 表示由监听节点自动分配；目标节点需先启用：i3tctl node set <节点> --forward-target on",
    forward_udp: "UDP（默认 TCP）",
    forward_proxy_protocol: "连接目标后先发送 PROXY protocol 头，使目标服务获取发起节点的虚拟 IP（仅支持 TCP）",
    forward_enable: "启用端口转发",
    forward_disable: "停用端口转发",
    forward_delete: "删除端口转发",
    pair_group: "节点对",
    pair_list: "节点对列表：展示网络中所有节点对，未单独配置的项显示为默认",
    pair_show: "查看一对节点",
    pair_set: "设置节点对",
    pair_keep_alive: "连接常驻",
    pair_congestion: "拥塞控制算法，设为 default 表示恢复节点默认值（bbr）。仅对之后建立的连接生效",
    pair_unset: "节点对恢复默认",
    access_group: "访问关系",
    access_graph: "分组和规则",
    access_check: "检查 FROM 能否访问 TO",
    update_group: "节点更新",
    update_show: "更新设置和状态",
    update_set: "修改更新设置",
    update_auto: "全部节点的自动更新；单个节点用 node set --auto-update",
    update_source: "发布源：URL、目录或 default",
    update_check: "检查发布源",
    update_nodes: "各节点的更新情况",
    update_node: "立即更新指定节点。节点会立即重启，当前连接将会中断",
    update_drain: "排空后更新",
    update_all: "立即更新全部节点。中继逐个更新",
    update_resume: "继续一个被暂停的版本",
    path: "路径诊断：两个方向的路和候选路径",
    routes: "路由矩阵",
    backbone: "骨干：中继之间的延迟",
    stats: "时间序列：5 分钟一个点，留 24 小时；更早的 1 小时一个点，留 7 天",
    stats_series: "要查询的指标序列",
    stats_node: "查询节点、中继或出口指标时需指定对应节点",
    stats_since: "查询的时间范围",
    test: "发起主动测试并等待结果",
    test_a: "发起方",
    test_throughput: "测吞吐：每个方向最多 5 秒或 20 MB",
    test_via: "要测的中继路径，逗号分隔，可写多次",
    test_only: "仅执行指定的测试项",
    no_wait: "发起后立即返回，不等待测试完成",
    tests_group: "主动测试",
    tests_list: "测试列表",
    tests_limit: "条数",
    tests_show: "测试结果",
    tests_cancel: "取消测试",
    tests_matrix: "全网矩阵：每对节点的直连和延迟",
    tests_matrix_show: "仅查看最近一次矩阵测试结果",
    tests_matrix_cancel: "取消正在进行的矩阵测试",
};

const VALUES: Values = Values {
    node: "节点",
    name: "名字",
    id: "编号",
    group: "分组",
    src: "源分组",
    dst: "目的分组",
    address: "地址",
    bind: "监听地址",
    cidr: "地址段",
    ip: "IP",
    url: "URL",
    token: "令牌",
    network: "网络",
    count: "数",
    size: "大小",
    duration: "时长",
    scope: "权限",
    day: "日",
    ports: "端口",
    action: "动作",
    password: "密码",
    reference: "种类:编号",
    predecessor: "原节点",
    listen_node: "监听节点",
    target_node: "目标节点",
    target_addr: "目标地址",
    relays: "中继,…",
    version: "版本",
    source: "发布源",
    file: "文件",
    target: "目标",
};

const UI: Ui = Ui {
    yes: "是",
    no: "否",
    on: "开",
    off: "关",
    online: "在线",
    offline: "离线",
    enabled: "启用",
    disabled: "停用",
    unlimited: "不限",
    never: "从未",
    default: "默认",
    none_found: "没有",
    clauses: "；",

    key: "公钥",
    public_addr: "节点连接地址",
    networks: "网络",
    nodes: "节点",
    newer_version: "新版本",
    of_online: |total, online| format!("{total}（在线 {online}）"),
    relays: "中继",
    exits: "出口",
    rules: "规则",
    proxies: "代理",
    forwards: "端口转发",
    pending_tokens: "待用的注册令牌",
    flows: "流",
    traffic: "流量",
    unreachable_pairs: "不可达的节点对：",
    no_relay_hint: "尚无可用中继。请在其他节点可访问的主机上执行 i3t set can-relay on，再用 i3tctl relay enable 启用。",
    log_header: ["编号", "时间", "网络", "操作", "说明"],

    node_offline: |name| format!("{name} 离线"),
    node_listeners_header: ["编号", "名字", "监听地址", "协议", "连接", "流量", "状态"],
    builtin: "内置",
    forward_name: |id| format!("转发 #{id}"),

    no_exits: "还没有出口",
    health: "健康",
    recent: "最近 5 分钟",
    recent_requests: |requests, failures| format!("{requests} 个请求，出口自身失败 {failures} 个"),
    ports: "端口",
    lan: "局域网",
    family: "地址族",
    connects: "新建连接上限",
    per_minute: |count| format!("每分钟 {count} 个"),
    requests: "请求",
    exit_requests: |total, target, refused, exit| format!("{total} 个，目标失败 {target}，拒绝 {refused}，出口失败 {exit}"),
    state: "状态",
    draining: "正在排空",
    quota: "流量配额",
    seen_by: |name| format!("{name} 看到的"),
    resolve_step: "解析",
    connect_step: "连接",
    tls_step: "TLS",
    exit_refused: "出口不连",
    exit_busy: |name| format!("{name} 正忙：已有测试正在执行或刚结束，请稍后重试"),
    tls_done: "握手完成（不检查证书）",
    family_only: |family| format!("只连 {family}"),
    exit_unanswered: |name| format!("节点 {name} 未响应：可能版本过旧或超过 20 秒未完成"),
    exit_seen: |flows, target, refused, exit, unreachable| {
        format!("{flows} 条流，目标失败 {target}，拒绝 {refused}，出口失败 {exit}，出口不可达 {unreachable}")
    },

    networks_header: ["编号", "名字", "地址段", "节点", "选路模式", "路径限制", "最大中转级数"],
    no_networks: "还没有网络",
    domain: "域名后缀",
    cidr: "地址段",
    routing: "选路模式",
    reach: "路径限制",
    max_relay_hops: "最大中转级数",
    class: "QoS",
    ack_eliciting_threshold: "确认阈值",
    max_ack_delay: "确认最长等待",
    bundle_small_packets: "合并小包",
    vnet_offload: "虚拟网卡分段卸载",
    vnet_mtu: "虚拟网卡默认 MTU",
    default_is: |default| format!("（默认 {default}）"),
    exit_hold: |node| {
        format!(
            "公司出口授权已暂停：节点 {node} 确认过的授权不在控制器的记录里，数据库可能已恢复到旧备份。\n\
             请核对各出口的分组、网段、端口和 DNS，然后执行 i3tctl exit confirm。"
        )
    },
    exit_confirmed: "已确认，公司出口授权按当前配置恢复下发",
    exit_not_held: "公司出口授权没有暂停，无需确认",

    split_read_error: "无法读取分流规则 JSON",
    split_incomplete_version: "分流表缺少 revision 或 etag，请重新用 show --json 导出后合入改动。文件",
    split_notice: "仅供 controller 预览，节点尚未执行分流规则。",
    split_revision: "规则表版本",
    split_header: ["序号", "条件", "匹配值", "动作"],
    split_domain: "域名",
    split_application: "应用",
    split_gateway: "网关",
    split_direct: "本地直连",
    split_block: "阻断",
    split_result: "预览结果",
    split_mesh: "按组网规则处理",
    split_legacy: "未配置分流规则，沿用现有选路",
    split_unavailable: "网关不可用",
    split_unauthorized: "未授权使用该网关",
    split_no_vnet: "源节点或网关的虚拟网卡不可用",

    nodes_header: ["编号", "名字", "虚拟 IP", "状态", "角色", "版本", "平台", "分组"],
    no_nodes: "还没有节点",
    exit: "出口",
    relay: "中继",
    forward: "端口转发",
    forward_target: "转发目标",
    groups: "分组",
    roles: "角色",
    reachability: "从 controller 试连：",
    reachability_header: ["协议", "地址", "延迟 ms", "结果"],
    reachable: "可达",
    reachability_note: "此结果仅反映 controller 到中继的连通性，各节点能否使用中继取决于自身的连接结果。",
    fqdn: "域名",
    virtual_ip: "虚拟 IP",
    last_seen: "最后在线",
    version: "版本",
    hostname: "主机名",
    update: "更新",
    declared: "声明",
    relay_settings: |addresses, bandwidth| format!("{addresses}；带宽上限 {bandwidth}"),
    relay_address: |address, source| format!("{address}（{source}）"),
    no_address_yet: "地址未知，等待节点连接 controller",
    declared_address: "声明的中继地址",
    warnings: "提醒",
    stats_header: ["时间", "值"],
    exit_settings: |ports, lan, upstream| format!("端口 {ports}，局域网 {lan}，上游代理 {upstream}"),
    dial_out_only: "只主动连接",
    from_network: "沿用网络设置",
    pinned: "固定挂靠的中继",
    profile: "性能档位",
    vnet: "虚拟网卡",
    vnet_traffic: |sent, received, traffic, dropped| format!("发 {sent} 包，收 {received} 包，{traffic}，丢 {dropped} 包"),
    profile_local: "节点本机决定",
    profile_running: |profile, threads| format!("在用 {profile}，{threads} 个工作线程"),
    restart_pending: "重启后才全部生效",
    local_overrides: |items| format!("本机改了 {items}"),
    netmap_versions: |current, sent, acked| format!("第 {current} 版，已发 {sent}，已确认 {acked}"),
    internet_interfaces: "可选出口网卡",
    endpoints: "候选端点",
    observed: "看到的地址",
    egress: "出口地址",
    attached: "挂靠",
    shared_attachment: "额外挂靠",
    reach_counts: |reached, unreached, unknown| format!("{reached} 个可达，{unreached} 个不可达，{unknown} 个未上报"),
    relay_reach: "在线的节点",
    reached_by_header: ["节点", "状态", "结果", "时间"],
    relay_users_header: ["从", "到", "每秒"],
    relay_users_other: "其余",
    switches_of: |from, to| format!("{from} → {to} 最近的换路"),
    relays_header: ["编号", "名字", "状态", "在线的节点", "地址", "带宽上限", "转发/秒"],
    nat: "NAT",
    mapping_varies: "端口映射随对端变化，无法 NAT 打洞",
    no_udp: "UDP 不可用：可达中继均仅经 TCP 连接",
    reported: "上报",

    routes_header: ["对端", "虚拟 IP", "路", "延迟 ms", "方式", "直连", "另一种模式", "换上", "流", "流量 ↑/↓"],
    no_peers: "没有对端",
    matrix_header: ["从", "到", "路", "延迟 ms", "方式", "上报"],
    stale: "过期",
    never_reported: "没有上报过的节点",
    path_header: ["方向", "路", "推算 ms", "连接实测 ms", "方式", "来源", "数据"],
    switched_ago: |ago| format!("{ago}换上"),
    path_from_report: |name| format!("无法查询节点 {name}，当前使用其上报数据"),
    path_no_data: "没有数据",
    path_not_peers: "访问规则没有连通这两个节点",
    candidates_of: |from, to, mode| format!("{from} → {to} 的候选路径（{mode}）"),
    why_this_route: "为什么",
    no_measurements: "还没有测量值",
    candidates_header: ["", "路", "代价 ms", "负载 %", "各段"],
    segment: |from, to, rtt, jitter, loss| format!("{from}→{to} {rtt} ms ±{jitter} 丢包 {loss}%"),
    no_relays: "还没有中继",
    backbone_header: ["中继", "在线", "状态", "负载 %", "数据 ms", "来自", "可达", "链路"],
    backbone_link: |to, rtt, jitter, loss| format!("{to} {rtt} ms ±{jitter} 丢包 {loss}%"),
    backbone_down: |to| format!("{to} 不通"),
    backbone_nobody: "无节点响应：当前没有在线且版本支持的节点。",

    auto_update: "自动更新",
    source: "发布源",
    latest: "最新版本",
    security: "安全",
    security_floor: |floor| format!("低于 {floor} 的版本有已知的安全问题"),
    not_found_yet: "还没有查到",
    checked: "上次检查",
    check_failed: "检查失败",
    update_counts: |total, updating, outdated, manual, failed, up_to_date| {
        format!("{total} 个：更新中 {updating}，可更新 {outdated}，需手动更新 {manual}，失败 {failed}，最新 {up_to_date}")
    },
    controller_too_old: |min| format!("该版本要求 controller 至少为 {min}，请先手动更新 controller。"),
    controller_newer: |version| format!("controller 也有新版本 {version}，需手动更新。"),
    packages_header: ["平台", "大小", "状态", "原因"],
    deleted_node: "已删除的节点",
    paused: |version, node, at, why| format!("{version} 已暂停：{node} 于 {at} 更新失败，{why}"),
    resume_hint: |version| format!("继续：i3tctl update resume {version}"),
    node_updates_header: ["编号", "名字", "状态", "版本", "新版本", "自己更新", "自动更新", "更新"],
    too_old: "版本过旧",
    updating_to: |version| format!("更新到 {version}"),
    nothing_to_update: "没有可以下发的版本",
    ordered: "已下发",
    queued: "排队中",
    skipped: |name| format!("跳过 {name}"),
    when_idle: "空闲时",
    now: "立即",
    after_drain: "排空后",
    ordered_to: |version, timing| format!("已下发：{timing}更新到 {version}"),
    available: |version| format!("有新版本 {version}"),
    up_to_date: "已是最新",
    security_update: "安全更新",
    security_problem: "这个版本有已知的安全问题",

    access_header: ["方向", "节点", "虚拟 IP", "规则"],
    can_reach: "可以访问",
    reachable_by: "可被访问",
    not_acknowledged: |name| format!("{name} 尚未确认当前配置，仍按旧规则判定"),
    tokens_header: ["编号", "开头", "状态", "过期", "使用者", "虚拟 IP", "继任", "分组"],
    no_tokens: "没有注册令牌",
    token_created: |id, expires| format!("注册令牌 #{id}，将于 {expires} 过期。仅显示这一次："),
    token_use: "在待加入节点上执行：echo <令牌> | i3t join",
    mcp_tokens_header: ["编号", "名字", "状态", "过期", "网络", "权限", "JTI"],
    no_mcp_tokens: "没有 MCP 令牌",
    any_network: "不限网络",
    only_network: |network| format!("只限网络 {network}"),
    mcp_token_created: |id, name, scopes, limit, expires| {
        format!("MCP 令牌 #{id}（{name}），权限 {scopes}，{limit}，将于 {expires} 过期。仅显示这一次：")
    },
    mcp_token_use: "配进客户端时作为请求头 Authorization: Bearer <令牌>。在 Claude Code 里添加：",
    mcp_token_revoked: |id, name| format!("MCP 令牌 #{id}（{name}）已撤销"),
    by_mcp_token: |name, jti| format!("MCP 令牌 {name}，jti {jti}"),
    rules_header: ["编号", "源", "", "目的", "启用", "名字"],
    no_rules: "没有规则",
    rule: "规则",
    proxies_header: ["编号", "节点", "监听地址", "协议", "出口", "认证", "ice3proxy", "状态", "连接", "名字"],
    no_proxies: "没有代理",
    proxy: "代理",
    listen_node: "监听节点",
    listen_at: "监听地址",
    allowed_from: "来源白名单",
    username: "用户名",
    password: "密码",
    no_authentication: "无需认证（仅限回环地址）",
    usage: "用量",
    proxy_use: "用法",
    forwards_header: ["编号", "协议", "监听", "目标", "状态", "监听状态", "连接", "流量", "来源白名单", "名字"],
    no_forwards: "没有端口转发",
    pairs_header: ["A", "B", "连接常驻", "拥塞控制"],
    no_pairs: "没有节点对：网络中节点不足两个",
    pair_default: "默认",
    keep_alive: "连接常驻",
    lanes: "ice3proxy",
    congestion: "拥塞控制",
    congestion_default: "默认",
    no_effect: "未生效",
    dialers: "拨号",
    peer_lanes: |dials, control, idle, ready, parked, counts| {
        let dials = if dials { "拨号" } else { "被拨" };
        let control = if control { "控制连接正常" } else { "控制连接断开" };
        format!("{dials}，{control}；空闲 {idle}/{ready}/{parked}；{counts}")
    },
    lane_counts: |counts: &LaneCounts, bytes| {
        format!(
            "使用中 {}，拨号中 {}；取用 {}（等待 {}，{} ms，失败 {}），回退 {}，拨号失败 {}，拒绝 {}；{bytes}",
            counts.in_use,
            counts.dialling,
            counts.claims,
            counts.claims_waited,
            counts.claim_wait_ms,
            counts.claims_failed,
            counts.fallbacks,
            counts.dial_failures,
            counts.refused
        )
    },
    total: "合计",
    handshake_failures: "握手失败",
    handshake_failure_counts: |deadline, unknown_key, tls, protocol, busy| {
        format!("超时 {deadline}，未知公钥 {unknown_key}，TLS {tls}，协议错误 {protocol}，连接过多 {busy}")
    },
    groups_header: ["编号", "名字", "节点数", "规则数"],
    no_groups: "没有分组",
    graph_groups_header: ["分组", "节点数", "节点"],
    group_deleted: |name, nodes, rules| format!("分组 {name} 已删除：已移出 {nodes} 个节点，删除 {rules} 条规则"),
    unconnected: "没有被规则连通的节点",
    unacknowledged: "尚未确认当前配置的节点",
    can_access: |from, to| format!("{from} 可以访问 {to}"),
    cannot_access: |from, to| format!("{from} 不能访问 {to}：没有规则连通"),

    test: "测试",
    throughput: "吞吐",
    test_failed: "测试失败",
    path_quality: "路径质量",
    quality_header: ["路", "为什么测", "回答", "丢包 %", "去程 %", "回程 %", "最小 ms", "平均 ms", "P95 ms", "抖动 ms", "代价 ms", "结果"],
    mode_choices: "两种选路模式的选择",
    choices_header: ["方向", "模式", "现在", "自动选路（默认）", "延迟优先"],
    cheaper_path: |route, ms| format!("；更便宜：{route} {ms} ms"),
    note: "注意",
    hosts_title: "主机",
    hosts_header: ["节点", "系统", "核", "CPU 头一秒", "CPU 最忙", "负载", "内存可用/总", "进程", "连接"],
    host_process: |memory, threads, uptime| match threads {
        Some(threads) => format!("{memory}，{threads} 个线程，运行了 {uptime}"),
        None => format!("{memory}，运行了 {uptime}"),
    },
    host_connections: |connections| {
        let relay = connections.relay_clients.map_or_else(String::new, |clients| format!("，中继上 {clients} 个会话"));
        format!(
            "{} 个对端，挂靠 {} 个中继{relay}，{} 条流，ice3proxy 在用 {} 空闲 {}",
            connections.peers, connections.relays, connections.streams, connections.lanes_in_use, connections.lanes_idle
        )
    },
    cpu_note: "CPU：整机 / 节点进程。进程按单核计，可超过 100%；吞吐测试期间接近 100% 表示单核已满载",
    peer_connection_title: "到对端的连接（计数是测试期间的）",
    peer_connection_header: [
        "节点",
        "路",
        "往返 ms",
        "最小 ms",
        "窗口",
        "包长",
        "拥塞控制",
        "发包",
        "丢包",
        "丢包 %",
        "发出 / 收到",
        "建立了",
    ],
    no_connection: "没有连接",
    direct_capability: "直连",
    already_direct: "已经直连",
    reason: "原因",
    connected: "已连接",
    not_connected: "未连接",
    direct_side: |connected, udp, candidates| format!("{connected}，UDP {udp}，候选地址 {candidates} 个"),
    other_way_back: |other, answered| format!("{answered} 个响应中有 {other} 个沿对端路径返回"),
    throughput_title: "吞吐",
    throughput_header: ["路", "上行 Mbit/s", "上行", "上行 ms", "下行 Mbit/s", "下行", "下行 ms", "固定路径", "结果"],
    throughput_note: |transport, congestion, bytes, ms| {
        format!("{transport} + {congestion}，每个方向最多 {bytes} 或 {ms} ms，速率不算起步的四分之一")
    },
    tests_header: ["编号", "A", "B", "状态", "开始", "直连", "平均 ms", "项"],
    no_tests: "没有测试",
    matrix: "全网矩阵",
    matrix_progress: |finished, total, concurrency| format!("{finished}/{total} 对，同时 {concurrency} 个"),
    cells_header: ["节点对", "测试", "直连", "直连 ms", "路", "平均 ms", "丢包 %", "结果"],

    no_token: "缺少管理令牌：请提供 --token 或设置环境变量 I3T_ADMIN_TOKEN",
    no_networks_yet: "尚无网络：请先运行 i3tctl network create <名字>",
    several_networks: |names| format!("存在多个网络（{names}）：请使用 --network 或环境变量 I3T_NETWORK 指定"),
    test_started: |id| format!("测试 #{id} 已开始，等待结果"),
    matrix_started: "全网矩阵已开始，等待结果",
    both_nodes: "需要指定两个节点",
    wait_timeout: |secs| format!("等待超过 {secs} 秒仍未完成，请稍后使用 i3tctl tests show 查看"),
    no_such_node: |reference| format!("没有节点 {reference}"),
    no_such_group: |reference| format!("没有分组 {reference}"),
    no_such_network: |reference| format!("没有网络 {reference}"),
    no_such_forward: |id| format!("没有端口转发 #{id}"),
    network_deleted: |name| format!("网络 {name} 已删除"),
    node_deleted: |name| format!("节点 {name} 已删除"),
    token_deleted: |id| format!("注册令牌 #{id} 已删除"),
    rule_deleted: |id| format!("规则 #{id} 已删除"),
    proxy_deleted: |id| format!("代理 #{id} 已删除"),
    forward_deleted: |id| format!("端口转发 #{id} 已删除"),
    pair_unset: |a, b| format!("节点对 #{a} ↔ #{b} 已恢复默认"),
    bad_version: |text| format!("版本号格式无效：{text}"),
    must_be: |values| format!("可选值：{values}"),
    ask_ice3proxy: "是否启用 ice3proxy？[y/N] ",
    answer_unreadable: "无法读取输入",
    too_large: "太大",
    url_scheme: |url| format!("管理 API 地址必须以 http:// 开头：{url}"),
    http_client: "初始化 HTTP 客户端",
    cannot_connect: |base| format!("无法连接管理 API {base}"),
    read_response: "读取 controller 响应",
    not_json: "controller 响应不是有效的 JSON",
    token_rejected: |said| format!("{said}。请检查 --token 或 I3T_ADMIN_TOKEN。"),
    unexpected_response: |status| format!("controller 返回了 HTTP {status}，且响应格式无效。请确认 --url 是否为管理 API 地址。"),
    version_mismatch: "controller 响应格式与当前版本的 i3tctl 不兼容",
};

fn log(entry: &LogEntry) -> Option<String> {
    let p = Params::of(entry);
    let lang = Lang::ZhCn;
    if entry.action == action::ADMIN_TOKEN {
        return Some("生成新的管理令牌".to_owned());
    }
    if p.is_empty() {
        return None;
    }
    let node = || p.thing("node_name", "node");
    let switch = |key: &str| if p.flag(key) { "开" } else { "关" };
    let arrow = || if p.text("direction") == "one_way" { "->" } else { "<->" };
    let pair = || format!("{} ↔ {}", p.thing("a_name", "a"), p.thing("b_name", "b"));
    let (src, dst, group) = (|| p.thing("src_name", "src"), || p.thing("dst_name", "dst"), || p.thing("group_name", "group"));
    let cause = || p.decode::<UpdateCause>("cause").map_or_else(|| p.text("reason"), |cause| (lang.codes().update_cause)(&cause));
    let timing = || match p.text("timing").as_str() {
        "now" => "立即",
        "after_drain" => "排空后",
        _ => "空闲时",
    };
    Some(match entry.action.as_str() {
        action::NETWORK_CREATE => format!("新建网络 {}（{}）", p.thing("network_name", "network"), p.text("cidr")),
        action::NETWORK_UPDATE => format!("修改网络 {}", p.thing("network_name", "network")),
        action::NETWORK_DELETE => format!("删除网络 {}", p.thing("network_name", "network")),
        action::NETWORK_EXIT_HOLD => format!(
            "{} 确认过的公司出口授权不在记录里，网络 {} 的出口授权已暂停",
            p.thing("node_name", "node"),
            p.thing("network_name", "network")
        ),
        action::NETWORK_EXIT_CONFIRM => format!("确认网络 {} 的公司出口授权，恢复下发", p.thing("network_name", "network")),
        action::NETWORK_SPLIT_ROUTES_UPDATE => {
            format!("更新网络 {} 的分流规则（{} 条）", p.thing("network_name", "network"), p.text("count"))
        }
        action::NODE_ENROLL if p.has("predecessor") => {
            format!("{} 加入（{}），继任 {}", node(), p.text("virtual_ip"), p.thing("predecessor_name", "predecessor"))
        }
        action::NODE_ENROLL if p.has("login_user") => {
            format!("{} 经浏览器授权加入（{}），{} 批准", node(), p.text("virtual_ip"), p.text("login_user"))
        }
        action::NODE_ENROLL => format!("{} 加入（{}）", node(), p.text("virtual_ip")),
        action::NODE_UPDATE => {
            let changes = p.changes().map(|changes| {
                let mut out = Vec::new();
                let get = |key: &str| changes.get(key);
                if let Some(name) = get("name") {
                    out.push(format!("改名为 {}", name["to"].as_str().unwrap_or_default()));
                }
                if let Some(address) = get("virtual_ip") {
                    out.push(format!("虚拟 IP {}", address["to"].as_str().unwrap_or_default()));
                }
                if get("groups").is_some() {
                    out.push("分组".to_owned());
                }
                if get("dial_out_only").is_some() {
                    out.push("只主动连接".to_owned());
                }
                if get("routing").is_some() || get("reach").is_some() {
                    out.push("选路".to_owned());
                }
                if get("pinned_relays").is_some() {
                    out.push("固定挂靠的中继".to_owned());
                }
                if let Some(profile) = get("profile") {
                    out.push(format!("性能档位 {}", profile.as_str().unwrap_or("默认")));
                }
                if let Some(on) = get("forward_target").and_then(serde_json::Value::as_bool) {
                    out.push(if on { "可以作为转发目标" } else { "不再作为转发目标" }.to_owned());
                }
                if let Some(on) = get("auto_update").and_then(serde_json::Value::as_bool) {
                    out.push(format!("自动更新{}", if on { "开" } else { "关" }));
                }
                lang.list(out)
            });
            format!("修改节点 {}：{}", node(), changes.unwrap_or_default())
        }
        action::NODE_DELETE => format!("删除节点 {}", node()),
        action::NODE_SUCCEED => format!("{} 继任 {}", node(), p.thing("predecessor_name", "predecessor")),
        action::NODE_RELAY_ENABLE => format!("启用中继：{}", node()),
        action::NODE_RELAY_DISABLE => format!("停用中继：{}", node()),
        action::NODE_RELAY_WITHDRAWN => format!("{} 撤回声明，中继已停用", node()),
        action::NODE_EXIT_ENABLE => format!("启用出口：{}", node()),
        action::NODE_EXIT_DISABLE => format!("停用出口：{}", node()),
        action::NODE_EXIT_WITHDRAWN => format!("{} 撤回声明，出口已停用", node()),
        action::NODE_FORWARD_WITHDRAWN => format!("{} 撤回声明，{} 条端口转发已停用", node(), p.text("forwards")),
        action::MCP_TOKEN_CREATE => {
            let limit =
                if p.has("network") { format!("只限网络 {}", p.thing("network_name", "network")) } else { "不限网络".to_owned() };
            format!("签发 MCP 令牌 #{}（{}），权限 {}，{limit}", p.text("token"), p.text("name"), p.text("scopes"))
        }
        action::MCP_TOKEN_REVOKE => format!("撤销 MCP 令牌 #{}（{}）", p.text("token"), p.text("name")),
        action::MCP_KEY_ROTATE => format!("签 MCP 令牌的密钥换了，原来签的令牌全部作废：{} 个", p.text("revoked")),
        action::TOKEN_CREATE => format!("新建注册令牌 #{}（{}…）", p.text("token"), p.text("prefix")),
        action::TOKEN_DELETE => format!("删除注册令牌 #{}", p.text("token")),
        action::LOGIN_APPROVE => format!(
            "{} 在浏览器里批准设备 {}（{}）加入网络 {}",
            p.text("user"),
            p.text("device"),
            p.text("platform"),
            p.thing("network_name", "network")
        ),
        action::LOGIN_DENY => format!("{} 在浏览器里拒绝了设备 {}（{}）", p.text("user"), p.text("device"), p.text("platform")),
        action::LOGIN_CANCEL => format!("取消设备 {} 的浏览器入网申请 #{}", p.text("device"), p.text("request")),
        action::LOGIN_WITHDRAWN => {
            format!(
                "已收回 {} 批准加入网络 {} 的授权，设备 {} 需要重新申请",
                p.text("user"),
                p.thing("network_name", "network"),
                p.text("device")
            )
        }
        action::RULE_CREATE => format!("新建规则 #{} {} {} {}", p.text("rule"), src(), arrow(), dst()),
        action::RULE_UPDATE => {
            let state = if p.flag("enabled") { "启用" } else { "停用" };
            format!("修改规则 #{} {} {} {}（{state}）", p.text("rule"), src(), arrow(), dst())
        }
        action::RULE_DELETE => format!("删除规则 #{}", p.text("rule")),
        action::GROUP_CREATE => format!("新建分组 {}", group()),
        action::GROUP_RENAME => format!("分组 {} 改名为 {}", p.text("from"), p.text("to")),
        action::GROUP_DELETE => format!("删除分组 {}：{} 个节点，{} 条规则", group(), p.text("nodes"), p.text("rules")),
        action::GROUP_MEMBERS => {
            let mut clauses = Vec::new();
            for (key, verb) in [("added", "加入"), ("removed", "移出")] {
                let names = p.names(key, "node_name", "node");
                if !names.is_empty() {
                    clauses.push(format!("{verb} {}", lang.list(names)));
                }
            }
            format!("分组 {}：{}", group(), clauses.join("；"))
        }
        action::CREDENTIAL_CREATE => format!("新建凭据 {}", p.thing("credential_name", "credential")),
        action::CREDENTIAL_UPDATE => format!("修改凭据 {}", p.thing("credential_name", "credential")),
        action::CREDENTIAL_REVOKE => format!("吊销凭据 {}", p.thing("credential_name", "credential")),
        action::CREDENTIAL_DELETE => format!("删除凭据 {}", p.thing("credential_name", "credential")),
        action::CREDENTIAL_EXHAUSTED => format!("凭据 {} 流量已耗尽", p.thing("credential_name", "credential")),
        action::LISTENER_CREATE => format!("新建监听器 {}（{} {}）", p.thing("listener_name", "listener"), node(), p.text("bind")),
        action::LISTENER_UPDATE => format!("修改监听器 {}（{} {}）", p.thing("listener_name", "listener"), node(), p.text("bind")),
        action::LISTENER_DELETE => format!("删除监听器 {}", p.thing("listener_name", "listener")),
        action::PROXY_CREATE => {
            let lane = if p.flag("lane") { "，启用 ice3proxy" } else { "" };
            format!("新建代理 {}（{} {}）{lane}", p.thing("proxy_name", "proxy"), node(), p.text("bind"))
        }
        action::PROXY_UPDATE => format!("修改代理 {}（{} {}）", p.thing("proxy_name", "proxy"), node(), p.text("bind")),
        action::PROXY_DELETE => format!("删除代理 {}", p.thing("proxy_name", "proxy")),
        action::FORWARD_CREATE | action::FORWARD_UPDATE | action::FORWARD_DELETE => {
            let verb = match entry.action.as_str() {
                action::FORWARD_CREATE => "新建",
                action::FORWARD_UPDATE => "修改",
                _ => "删除",
            };
            format!(
                "{verb}端口转发 #{}：{} {} → {} {}",
                p.text("forward"),
                p.thing("listen_node_name", "listen_node"),
                p.text("bind"),
                p.thing("target_node_name", "target_node"),
                p.text("target_addr")
            )
        }
        action::PAIR_SET => format!("节点对 {}：连接常驻 {}", pair(), switch("keep_alive")),
        action::PAIR_DELETE => format!("节点对 {} 恢复默认", pair()),
        action::UPDATE_SETTINGS => format!("自动更新 {}，发布源 {}", switch("auto_update"), p.text("source")),
        action::UPDATE_RELEASE => format!("发布源上有新版本 {}", p.text("version")),
        action::UPDATE_PAUSE => format!("{} 更新到 {} 失败，暂停这个版本：{}", node(), p.text("version"), cause()),
        action::UPDATE_FAILURE => format!("{} 报告 {} 不可用：{}", node(), p.text("version"), cause()),
        action::UPDATE_RESUME => format!("继续 {} 的自动更新", p.text("version")),
        action::UPDATE_FORCE => format!("立即更新 {}（{}）", node(), timing()),
        action::UPDATE_FORCE_ALL => format!("立即更新全部节点（{}）：{} 个", timing(), p.text("nodes")),
        action::GEO_INSTALL => format!("安装城市级地址库 {}", p.text("kind")),
        action::GEO_REMOVE => format!("删除城市级地址库 {}", p.text("kind")),
        action::TEST_START => format!("主动测试 #{}：{} → {}", p.text("test"), p.thing("a_name", "a"), p.thing("b_name", "b")),
        action::TEST_CANCEL => format!("取消主动测试 #{}", p.text("test")),
        action::TEST_MATRIX => format!("开始全网矩阵 #{}：{} 对", p.text("matrix"), p.text("pairs")),
        action::TEST_MATRIX_CANCEL => "取消全网矩阵".to_owned(),
        _ => return None,
    })
}
