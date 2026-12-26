//! 节点程序在终端上说的、出自这个 crate 的话：配置文件的模板，和交互的命令（`i3t join`、`i3t status`、`i3t set`、
//! `i3t self-check`）出错时的说明。两种语言各一份，按进程的语言（`i3t_lang::current`）取。
//!
//! 运行中的节点写进日志的话不在这里：日志照旧是中文。所以这里只放交互的命令走到的地方；`i3t run` 和交互的命令共用、
//! 出了错会进日志的地方（状态目录里文件的读写、长连接）保持原样。

use std::path::Path;

use i3t_lang::Lang;

use crate::vnet::Locked;

/// 一种语言的文字。
#[derive(Debug)]
pub(crate) struct Texts {
    /// 第一次写出来的配置文件，注释是这种语言的。里面的值就是默认值。
    pub(crate) template: &'static str,
    pub(crate) read_config: fn(&Path) -> String,
    pub(crate) config_error: fn(&Path) -> String,
    pub(crate) write_config: fn(&Path) -> String,
    pub(crate) create_config: fn(&Path) -> String,
    pub(crate) port_zero: &'static str,
    pub(crate) proxy_not_loopback: fn(&str, &str) -> String,
    pub(crate) metrics_not_loopback: fn(&str) -> String,
    pub(crate) same_proxy_address: fn(&str) -> String,
    pub(crate) unknown_setting: fn(&str) -> String,
    pub(crate) not_a_switch: fn(&str) -> String,
    pub(crate) unknown_profile: fn(&str) -> String,
    pub(crate) bad_relay_address: fn(&str) -> String,
    pub(crate) bad_mtu: fn(&str) -> String,
    pub(crate) bad_lane_pool: fn(&str) -> String,
    pub(crate) performance_range: fn(&str, u64, u64) -> String,
    pub(crate) not_an_address: fn(&str) -> String,
    pub(crate) create_state_dir: fn(&Path) -> String,
    pub(crate) restrict_state_dir: fn(&Path) -> String,
    /// Windows 上已有的状态目录（或里面的一项）不能用：属主（SID）不可信。
    #[cfg(windows)]
    pub(crate) untrusted_owner: fn(&str) -> String,
    /// Windows 上已有的状态目录（或里面的一项）不能用：这个账户（SID）能写或者能改权限。
    #[cfg(windows)]
    pub(crate) untrusted_writer: fn(&str) -> String,
    /// Windows 上已有的状态目录（或里面的一项）不能用：没有访问控制列表。
    #[cfg(windows)]
    pub(crate) no_dacl: &'static str,
    pub(crate) parse_key: fn(&Path) -> String,
    pub(crate) read_key: fn(&Path) -> String,
    pub(crate) generate_key: &'static str,
    pub(crate) find_program: &'static str,
    pub(crate) not_a_token: &'static str,
    pub(crate) not_joined: &'static str,
    pub(crate) enroll_timeout: &'static str,
    pub(crate) enroll_pending: &'static str,
    pub(crate) enroll_wrong_device: &'static str,
    pub(crate) enroll_rejected: fn(&str) -> String,
    pub(crate) enroll_try_later: fn(&str) -> String,
    pub(crate) enroll_unexpected: fn(&str) -> String,
    pub(crate) enroll_closed: &'static str,
    pub(crate) connect: Connect,
    pub(crate) probe_close: &'static str,
    pub(crate) probe_refused: &'static str,
    /// `i3t ping` 的节点写得不对。
    pub(crate) bad_peer: fn(&str) -> String,
    /// `[local]` 里、`i3t local allow` 的账户写得不对。
    pub(crate) bad_account: fn(&str) -> String,
    pub(crate) rpc: Rpc,
}

/// 本机 RPC 的说明：Core 回给客户端的错误（按客户端握手时说的语言），和命令行连它时出的错。
#[derive(Debug)]
pub(crate) struct Rpc {
    pub(crate) hello_first: &'static str,
    pub(crate) hello_again: &'static str,
    pub(crate) identity: &'static str,
    pub(crate) unauthorized: fn(&str) -> String,
    pub(crate) api_mismatch: fn(u32, u32) -> String,
    pub(crate) busy: &'static str,
    pub(crate) bad_frame: &'static str,
    pub(crate) bad_request: fn(&str) -> String,
    pub(crate) id_in_use: fn(u64) -> String,
    pub(crate) unknown_message: fn(&str) -> String,
    pub(crate) unknown_method: fn(&str) -> String,
    pub(crate) unknown_topic: fn(&str) -> String,
    pub(crate) forbidden: fn(&str) -> String,
    pub(crate) ping_count: fn(u32) -> String,
    pub(crate) interval: fn(u64, u64) -> String,
    pub(crate) too_many_subscriptions: fn(usize) -> String,
    pub(crate) internal: fn(&str) -> String,
    /// 这个方法（第一个参数）在 Core 现在的阶段（第二个参数）用不了。
    pub(crate) wrong_state: fn(&str, &str) -> String,
    pub(crate) already_joined: &'static str,
    /// 公司模式的直出阻断还开着（或者还在清理），这件事做不了：[`crate::vnet::Locked`] 里说了每一样为什么。
    pub(crate) exit_locked: fn(Locked) -> &'static str,
    /// 还没有加入网络，谈不上让它的 controller 选出口。
    pub(crate) exit_control_unjoined: &'static str,
    /// 静态模式（`i3t run --static`）下没有 controller。
    pub(crate) fixed_netmap: &'static str,
    pub(crate) no_changes: &'static str,
    /// `local.allow` 只能给 reader 和 operator。
    pub(crate) listed_role: &'static str,
    /// `local.allow` 的账户在这台机器上找不到。
    pub(crate) unresolved: fn(&str) -> String,
    pub(crate) log_level: fn(&str) -> String,
}

/// 连 controller 时每一步出错的说明。`i3t run` 的长连接用中文的这一份（它出错只进日志），交互的命令用当前语言的。
#[derive(Debug)]
pub(crate) struct Connect {
    pub(crate) tls_config: &'static str,
    pub(crate) server_name: &'static str,
    pub(crate) tcp: fn(&str) -> String,
    pub(crate) nodelay: &'static str,
    pub(crate) handshake: &'static str,
    pub(crate) timeout: fn(&str) -> String,
}

/// 这个进程的语言的文字。
pub(crate) fn texts() -> &'static Texts {
    texts_in(i3t_lang::current())
}

pub(crate) const fn texts_in(lang: Lang) -> &'static Texts {
    match lang {
        Lang::ZhCn => &ZH,
        Lang::English => &EN,
    }
}

static ZH: Texts = Texts {
    template: TEMPLATE_ZH,
    read_config: |path| format!("读取配置文件 {}", path.display()),
    config_error: |path| format!("配置文件 {} 存在错误", path.display()),
    write_config: |path| format!("写入配置文件 {}", path.display()),
    create_config: |path| format!("创建配置文件 {}", path.display()),
    port_zero: "port 不能为 0：其他节点需要通过固定端口访问本节点",
    proxy_not_loopback: |name, addr| {
        format!(
            "{name} = \"{addr}\" 不是回环地址：本机组网入口仅允许绑定 127.0.0.1 或 [::1]。面向其他机器、经出口转发的代理请在 WebUI 的代理中配置。"
        )
    },
    metrics_not_loopback: |addr| format!("metrics.listen = \"{addr}\" 不是回环地址：指标接口无认证保护，仅允许绑定 127.0.0.1 或 [::1]。"),
    same_proxy_address: |addr| format!("proxy.socks5 与 proxy.http 不能使用相同地址 {addr}"),
    unknown_setting: |other| {
        format!(
            "未知设置项 {other}：支持 can-exit、can-relay、relay-address、throughput-tests、profile、network、exit-node、exit-mode、exit-allow-lan、exit-dns、exit-control、firewall、mtu、offload、lane-pool"
        )
    },
    not_a_switch: |other| format!("\"{other}\" 不是有效的开关值：请填写 on 或 off"),
    unknown_profile: |other| format!("未知性能档位 \"{other}\"：支持 low-footprint、balanced、high-throughput"),
    bad_relay_address: |text| {
        format!("\"{text}\" 不是有效的中继地址：请填写其他节点可达的“地址:端口”（如 \"203.0.113.9:40330\"）或 \"off\"")
    },
    bad_mtu: |text| format!("无效的虚拟网卡 MTU \"{text}\"：请填写 576 至 1500 之间的字节数（默认 1280）"),
    bad_lane_pool: |text| format!("无效的 ice3proxy 预备连接数 \"{text}\"：请填写 0 至 64 之间的整数（默认 4）"),
    performance_range: |key, low, high| format!("performance.{key} 必须在 {low} 至 {high} 之间"),
    not_an_address: |text| format!("\"{text}\" 不是有效地址：请填写“地址:端口”（如 \"127.0.0.1:1080\"）或 \"off\""),
    create_state_dir: |path| format!("创建状态目录 {}", path.display()),
    restrict_state_dir: |path| format!("设置状态目录 {} 权限", path.display()),
    #[cfg(windows)]
    untrusted_owner: |sid| {
        format!("属主为 {sid}，不是 SYSTEM、Administrators 或当前用户，可能是其他用户预先创建的：请检查后将其删除，再重新运行")
    },
    #[cfg(windows)]
    untrusted_writer: |sid| format!("{sid} 可以写入或修改其权限，其中的内容可能已被改动：请检查后撤销该账户的权限或将其删除，再重新运行"),
    #[cfg(windows)]
    no_dacl: "没有访问控制列表，所有用户都可以写入，其中的内容可能已被改动：请检查后为其设置权限或将其删除，再重新运行",
    parse_key: |path| format!("无法解析私钥文件 {}", path.display()),
    read_key: |path| format!("读取私钥文件 {}", path.display()),
    generate_key: "生成节点私钥",
    find_program: "无法定位当前运行的可执行文件路径",
    not_a_token: "无效的注册令牌：令牌以 i3t- 开头，可在 WebUI 的“添加节点”中生成",
    not_joined: "尚未加入网络",
    enroll_timeout: "等待 controller 响应注册请求超时",
    enroll_pending: "本次注册结果待确认，Core 将自动连接原 controller 核对。请勿重新申请",
    enroll_wrong_device: "设备公钥与本次入网申请不一致，请重新申请",
    enroll_rejected: |reason| format!("controller 拒绝了注册请求：{reason}"),
    enroll_try_later: |reason| format!("controller 暂时无法确认注册结果，请稍后重试：{reason}"),
    enroll_unexpected: |kind| format!("收到 controller 的意外响应：{kind}"),
    enroll_closed: "controller 未响应即关闭了连接",
    connect: CONNECT_ZH,
    probe_close: "关闭连接",
    probe_refused: "controller 拒绝了握手",
    bad_peer: |peer| format!("{peer:?} 不是有效的节点名称或虚拟 IP"),
    bad_account: |text| format!("{text:?} 不是有效的账户：请填写账户名，或者 \"group:组名\""),
    rpc: Rpc {
        hello_first: "连接后的第一条消息必须是 hello",
        hello_again: "已经握过手了",
        identity: "节点无法确认连接方的身份",
        unauthorized: |who| {
            format!(
                "账户 {who} 没有获准使用节点的本机接口。管理员可以执行 i3t local allow <账户> 授权（加上 --operator 才能加入网络、修改设置）；或者用 sudo（管理员）执行"
            )
        },
        api_mismatch: |client, core| format!("接口版本不兼容：客户端是第 {client} 版，节点是第 {core} 版。请把两者更新到同一版本"),
        busy: "连接数已到上限，请稍后再试",
        bad_frame: "这一帧不是带 type 字段的 JSON 对象",
        bad_request: |detail| format!("请求有误：{detail}"),
        id_in_use: |id| format!("id {id} 还有一个请求没有结束"),
        unknown_message: |kind| format!("不认识的消息类型 {kind:?}"),
        unknown_method: |name| format!("不认识的方法 {name:?}"),
        unknown_topic: |name| format!("不认识的订阅主题 {name:?}"),
        forbidden: |name| format!("这个账户的角色不能使用 {name:?}"),
        ping_count: |most| format!("count 必须在 1 至 {most} 之间"),
        interval: |low, high| format!("interval_ms 必须在 {low} 至 {high} 之间"),
        too_many_subscriptions: |most| format!("一条连接最多 {most} 个订阅"),
        internal: |detail| format!("节点内部错误：{detail}"),
        wrong_state: |method, state| match method {
            "" => format!("节点现在处于 {state} 阶段，做不了这件事"),
            method => format!("节点现在处于 {state} 阶段，用不了 {method}"),
        },
        already_joined: "这个节点已经加入了网络。要换一个网络，先执行 i3t leave",
        exit_locked: |action| match action {
            Locked::Join => {
                "公司模式的直出阻断还开着（或者还在清理），连不上 controller。先执行 i3t set exit-node off 恢复本地直连，再加入网络"
            }
            Locked::Leave => {
                "公司模式的直出阻断还开着（或者还在清理），离开网络之后就解不开了。要换网络，先执行 i3t set exit-node off 恢复本地直连"
            }
            Locked::NetworkOff => {
                "公司模式的直出阻断还开着（或者还在清理），解除它要用虚拟网卡的权限。先执行 i3t set exit-node off，成功之后再关虚拟网卡"
            }
            Locked::FirewallOff => {
                "公司模式的直出阻断还开着（或者还在清理），解除它要用防火墙管理。先执行 i3t set exit-node off，成功之后再关防火墙管理"
            }
            Locked::Uninstall => {
                "公司模式的直出阻断还开着（或者还在清理），解除它要用这个服务。先执行 i3t set exit-node off，成功之后再卸载"
            }
        },
        exit_control_unjoined: "这台机器还没有加入网络。让 controller 选出口的许可只对一个网络算数：先加入，再执行 i3t set exit-control on",
        fixed_netmap: "这个节点用的是文件里的 netmap（i3t run --static），没有 controller，谈不上加入和离开",
        no_changes: "没有要改的设置",
        listed_role: "[local] 里只能列出 reader 和 operator",
        unresolved: |account| format!("这台机器上找不到账户或组 {account}，没有写进配置文件"),
        log_level: |level| format!("不认识的日志级别 {level:?}：可以是 error、warn、info、debug、trace"),
    },
};

/// 中文的连接说明。长连接的日志一直用这一份。
pub(crate) const CONNECT_ZH: Connect = Connect {
    tls_config: "准备 TLS 配置",
    server_name: "构造 TLS 服务器名",
    tcp: |address| format!("连接 controller {address}"),
    nodelay: "设置 TCP_NODELAY",
    handshake: "与 controller 的 TLS 握手",
    timeout: |address| format!("连接 controller {address} 超时"),
};

static EN: Texts = Texts {
    template: TEMPLATE_EN,
    read_config: |path| format!("Reading the configuration file {}", path.display()),
    config_error: |path| format!("Error in the configuration file {}", path.display()),
    write_config: |path| format!("Writing the configuration file {}", path.display()),
    create_config: |path| format!("Creating the configuration file {}", path.display()),
    port_zero: "port can't be 0: other nodes find this one at a fixed port",
    proxy_not_loopback: |name, addr| {
        format!(
            "{name} = \"{addr}\" isn't a loopback address: the local mesh entries take 127.0.0.1 or [::1]. \
             Proxies for other machines, leaving through an exit, are set up under Proxies in the WebUI."
        )
    },
    metrics_not_loopback: |addr| {
        format!("metrics.listen = \"{addr}\" isn't a loopback address: the metrics endpoint has no authentication.")
    },
    same_proxy_address: |addr| format!("proxy.socks5 and proxy.http can't share the address {addr}"),
    unknown_setting: |other| {
        format!(
            "No setting {other}: possible values: can-exit, can-relay, relay-address, throughput-tests, profile, network, exit-node, exit-mode, exit-allow-lan, exit-dns, exit-control, firewall, mtu, offload, lane-pool"
        )
    },
    not_a_switch: |other| format!("\"{other}\" isn't a switch value: write on or off"),
    unknown_profile: |other| format!("No profile \"{other}\": possible values: low-footprint, balanced, high-throughput"),
    bad_relay_address: |text| {
        format!("\"{text}\" can't be a relay address: write an address:port other nodes can reach, e.g. \"203.0.113.9:40330\", or \"off\"")
    },
    bad_mtu: |text| format!("The virtual adapter's MTU can't be \"{text}\": write a number of bytes from 576 to 1500 (default 1280)"),
    bad_lane_pool: |text| format!("The ice3proxy pool can't be \"{text}\": write a whole number from 0 to 64 (default 4)"),
    performance_range: |key, low, high| format!("performance.{key} must be between {low} and {high}"),
    not_an_address: |text| format!("\"{text}\" isn't an address: write \"127.0.0.1:1080\" (address:port) or \"off\""),
    create_state_dir: |path| format!("Creating the state directory {}", path.display()),
    restrict_state_dir: |path| format!("Restricting the state directory {}", path.display()),
    #[cfg(windows)]
    untrusted_owner: |sid| {
        format!(
            "it is owned by {sid}, not by SYSTEM, Administrators or the current user, so another user may have created it: check it, delete it and run again"
        )
    },
    #[cfg(windows)]
    untrusted_writer: |sid| {
        format!(
            "{sid} may write to it or change its permissions, so what is inside may have been altered: check it, take that account's access away or delete it, and run again"
        )
    },
    #[cfg(windows)]
    no_dacl: "it has no access control list, so every user may write to it and what is inside may have been altered: check it, give it permissions or delete it, and run again",
    parse_key: |path| format!("Private key file {} unreadable", path.display()),
    read_key: |path| format!("Reading the private key file {}", path.display()),
    generate_key: "Generating the node key",
    find_program: "Can't find the running program file",
    not_a_token: "Not an enrollment token: tokens start with i3t- and come from \"Add node\" in the WebUI",
    not_joined: "Not joined to a network yet",
    enroll_timeout: "The controller didn't answer the enrollment in time",
    enroll_pending: "Enrollment is unconfirmed. Core will check with the original controller automatically. Do not start another request",
    enroll_wrong_device: "The device key has changed. Start a new enrollment request",
    enroll_rejected: |reason| format!("The controller rejected the enrollment: {reason}"),
    enroll_try_later: |reason| format!("The controller can't confirm enrollment right now. Try again later. {reason}"),
    enroll_unexpected: |kind| format!("Unexpected answer from the controller: {kind}"),
    enroll_closed: "The controller closed the connection without answering",
    connect: Connect {
        tls_config: "Preparing TLS",
        server_name: "Preparing the TLS server name",
        tcp: |address| format!("Connecting to the controller at {address}"),
        nodelay: "Setting TCP_NODELAY",
        handshake: "TLS handshake with the controller",
        timeout: |address| format!("Connecting to the controller at {address} timed out"),
    },
    probe_close: "Closing the connection",
    probe_refused: "The controller refused the handshake",
    bad_peer: |peer| format!("{peer:?} isn't a node name or virtual IP"),
    bad_account: |text| format!("{text:?} isn't an account: write an account name, or \"group:<name>\""),
    rpc: Rpc {
        hello_first: "The first message must be hello",
        hello_again: "Already said hello",
        identity: "The node can't tell who is connecting",
        unauthorized: |who| {
            format!(
                "The account {who} may not use the node's local interface. An admin can allow it with i3t local allow <account> \
                 (add --operator to let it join networks and change settings); or run this with sudo (as administrator)"
            )
        },
        api_mismatch: |client, core| {
            format!(
                "Incompatible interface versions: the client speaks version {client}, the node version {core}. Update both to the same release"
            )
        },
        busy: "Too many connections; try again later",
        bad_frame: "This frame isn't a JSON object with a type field",
        bad_request: |detail| format!("Bad request: {detail}"),
        id_in_use: |id| format!("A request with id {id} hasn't finished yet"),
        unknown_message: |kind| format!("Unknown message type {kind:?}"),
        unknown_method: |name| format!("Unknown method {name:?}"),
        unknown_topic: |name| format!("Unknown topic {name:?}"),
        forbidden: |name| format!("This account's role may not use {name:?}"),
        ping_count: |most| format!("count must be between 1 and {most}"),
        interval: |low, high| format!("interval_ms must be between {low} and {high}"),
        too_many_subscriptions: |most| format!("At most {most} subscriptions per connection"),
        internal: |detail| format!("The node failed: {detail}"),
        wrong_state: |method, state| match method {
            "" => format!("The node is {state} and can't do this now"),
            method => format!("The node is {state}: {method} can't be used now"),
        },
        already_joined: "This node has joined a network already. To join another one, run i3t leave first",
        exit_locked: |action| match action {
            Locked::Join => {
                "Company mode still blocks direct traffic (or is still removing the block), so the controller cannot be reached. Run i3t set exit-node off first, then join"
            }
            Locked::Leave => {
                "Company mode still blocks direct traffic (or is still removing the block), and leaving the network would not lift it. To switch networks, run i3t set exit-node off first"
            }
            Locked::NetworkOff => {
                "Company mode still blocks direct traffic (or is still removing the block), and lifting it needs the virtual adapter's privileges. Run i3t set exit-node off successfully first"
            }
            Locked::FirewallOff => {
                "Company mode still blocks direct traffic (or is still removing the block), and lifting it needs firewall management. Run i3t set exit-node off successfully first"
            }
            Locked::Uninstall => {
                "Company mode still blocks direct traffic (or is still removing the block), and lifting it needs this service. Run i3t set exit-node off successfully first"
            }
        },
        exit_control_unjoined: "This machine has not joined a network. Letting the controller choose the exit counts for one network only: join it first, then run i3t set exit-control on",
        fixed_netmap: "This node takes its netmap from a file (i3t run --static): there is no controller to join or leave",
        no_changes: "No setting to change",
        listed_role: "Only reader and operator can be listed in [local]",
        unresolved: |account| format!("No account or group {account} on this machine; nothing was written"),
        log_level: |level| format!("Unknown log level {level:?}: use error, warn, info, debug or trace"),
    },
};

const TEMPLATE_ZH: &str = r#"# ice3tier 节点配置文件。修改后重启 i3t 生效，`i3t set …` 也会修改此文件。

# 节点的 UDP 端口。启用为中继的节点同时在相同端口号监听 TCP。
port = 20330

# 本机声明可承担的角色。声明本身不启用任何角色，需由管理员在 WebUI 中启用；未声明的角色无法启用。
[declare]
# 出口：其他节点的流量经本机网络出站。
exit = false
# 中继：为其他节点转发流量。能够访问该端口的节点即可使用本节点作为中继。
relay = false
# 中继的额外外部地址：仅在机房或路由器将另一 IP 的端口映射到本机时需要填写，例如：
# relay_address = "203.0.113.9:40330"
# 也可执行 i3t set relay-address 203.0.113.9:40330。其余地址由 controller 自动发现。

# 本机组网入口：供本机程序访问组网内节点（仅通往节点，不经出口，无认证）。默认关闭：
# 启用虚拟网卡时可直接访问虚拟 IP，仅在无法安装虚拟网卡的机器上需要使用。如需开启请填写回环地址，例如 socks5 = "127.0.0.1:1080"。
# 本机入口的流仅经共用连接传输，不使用 ice3proxy。经出口出站的代理（及其 ice3proxy 选项）请在 WebUI 的代理中配置。
[proxy]
socks5 = "off"
http = "off"

# 本机指标接口（Prometheus）：http://<地址>/metrics。仅允许绑定回环地址，不需要时填写 "off"。
[metrics]
listen = "127.0.0.1:20333"

# 管理员发起的主动测试。
[tests]
# 接受吞吐测试：单方向上限为 5 秒或 20 MB。按流量计费的机器可设为 false（i3t set throughput-tests off）。
throughput = true

# 性能档位：low-footprint（单核、数百 MB 内存机器）、balanced、high-throughput（多对端、大流量场景）。
# 若 controller 为本节点指定了档位，则以 controller 配置为准。i3t set profile <档位> 会修改此行。
[performance]
profile = "balanced"
# 下列参数未填写时使用档位默认值；填写后将覆盖档位配置（无论档位由本机还是 controller 指定）。
# threads = 2               # 工作线程数。仅单对端活跃或纯中继节点设为 1 性能最佳；修改后需重启
# stream_buffer_kb = 16     # 每条流单方向的传输缓冲大小
# stream_window_kb = 2048   # 每条流的接收窗口大小，最大 2048
# connection_window_mb = 64 # 单条连接收发方向各自允许积压的数据上限
# idle_close_secs = 300     # 无活跃流后关闭空闲连接的等待时长，0 表示不自动关闭
# return_memory = false     # 每分钟将空闲堆内存归还操作系统

# 虚拟网卡：本机程序可直接通过虚拟 IP 或 <名称>.<网络域名> 访问其他节点，如同局域网。节点停止时自动清理。
# 需要 root 权限（Linux 下具备 CAP_NET_ADMIN 即可）；Windows 下需以管理员身份运行且程序同目录需有 wintun.dll。初始化失败时代理和端口转发仍可用。
# 执行 i3t set network off 可关闭，执行 i3t network status 可查看已安装状态。
[network]
enabled = true
# Linux、macOS 和 Windows 客户端出差办公。授权后可执行 i3t set exit-node 2，改成 off 才恢复本地出口。节点停止后仍阻断直出。
# exit_node = 2
# exit_dns = "1.1.1.1"  # 换成公司允许的公网 IPv4 解析器
# 允许网络的管理员在 controller 上替这台设备选出口。默认不允许：选出口的人能决定这台设备的全部流量走哪里。
# i3t set exit-control on 打开；在本机执行 i3t set exit-node 或 exit-mode 就收回，换网络时也收回。
# exit_control = true
# 防火墙：放行经虚拟网卡入站的流量，丢弃经其他网卡入站但源地址属于虚拟地址段的流量（Linux），放行虚拟地址段（Windows）。
# 设为 false（i3t set firewall off）时程序不修改任何防火墙规则，虚拟网卡流量由本机防火墙自行管理。
firewall = true
# 虚拟网卡 MTU（字节，576 至 1500；i3t set mtu 1280）。设为 1280 表示跟随网络默认值（由管理员在 controller 上配置）；
# 设为其他值时仅对本机虚拟网卡生效，其他节点配置不同也可互通。
# 通常无需修改：大于 1280 可能导致数据包分片并降低性能；仅在底层链路 MTU 极小时调小。
mtu = 1280
# Linux：启用虚拟网卡与内核之间的分片卸载（GSO/GRO），高吞吐场景可降低 CPU 占用；内核不支持时自动回退。
# 通常无需修改：若经虚拟网卡传输出现卡顿或数据异常，可设为 false（i3t set offload off）排查。
# 若管理员在 controller 上关闭了网络级分片卸载，此处开启也不会生效。
offload = true

# ice3proxy：管理员给代理选了 ice3proxy 时，代理的每条流走一条只属于它的 TCP 连接。
[lane]
# 和每个对端之间平时至少备着几条空闲的连接（0 至 64；i3t set lane-pool 4）。新流来得快时实际备的会自动增加，最多 64。
# 备得多，突发的新流不用等建连；每条都占一条 TCP 连接。0 表示不预先备，有流时再建。
pool = 4

[log]
# 日志级别：error、warn、info、debug、trace。
level = "info"

# 本机接口：哪些账户不提权就能查看节点状态（i3t status、i3t routes、i3t ping、桌面程序）。
# root 与运行节点的账户（Windows 上还有 SYSTEM 和以管理员身份运行的程序）总是可以，不用列。
# 每一项写账户名，或者 "group:组名"（该组的成员）；Windows 上也可以写 SID。手改之后执行 i3t restart 生效。
# 用 i3t local allow <账户>、i3t local deny <账户>、i3t local list 修改和查看，改了马上生效。
[local]
# 能查看状态。
readers = []
# 能查看状态，还能修改设置、加入和离开网络、停下和重启节点。
operators = []
"#;

const TEMPLATE_EN: &str = r#"# ice3tier node configuration. Restart i3t after editing. `i3t set …` edits this file too.

# The node's UDP port. A node enabled as a relay also listens on TCP at the same port number.
port = 20330

# What this machine declares it can do. Declaring enables nothing: an admin enables it in the WebUI,
# and only declared roles can be enabled.
[declare]
# Exit: other nodes' traffic leaves through this machine's network.
exit = false
# Relay: forward for other nodes. A relay serves whoever can reach its port.
relay = false
# Another address of the relay. Only needed when a provider or router maps a port on another IP to this machine, e.g.:
# relay_address = "203.0.113.9:40330"
# Or run: i3t set relay-address 203.0.113.9:40330. The controller finds the other addresses itself.

# Local mesh entries: programs on this machine reach the nodes of the network through them (nodes only, no exit,
# no authentication). Off by default: with the virtual network programs connect to virtual IPs directly, so only
# machines that cannot have the adapter need one. To turn one on write a loopback address,
# e.g. socks5 = "127.0.0.1:1080". They always use the shared connection, never ice3proxy. Proxies that leave
# through an exit (and their ice3proxy option) are set up under Proxies in the WebUI.
[proxy]
socks5 = "off"
http = "off"

# Local metrics endpoint (Prometheus): http://<address>/metrics. Loopback only. "off" turns it off.
[metrics]
listen = "127.0.0.1:20333"

# Active tests started by the admin.
[tests]
# Accept throughput tests: up to 5 s or 20 MB each way. Metered machines can set false (i3t set throughput-tests off).
throughput = true

# Performance profile: low-footprint (one core, a few hundred MB of memory), balanced, high-throughput (many peers, heavy traffic).
# A profile chosen for this node on the controller applies instead. i3t set profile <profile> edits this line.
[performance]
profile = "balanced"
# Each item below defaults to the profile's value; set here, it overrides the profile, whoever chose it.
# threads = 2               # Worker threads. 1 is fastest with one busy peer or on a pure relay. Needs a restart
# stream_buffer_kb = 16     # Copy buffer per stream and direction
# stream_window_kb = 2048   # Receive window per stream, at most 2048
# connection_window_mb = 64 # Most data one connection holds, each way
# idle_close_secs = 300     # Close a connection this long after its last stream; 0 never
# return_memory = false     # Give unused memory back to the system every minute

# Virtual network adapter: programs here reach other nodes by virtual IP or <name>.<network domain>, like a LAN.
# Removed when the node stops. Needs root (CAP_NET_ADMIN on Linux); on Windows run as administrator with wintun.dll next to
# the program. Proxies and port forwards work without it. i3t set network off turns it off; i3t network status lists what is installed.
[network]
enabled = true
# Company exit on Linux, macOS and Windows. Use i3t set exit-node 2 when authorized. Direct traffic stays blocked until exit-node off.
# exit_node = 2
# exit_dns = "1.1.1.1"  # Replace with an approved public IPv4 resolver
# Let the network's admin choose this device's exit on the controller. Off by default: whoever chooses the exit decides where all
# of this device's traffic goes. i3t set exit-control on allows it; i3t set exit-node or exit-mode on this device takes it back,
# and so does changing networks.
# exit_control = true
# Firewall: accept what arrives on the adapter and drop packets claiming the virtual range from other interfaces (Linux),
# accept the virtual range (Windows). false (i3t set firewall off) makes the program touch no rules at all.
firewall = true
# The adapter's MTU (bytes, 576 to 1500; i3t set mtu 1280). 1280 follows the network's default (set by the admin on
# the controller); any other value is used as written, for this machine's adapter only: other nodes may differ.
# Rarely worth changing: above 1280 most packets go as two pieces and get slower; go lower only on lines with very small packets.
mtu = 1280
# Linux: the adapter and the kernel exchange large blocks instead of single packets, which saves CPU under load; the
# program falls back by itself where the kernel refuses. Rarely worth changing: write false (i3t set offload off) to see
# whether it is the cause when transfers over the adapter stall or arrive damaged. Where the admin turned this off for
# the network on the controller, it stays off whatever is written here.
offload = true

# ice3proxy: when the admin picks ice3proxy for a proxy, each of its streams gets a TCP connection of its own.
[lane]
# Idle connections kept ready to each peer at least (0 to 64; i3t set lane-pool 4). When new streams come fast, more are
# kept by themselves, up to 64. More means a burst of new streams waits less; each one is a TCP connection. 0 keeps none
# ready and connects when a stream needs one.
pool = 4

[log]
# Log level: error, warn, info, debug, trace.
level = "info"

# Local interface: accounts that see the node's status without admin rights (i3t status, i3t routes, i3t ping, the desktop app).
# root and the account that runs the node (on Windows also SYSTEM and programs run as administrator) always can; don't list them.
# Write an account name, or "group:<name>" for the members of a group; on Windows a SID works too. Run i3t restart after editing by hand.
# i3t local allow <account>, i3t local deny <account> and i3t local list edit and show this; their changes apply at once.
[local]
# See the status.
readers = []
# See the status, change settings, join and leave the network, stop and restart the node.
operators = []
"#;

#[cfg(test)]
mod tests {
    use i3t_lang::cli::has_chinese;

    use super::*;
    use crate::config::Config;

    #[test]
    fn the_configuration_template_reads_the_same_in_both_languages() {
        for lang in Lang::ALL {
            assert_eq!(Config::parse(texts_in(lang).template).unwrap(), Config::default(), "{lang:?} 的模板里的值就是默认值");
        }
        assert!(!has_chinese(EN.template), "英文的模板里有中文");
        assert!(has_chinese(ZH.template));
        // 两份模板的配置项一行一行对得上，只有注释不同。
        fn settings(template: &str) -> Vec<&str> {
            template.lines().filter(|line| !line.starts_with('#') && !line.is_empty()).collect()
        }
        assert_eq!(settings(ZH.template), settings(EN.template));
    }

    #[test]
    fn english_messages_have_no_chinese() {
        let path = Path::new("/var/lib/i3t/config.toml");
        let english = [
            (EN.read_config)(path),
            (EN.config_error)(path),
            (EN.proxy_not_loopback)("proxy.http", "0.0.0.0:1081"),
            (EN.metrics_not_loopback)("0.0.0.0:1"),
            (EN.unknown_setting)("x"),
            (EN.bad_mtu)("x"),
            (EN.enroll_rejected)("x"),
            (EN.connect.tcp)("ctl:1"),
            EN.not_a_token.to_owned(),
            EN.port_zero.to_owned(),
        ];
        for text in english {
            assert!(!has_chinese(&text), "{text}");
        }
    }
}
