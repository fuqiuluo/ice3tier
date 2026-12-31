//! `i3t` 的文字目录：帮助、状态、提示、报错，两种语言各一份。少写一项、参数不对都编译不过。
//! 程序 `i3t` 里不经本机 RPC 的那几个命令（`run`、`service`、`tune`、`network cleanup`）的文字也在这里：一份目录，一处翻译。
//! 控制面的代码（更新的进度、换路的原因）的写法在 `i3t_lang::codes`，和 `i3tctl` 共用；配置文件的模板在 `i3t-agent` 里。

use i3t_lang::Lang;

#[derive(Debug)]
pub struct Texts {
    pub help: Help,
    pub values: Values,
    pub ui: Ui,
    pub core: Core,
    pub local: Local,
    pub login: Login,
    pub network: Net,
    #[cfg(target_os = "linux")]
    pub linux: Linux,
    pub service: Service,
}

pub fn texts() -> &'static Texts {
    texts_in(i3t_lang::current())
}

pub const fn texts_in(lang: Lang) -> &'static Texts {
    match lang {
        Lang::ZhCn => &ZH,
        Lang::English => &EN,
    }
}

#[derive(Debug)]
pub struct Help {
    pub about: &'static str,
    pub state_dir: &'static str,
    pub join: &'static str,
    pub can_exit: &'static str,
    pub can_relay: &'static str,
    pub login: &'static str,
    pub login_controller: &'static str,
    pub login_no_browser: &'static str,
    pub run: &'static str,
    pub run_static: &'static str,
    pub run_join_token_file: &'static str,
    pub set: &'static str,
    pub status: &'static str,
    pub routes: &'static str,
    pub ping: &'static str,
    pub ping_node: &'static str,
    pub ping_count: &'static str,
    pub key: &'static str,
    pub restart: &'static str,
    pub down: &'static str,
    pub up: &'static str,
    pub leave: &'static str,
    pub tune: &'static str,
    pub tune_apply: &'static str,
    pub network: &'static str,
    pub network_status: &'static str,
    pub network_cleanup: &'static str,
    pub hosts: &'static str,
    pub hosts_apply: &'static str,
    pub hosts_remove: &'static str,
    pub self_check: &'static str,
    pub local: &'static str,
    pub local_allow: &'static str,
    pub local_account: &'static str,
    pub local_operator: &'static str,
    pub local_deny: &'static str,
    pub local_list: &'static str,
    pub service: &'static str,
    pub service_install: &'static str,
    pub service_operator: &'static str,
    pub service_reader: &'static str,
    pub service_no_vnet: &'static str,
    pub service_no_polkit: &'static str,
    pub service_join_token_file: &'static str,
    pub service_uninstall: &'static str,
    pub service_purge: &'static str,
    pub service_start: &'static str,
    pub service_stop: &'static str,
    pub service_status: &'static str,
    pub service_logs: &'static str,
    pub service_follow: &'static str,
    pub service_lines: &'static str,
}

#[derive(Debug)]
pub struct Values {
    pub dir: &'static str,
    pub file: &'static str,
    pub node: &'static str,
    pub count: &'static str,
    pub account: &'static str,
    pub lines: &'static str,
    pub url: &'static str,
}

/// 和节点程序（Core）说话：连不上它的原因、它在哪个阶段、各个操作做完之后说的话。
#[derive(Debug)]
pub struct Core {
    /// 系统服务没有安装：安装它的命令。
    pub not_installed: fn(&str) -> String,
    /// 系统服务装了，停着：启动它的命令。
    pub service_stopped: fn(&str) -> String,
    /// 系统服务在运行，端点却不在：端点、看服务日志的命令。
    pub no_endpoint: fn(&str, &str) -> String,
    /// 没有找到正在运行的节点程序：端点。
    pub not_found: fn(&str) -> String,
    /// 端点的路径太长，节点程序开不出来：路径。
    pub endpoint_too_long: fn(&str) -> String,
    /// 连不上端点（不是因为没有人在听）：端点、系统说的原因。
    pub unreachable: fn(&str, &str) -> String,
    /// 对面不是节点程序：端点、它属于谁。
    pub impostor: fn(&str, &str) -> String,
    pub refused: fn(&str) -> String,
    pub core_newer: fn(u32) -> String,
    pub core_older: fn(u32) -> String,
    /// 节点程序自己出了错：代码、说明。
    pub failed: fn(&str, &str) -> String,
    pub stopping: &'static str,
    pub closed: &'static str,
    pub timeout: &'static str,
    pub unreadable: &'static str,
    /// 问到的是老的节点程序（只有状态接口）：它做不了这件事。
    pub old_node: &'static str,
    /// 老的状态接口答了话、版本却是有本机 RPC 的：本机接口没有开出来。参数是版本、本机接口、看服务日志的命令。
    pub no_interface: fn(&str, &str, &str) -> String,
    /// 经老的状态接口问到的结果前面说一句。
    pub via_old_interface: &'static str,

    pub starting: &'static str,
    pub down: &'static str,
    pub revoked: &'static str,
    pub rejected: &'static str,
    pub joining: &'static str,
    /// 配置有误：文件在哪里、哪里不对。
    pub config_error: fn(&str, &str) -> String,
    /// 没起来，过一会儿再试：原因、还有几秒（算不出来时没有）。
    pub backoff: fn(&str, Option<u64>) -> String,
    pub restarting: &'static str,
    pub unknown_state: &'static str,

    /// `i3t set` 之后：节点重启了。
    pub set_restarted: &'static str,
    /// `i3t set` 之后：节点没有在运行，下次启动时生效。
    pub set_later: &'static str,
    pub restarted: &'static str,
    pub went_down: &'static str,
    pub is_up: &'static str,
    pub left: &'static str,
    /// 加入之后：节点正在启动。
    pub joined_starting: &'static str,
    /// 节点名、虚拟 IP 里不会有的字符。
    pub bad_peer: fn(&str) -> String,
}

/// `i3t local`：哪些账户能用节点的本机接口。
#[derive(Debug)]
pub struct Local {
    /// 允许了：账户、角色。
    pub allowed: fn(&str, &str) -> String,
    pub denied: fn(&str) -> String,
    pub not_listed: fn(&str) -> String,
    /// 不用列、总是能用的账户。
    pub always: &'static str,
    pub empty: &'static str,
    pub header: [&'static str; 3],
    /// 列出的一项现在解析不了。
    pub unresolvable: &'static str,
    pub endpoint: &'static str,
}

/// `i3t login`：经浏览器授权加入网络。
#[derive(Debug)]
pub struct Login {
    /// 下面几行的名字：入网地址、设备、公钥指纹。
    pub controller: &'static str,
    pub device: &'static str,
    pub fingerprint: &'static str,
    /// 打开下面的网址、核对短码：短码。
    pub open: fn(&str) -> String,
    /// 在别的设备上完成：不带短码的网址、短码。
    pub elsewhere: fn(&str, &str) -> String,
    /// 打不开浏览器：原因。
    pub browser_failed: fn(&str) -> String,
    /// 在等授权：申请还有几分钟有效。
    pub waiting: fn(u64) -> String,
    /// 批准了，正在加入：网络。
    pub approved: fn(&str) -> String,
    pub denied: &'static str,
    pub expired: &'static str,
    /// controller 那边取消了申请。
    pub cancelled: &'static str,
    pub cancel_unconfirmed: &'static str,
    pub wait_timeout: &'static str,
    pub registration_finished: &'static str,
    pub join_unconfirmed: &'static str,
    pub key_changed: &'static str,
    /// 已经加入了网络：网络。
    pub already_joined: fn(&str) -> String,
    pub needs_operator: &'static str,
    pub bad_key: &'static str,
    /// 入网地址写得不对。
    pub address: fn(i3t_login::AddressError) -> String,
    /// 连不上：入网地址、原因。
    pub unreachable: fn(&str, &str) -> String,
    /// 证书不受信任：入网地址、原因。
    pub certificate: fn(&str, &str) -> String,
    /// 对面没有开浏览器登录：入网地址。
    pub not_enabled: fn(&str) -> String,
    /// controller 拒绝了：它说的原因。
    pub refused: fn(&str) -> String,
    pub too_many: &'static str,
    /// controller 的回答读不懂：原因。
    pub bad_answer: fn(&str) -> String,
}

#[derive(Debug)]
pub struct Ui {
    pub none: &'static str,
    pub unknown: &'static str,
    /// 一句话的句号：`。`、`.`。
    pub period: &'static str,
    pub bad_version: &'static str,
    pub lock_core: &'static str,
    pub core_running: &'static str,
    pub read_token: &'static str,
    pub joined: fn(&str) -> String,
    pub node: &'static str,
    pub fqdn: &'static str,
    pub virtual_ip: &'static str,
    pub config_file: &'static str,
    pub public_key: &'static str,
    pub start_runtime: &'static str,
    pub setting_set: fn(&str, &str) -> String,
    pub declare_hint: &'static str,
    /// `i3t set exit-control on` 之后说的话。
    pub exit_control_hint: &'static str,
    /// 在本机选了出口，controller 选出口的许可跟着收回了。
    pub exit_control_off: &'static str,
    /// `can-forward` 照收、不起作用时说的话。
    pub forward_by_admin: &'static str,
    /// 执行 `i3t set profile` 后的提示：controller 已为该节点指定其他性能档位，本地配置项当前不会生效。
    pub profile_chosen: fn(&str) -> String,
    /// `i3t ping` 的结果：发了几个、回来几个、最短、平均、最长（毫秒，已经写好）。
    pub ping_summary: fn(u32, u32, &str, &str, &str) -> String,
    pub ping_all_lost: fn(u32) -> String,
    /// 开始和结束时的路不一样：开始时的、结束时的。
    pub ping_route_changed: fn(&str, &str) -> String,
    pub ping_unknown_node: fn(&str) -> String,
    pub ping_myself: &'static str,
    pub ping_not_allowed: fn(&str) -> String,
    pub ping_refused: fn(&str) -> String,
    pub ping_unreachable: fn(&str) -> String,
    /// 连接没有及时建起来：慢的路上建连接要几秒，不一定是它不在线。
    pub ping_connect_timeout: fn(&str) -> String,
    pub ping_unsupported: fn(&str) -> String,
    pub ping_busy: &'static str,
    pub ping_unknown: fn(&str) -> String,
    pub self_check_passed: fn(&str) -> String,
    pub wrong_version: fn(&str, &str) -> String,
    pub state_unreadable: fn(&str) -> String,
    pub handshake_failed: fn(&str) -> String,
    pub handshake_timeout: fn(u64) -> String,
    // `i3t tune` 只在 Linux 上做事，这句话只有别的系统上的程序用得到。
    pub tune_linux_only: &'static str,
    /// 问不到节点的端口，按默认的端口检查。
    pub tune_default_port: fn(u16) -> String,
    pub bad_log_env: fn(&str, &str, &str) -> String,
    // 只有 Windows 的服务把日志写进文件，这句话只有那里用得到。参数是环境变量的值和默认的上限（MiB）。
    pub bad_log_size_env: fn(&str, u64) -> String,
    pub no_state_dir: &'static str,

    pub state_dir: &'static str,
    pub port: &'static str,
    pub declared: &'static str,
    pub exit: &'static str,
    pub relay: &'static str,
    pub relay_address: &'static str,
    /// 改过的 ice3proxy 预备连接数（`i3t set lane-pool`）。
    pub lane_pool: &'static str,
    pub not_joined: &'static str,
    pub network: &'static str,
    pub netmap: fn(u64, usize, usize) -> String,
    pub running: fn(&str, &str) -> String,
    pub link_static: &'static str,
    pub link_online: &'static str,
    pub link_offline: &'static str,
    pub link_revoked: &'static str,
    pub link_rejected: &'static str,
    pub netmap_version: fn(u64) -> String,
    pub flows: &'static str,
    pub endpoints: &'static str,
    pub nat: &'static str,
    pub mapping_varies: &'static str,
    pub attached: &'static str,
    pub relay_counts: fn(u64, u64, &str, u64) -> String,
    pub update: &'static str,
    pub state: &'static str,
    pub draining: &'static str,
    pub quota: &'static str,
    pub listeners: &'static str,
    pub listeners_header: [&'static str; 5],
    pub listening: &'static str,
    pub listening_on: fn(&str) -> String,
    pub on_virtual_ip: &'static str,
    pub not_bound: &'static str,
    pub lanes: &'static str,
    pub lanes_header: [&'static str; 9],
    pub dial: &'static str,
    pub accept: &'static str,
    pub up: &'static str,
    pub down: &'static str,
    pub handshake_failures: fn(u64, u64, u64, u64, u64, u64) -> String,
    pub routes: &'static str,
    pub routes_header: [&'static str; 6],
    pub routes_origin: &'static str,
    pub routes_trace_as: &'static str,
    pub trace_reached: fn(&str) -> String,
    pub trace_incomplete: fn(&str) -> String,
    pub trace_unreached: fn(&str) -> String,
    pub routes_local_bgp: &'static str,
    pub no_peers: &'static str,
    pub update_record_unreadable: &'static str,
    pub profile: &'static str,
    /// 在用的档位和工作线程数。
    pub profile_running: fn(&str, u32) -> String,
    pub restart_pending: &'static str,
    pub cannot_self_update: &'static str,

    /// 虚拟网卡那一行的名字。
    pub vnet: &'static str,
    /// 虚拟网卡收发了多少包和字节：发出的包，收进的包，流量，丢掉的包。
    pub vnet_traffic: fn(u64, u64, &str, u64) -> String,
}

/// `i3t network status`、`i3t hosts`，和 `i3t set network|firewall off` 之后说的话。
#[derive(Debug)]
pub struct Net {
    pub device: &'static str,
    pub guard_rule: &'static str,
    /// 一条 raw 表 PREROUTING 链里的防冒充规则：第几条，规则管的是什么（`! -i i3t0 -s 10.66.0.0/16`）。
    pub guard_at: fn(usize, &str) -> String,
    /// 没有 nft，raw 表里也没有防冒充的规则。
    pub guard_none: &'static str,
    pub accept_rule: &'static str,
    /// 一条 INPUT 规则：网卡，第几条。
    pub accept_at: fn(&str, usize) -> String,
    /// 内核里没有 iptables 的 INPUT 链（`filter` 表），不加放行的那条。
    pub accept_not_needed: &'static str,
    pub legacy: &'static str,
    pub unreadable: fn(&str) -> String,
    pub nothing_installed: &'static str,
    pub leftover: &'static str,
    pub leftover_removed: fn(usize) -> String,
    pub leftover_remove_failed: &'static str,
    pub cleanup_nothing: &'static str,
    pub cleanup_no_privilege: fn(&str) -> String,
    pub hosts_written: fn(usize, &str) -> String,
    /// 写 hosts 文件失败：文件，要用管理员权限再执行的命令。
    pub hosts_write_failed: fn(&str, &str) -> String,
    pub hosts_removed: fn(&str) -> String,
    pub hosts_no_block: fn(&str) -> String,
    /// 虚拟网卡没装着，hosts 文件里还有 `i3t hosts --apply` 写的名字。
    pub hosts_left: fn(&str) -> String,
}

/// `i3t service`：装卸、启停系统服务，看它的状态和日志；以及 `i3t run` 和系统服务之间的事。
#[derive(Debug)]
pub struct Service {
    /// 在终端里执行 `i3t run`，而这个节点是由系统服务运行的：启动服务的命令。
    pub run_is_service: fn(&str) -> String,
    /// 要 root（Unix）或者以管理员身份运行（Windows）。
    pub needs_admin: &'static str,
    /// `i3t run --service` 不是服务控制管理器启动的。
    pub not_started_by_system: &'static str,
    /// 这个系统上没有 `i3t service`。
    pub unsupported: &'static str,
    /// Linux 上没有 systemd。
    pub no_systemd: &'static str,
    /// 系统服务没有安装：安装它的命令。
    pub not_installed: fn(&str) -> String,
    /// 服务管理器的命令失败了：命令、它说的。
    pub manager_failed: fn(&str, &str) -> String,
    /// 读不了 `--join-token-file`：文件。
    pub token_unreadable: fn(&str) -> String,

    /// 安装的一步：做什么。
    pub placing: fn(&str) -> String,
    /// 装着的程序比这个新，留着它：位置、它的版本、这个程序的版本。
    pub kept_newer: fn(&str, &str, &str) -> String,
    /// 状态目录所在的文件系统不许执行程序：状态目录、程序放到的目录。
    pub noexec: fn(&str, &str) -> String,
    /// SELinux 开着，却没有给程序目录打标签的命令：目录。
    pub selinux_unlabeled: fn(&str) -> String,
    pub defining: fn(&str) -> String,
    pub polkit: fn(&str) -> String,
    /// systemd-resolved 在运行，却没有地方放 polkit 规则。
    pub no_polkit_dir: &'static str,
    pub creating_user: fn(&str) -> String,
    /// 没有 wintun.dll：Windows 上虚拟网卡用不了。
    pub no_wintun: fn(&str) -> String,
    pub starting: &'static str,
    pub restarting: &'static str,
    /// 服务一直没有回应：等了几秒、看日志的命令。
    pub no_answer: fn(u64, &str) -> String,
    /// 服务这么多秒还没有停下：秒数、看日志的命令。
    pub stop_timeout: fn(u64, &str) -> String,
    pub joining: &'static str,
    /// 加入过网络的节点用新的令牌加入，先离开。
    pub leaving_first: &'static str,
    /// 装好了，节点还没有加入网络。
    pub ready_unjoined: &'static str,
    pub ready_running: &'static str,
    /// 装好了，节点没在运行：它的阶段说明在下一行。
    pub ready_not_running: &'static str,
    /// firewalld 开着：网卡。
    pub firewalld: fn(&str) -> String,

    pub stopping: &'static str,
    /// 卸载了，状态目录留着：目录。
    pub removed: fn(&str) -> String,
    /// 公司出口的保护还没解除，不卸载。
    pub exit_locked: &'static str,
    /// 公司出口的保护还没解除，不按这个选项（`--no-vnet`、`--join-token-file`）安装：什么都没改。
    pub exit_locked_install: fn(&str) -> String,
    /// 停服务的命令返回了，服务却还在运行。
    pub not_stopped: &'static str,
    /// 卸载了，连状态目录：目录。
    pub purged: fn(&str) -> String,
    pub started: &'static str,
    pub stopped: &'static str,
    pub already_running: &'static str,
    pub already_stopped: &'static str,

    /// `i3t service status` 的各项。
    pub field_service: &'static str,
    pub field_state: &'static str,
    pub field_pid: &'static str,
    pub field_since: &'static str,
    pub field_last_exit: &'static str,
    pub field_restarts: &'static str,
    pub field_definition: &'static str,
    pub running: &'static str,
    pub stopped_state: &'static str,
    pub not_installed_state: &'static str,
    pub unknown_state: &'static str,
    pub exit_code: fn(i64) -> String,
    pub killed_by: fn(&str) -> String,

    /// 还没有日志文件：文件。
    pub no_log: fn(&str) -> String,
}

/// `i3t tune` 的终端文案。该命令仅支持 Linux，其他平台仅提示仅支持 Linux（[`Ui::tune_linux_only`]），
/// 因此这些文案仅在 Linux 下参与编译。
#[cfg(target_os = "linux")]
#[derive(Debug)]
pub struct Linux {
    pub tune_title: fn(&str) -> String,
    pub tune_header: [&'static str; 5],
    pub tune_fine: &'static str,
    pub tune_change: &'static str,
    pub tune_skipped: &'static str,
    pub tune_missing: &'static str,
    pub tune_rmem: &'static str,
    pub tune_wmem: &'static str,
    pub tune_slow_start: &'static str,
    pub tune_tw_reuse: &'static str,
    pub tune_mtu_probing: &'static str,
    pub tune_mtu_probe_floor: &'static str,
    pub tune_bbr: &'static str,
    pub tune_no_bbr: &'static str,
    pub tune_reserved: &'static str,
    pub tune_write_failed: fn(&str) -> String,
    pub tune_file_header: &'static str,
    pub tune_nothing: &'static str,
    pub tune_wanted: fn(usize, &str) -> String,
    pub tune_read_failed: fn(&str) -> String,
    pub tune_persist_failed: fn(&str) -> String,
    pub tune_changed: fn(usize, &str) -> String,
    pub tune_files: fn(u64, u64) -> String,
    pub tune_files_low: &'static str,
    pub tune_files_unknown: fn(&str) -> String,
    pub tune_rto_cap: &'static str,
    pub tune_no_rto_cap: &'static str,
}

static ZH: Texts = Texts {
    help: Help {
        about: "ice3tier 节点",
        state_dir: "状态目录：密钥、配置文件和缓存",
        join: "使用注册令牌加入网络。令牌从标准输入读取：echo <令牌> | i3t join",
        can_exit: "声明可以作为出口",
        can_relay: "声明可作为中继节点（需提供其他节点可访问的端口）",
        login: "经浏览器授权加入网络：在自托管 controller 配置的身份源登录、批准这台设备，不用复制注册令牌",
        login_controller: "controller 的入网地址（HTTPS），例如 https://join.example.com",
        login_no_browser: "不打开浏览器，只显示网址和短码，在别的设备上完成授权",
        run: "运行节点",
        run_static: "测试用：从该 JSON 文件读取 netmap，不连接 controller",
        run_join_token_file: "还没有加入过网络时，用该文件里的注册令牌加入（- 表示标准输入）；已经加入过、被吊销之后都不用它",
        set: "修改本机的声明、开关、性能档位、虚拟网卡的 MTU 和 ice3proxy 的预备连接数；节点自己重启使它生效",
        status: "节点状态",
        routes: "到各个对端的路由",
        ping: "测量到目标节点的连接往返延迟（非 ICMP），并显示当前路径",
        ping_node: "节点名、全名或者虚拟 IP",
        ping_count: "往返测量次数，范围 1 到 10",
        key: "节点公钥",
        restart: "让节点重启：重读配置，重新连接。节点程序不退出",
        down: "让节点停下（断开网络、撤掉虚拟网卡），节点程序留着；开机之后还是停着，直到 i3t up",
        up: "让 i3t down 停下的节点运行起来",
        leave: "离开网络：忘掉 controller 和它给的配置，节点的密钥保留",
        tune: "检查影响节点性能的内核参数（Linux），仅检查不修改",
        tune_apply: "应用建议值并持久化，需要 root 权限",
        network: "虚拟网卡",
        network_status: "显示虚拟网卡状态及本机相关系统资源",
        network_cleanup: "清理上次异常退出残留的虚拟网卡防火墙规则（不影响运行中的网卡）",
        hosts: "生成网络节点名称对应的 hosts 条目（适用于未启用 systemd-resolved 的系统）",
        hosts_apply: "将条目区块写入 hosts 文件（仅替换上次写入的完整区块），需要 root 或管理员权限",
        hosts_remove: "从 hosts 文件移除写入的条目区块，需要 root 或管理员权限",
        self_check: "自检：加载配置和状态，并与 controller 完成握手",
        local: "本机接口：哪些账户不用提权就能使用 i3t 的各个命令和桌面程序",
        local_allow: "允许一个账户（或者一个组的成员）使用本机接口，立刻生效",
        local_account: "账户名，或者 group:组名；Windows 上也可以写 SID",
        local_operator: "以 operator 身份：还能加入和离开网络、修改设置、重启节点（默认 reader，只能查看）",
        local_deny: "不再允许这个账户使用本机接口，立刻生效",
        local_list: "列出获准使用本机接口的账户",
        service: "系统服务：安装、卸载、启动、停止，查看它的状态和日志",
        service_install: "把这个程序装成系统服务并启动它，要 root 或管理员。已经装过时就是升级或修复，不动节点的身份",
        service_operator: "让这个账户以 operator 身份使用本机接口（可以写多次）",
        service_reader: "让这个账户以 reader 身份使用本机接口（可以写多次）",
        service_no_vnet: "不要虚拟网卡（i3t set network off）；Linux 上服务也不拿建网卡要的能力",
        service_no_polkit: "Linux：不装让节点设置 systemd-resolved 的 polkit 规则",
        service_join_token_file: "装好之后用这个文件里的注册令牌加入网络（- 表示标准输入）；加入过网络的节点先离开",
        service_uninstall: "停下并卸载系统服务，删掉程序；节点的密钥和设置留着。要 root 或管理员",
        service_purge: "连状态目录（密钥、配置文件）一起删",
        service_start: "启动系统服务，要 root 或管理员",
        service_stop: "停下系统服务（节点和它的本机接口都停下），要 root 或管理员",
        service_status: "问服务管理器系统服务的状态，不经本机接口，不用提权",
        service_logs: "系统服务的日志，要 root 或管理员（节点在运行时，operator 可以在桌面程序里看）",
        service_follow: "输出之后接着等新的日志",
        service_lines: "先输出最后这么多行",
    },
    values: Values { dir: "目录", file: "文件", node: "节点", count: "次数", account: "账户", lines: "行数", url: "网址" },
    ui: Ui {
        none: "没有",
        unknown: "未知",
        period: "。",
        bad_version: "这个程序的版本号不合法",
        lock_core: "无法取得节点进程的独占锁",
        core_running: "这台机器上已经有一个 i3t 节点在运行。请先停止它再启动另一个节点",
        read_token: "从标准输入读取注册令牌",
        joined: |network| format!("已加入网络 {network}"),
        node: "节点",
        fqdn: "域名",
        virtual_ip: "虚拟 IP",
        config_file: "配置文件",
        public_key: "公钥",
        start_runtime: "启动运行时",
        setting_set: |setting, state| format!("{setting} 已设为 {state}"),
        declare_hint: "声明本身不会启用该角色，需由管理员在 WebUI 中启用。",
        exit_control_hint: "网络的管理员现在可以在 controller 上替这台设备选出口，这台设备的全部流量走哪里由他决定。在本机执行 i3t set exit-node 或 exit-mode 就收回；离开或更换网络时也收回。",
        exit_control_off: "这台设备原来由 controller 选出口，现在以本机的选择为准，exit-control 已关闭。要交还给 controller，执行 i3t set exit-control on",
        forward_by_admin: "端口转发目标无需在本机声明，由管理员启用（i3tctl node set <节点> --forward-target on）。此项未作修改。",
        profile_chosen: |profile| format!("controller 已为本节点指定性能档位 {profile}，将以该档位为准。"),
        ping_summary: |sent, received, min, avg, max| {
            format!("{sent} 个往返，回来 {received} 个，丢 {}：最短 {min}，平均 {avg}，最长 {max}", sent.saturating_sub(received))
        },
        ping_all_lost: |sent| format!("{sent} 个往返都没有回来"),
        ping_route_changed: |start, end| format!("{start} → {end}"),
        ping_unknown_node: |node| format!("本节点的配置里没有 {node}：没有这个节点，或者访问规则没有把它和本节点连起来"),
        ping_myself: "这是本节点自己",
        ping_not_allowed: |node| format!("访问规则不允许本节点访问 {node}（只允许它访问本节点）"),
        ping_refused: |node| format!("节点 {node} 拒绝了请求：对端访问规则不允许本节点访问"),
        ping_unreachable: |node| format!("无法连接节点 {node}（节点可能离线或无可用路径）"),
        ping_connect_timeout: |node| format!("与节点 {node} 建立连接超时，请稍后重试"),
        ping_unsupported: |node| format!("节点 {node} 返回协议错误，可能不支持 ping 测试"),
        ping_busy: "本节点已有 ping 测试在运行，请稍后重试",
        ping_unknown: |node| format!("{node}：节点返回了当前版本无法识别的结果"),
        self_check_passed: |version| format!("自检通过：i3t {version}"),
        wrong_version: |running, expected| format!("当前程序版本为 {running}，发布清单要求 {expected}"),
        state_unreadable: |reason| format!("无法加载配置和状态：{reason}"),
        handshake_failed: |reason| format!("与 controller 握手失败：{reason}"),
        handshake_timeout: |secs| format!("与 controller 握手超时（{secs} 秒）"),
        tune_linux_only: "i3t tune 只支持 Linux",
        tune_default_port: |port| format!("问不到节点的端口，按默认的 {port} 检查"),
        bad_log_env: |filter, error, level| format!("I3T_LOG 的值 {filter:?} 无效（{error}），回退使用配置文件中的 {level}"),
        bad_log_size_env: |size, default| {
            format!("I3T_LOG_MAX_SIZE 的值 {size:?} 无效（需为字节数，可带 K、M、G 单位，例如 64M），回退使用默认值 {default} MiB")
        },
        no_state_dir: "无法确定默认状态目录位置，请使用 --state-dir 指定",

        state_dir: "状态目录",
        port: "端口",
        declared: "声明",
        exit: "出口",
        relay: "中继",
        relay_address: "中继地址",
        lane_pool: "ice3proxy 预备连接",
        not_joined: "尚未加入网络：请在 WebUI 的“添加节点”页面生成注册令牌，然后运行 echo <令牌> | i3t join",
        network: "网络",
        netmap: |version, peers, relays| format!("第 {version} 版，{peers} 个对端，{relays} 个中继"),
        running: |version, uptime| format!("正在运行 i3t {version}，已运行 {uptime}"),
        link_static: "静态模式，不连接 controller",
        link_online: "已连接",
        link_offline: "未连接，正沿用本地缓存配置运行并尝试重连",
        link_revoked: "已被吊销",
        link_rejected: "连接被拒绝，需要重新加入网络",
        netmap_version: |version| format!("第 {version} 版"),
        flows: "流",
        endpoints: "候选端点",
        nat: "NAT",
        mapping_varies: "端口映射随对端变化，无法 NAT 打洞",
        attached: "挂靠",
        relay_counts: |sessions, packets, bytes, dropped| format!("{sessions} 个会话，转发 {packets} 个包（{bytes}），丢弃 {dropped} 个"),
        update: "更新",
        state: "状态",
        draining: "正在排空：不再接受新流",
        quota: "流量配额",
        listeners: "监听",
        listeners_header: ["名字", "监听地址", "连接", "流量", "状态"],
        listening: "监听中",
        listening_on: |local| format!("监听在 {local}"),
        on_virtual_ip: "在虚拟 IP 上",
        not_bound: "未绑定",
        lanes: "ice3proxy（仅承载 TCP 流；共享连接保持不变，路径见路由表）",
        lanes_header: ["对端", "角色", "控制连接", "空闲", "使用中", "取用（等待）", "回退", "拨号失败", "流量"],
        dial: "拨号",
        accept: "被拨",
        up: "在",
        down: "不在",
        handshake_failures: |total, deadline, unknown_key, tls, protocol, busy| {
            format!("入站握手失败 {total} 次：超时 {deadline}，未知公钥 {unknown_key}，TLS {tls}，协议错误 {protocol}，连接过多 {busy}")
        },
        routes: "路由",
        routes_header: ["对端", "虚拟 IP", "路", "延迟 ms", "直连", "换上"],
        routes_origin: "下一跳 BGP",
        routes_trace_as: "推测经过的 AS（traceroute）",
        trace_reached: |ago| format!("{ago}抵达"),
        trace_incomplete: |ago| format!("{ago}抵达，部分 AS 未知"),
        trace_unreached: |ago| format!("{ago}探测，未抵达目标"),
        routes_local_bgp: "本机 BGP（FRR）",
        no_peers: "没有对端：配置里没有和它有访问关系的节点",
        update_record_unreadable: "无法读取更新记录",
        profile: "性能档位",
        profile_running: |profile, threads| format!("{profile}，{threads} 个工作线程"),
        restart_pending: "重启后才全部生效",
        cannot_self_update: "无法自动更新",

        vnet: "虚拟网卡",
        vnet_traffic: |sent, received, traffic, dropped| format!("发 {sent} 包，收 {received} 包，{traffic}，丢 {dropped} 包"),
    },
    core: Core {
        not_installed: |install| format!("ice3tier 的系统服务没有安装。安装它：{install}；只想在终端里运行的话，另开一个终端执行 i3t run"),
        service_stopped: |start| format!("ice3tier 的系统服务已停止。启动它：{start}"),
        no_endpoint: |endpoint, logs| {
            format!(
                "ice3tier 的系统服务在运行，本机接口 {endpoint} 却不在：它可能刚启动，或者没能开出本机接口。请稍后再试，或者查看服务的日志：{logs}"
            )
        },
        not_found: |endpoint| format!("没有找到正在运行的节点程序（本机接口 {endpoint}）。启动它：i3t run"),
        endpoint_too_long: |endpoint| {
            format!("本机接口的路径 {endpoint} 太长，节点程序开不出它。请换一个路径短一些的状态目录（--state-dir）")
        },
        unreachable: |endpoint, error| format!("连不上节点的本机接口 {endpoint}：{error}"),
        impostor: |endpoint, who| format!("本机接口 {endpoint} 的另一端不是节点（属于 {who}），没有向它发送任何内容"),
        refused: |message| format!("节点拒绝了连接：{message}"),
        core_newer: |api| format!("节点的本机接口是第 {api} 版，比这个 i3t 新：请更新 i3t"),
        core_older: |api| format!("节点的本机接口是第 {api} 版，比这个 i3t 旧：请等节点更新，或者用同一版本的 i3t"),
        failed: |code, message| format!("节点出错（{code}）：{message}"),
        stopping: "节点程序正在停止",
        closed: "节点断开了连接",
        timeout: "等待节点回答超时",
        unreadable: "无法解析节点返回的内容",
        old_node: "正在运行的是旧版本的节点程序，它只能回答 status、routes 和 ping。请等它更新，或者重启它",
        no_interface: |version, endpoint, logs| {
            format!("节点程序 {version} 在运行，本机接口 {endpoint} 却没有开出来。请查看它的日志（系统服务：{logs}）")
        },
        via_old_interface: "（正在运行的是旧版本的节点程序，以下经它的状态接口查询）",
        starting: "节点正在启动，请稍后再试",
        down: "节点已停下（i3t down）。让它运行：i3t up",
        revoked: "controller 吊销了这个节点。重新加入：echo <令牌> | i3t join；不再使用这个网络：i3t leave",
        rejected: "controller 不认识这个节点（可能已被删除）。重新加入：echo <令牌> | i3t join；不再使用这个网络：i3t leave",
        joining: "节点正在加入网络，请稍后再试",
        config_error: |path, message| format!("配置文件 {path} 有误，节点没有启动：{message}\n修正之后执行 i3t restart"),
        backoff: |message, seconds| match seconds {
            Some(seconds) => format!("节点没能启动，{seconds} 秒后重试：{message}"),
            None => format!("节点没能启动，稍后重试：{message}"),
        },
        restarting: "节点正在重启，请稍后再试",
        unknown_state: "节点处于这个 i3t 不认识的阶段：请更新 i3t",
        set_restarted: "节点已重启，新的设置已生效。",
        set_later: "节点没有在运行，下次启动时生效。",
        restarted: "节点已重启。",
        went_down: "节点已停下。让它运行：i3t up",
        is_up: "节点已在运行。",
        left: "已离开网络，节点的密钥保留。controller 上的这个节点要由管理员在 WebUI 里删除。",
        joined_starting: "节点正在启动。查看状态：i3t status",
        bad_peer: |peer| format!("{peer:?} 不是有效的节点名称或虚拟 IP"),
    },
    local: Local {
        allowed: |account, role| format!("已允许 {account} 以 {role} 身份使用本机接口"),
        denied: |account| format!("已不再允许 {account} 使用本机接口"),
        not_listed: |account| format!("{account} 本来就不在 [local] 里，没有修改"),
        always: "root 和运行节点的账户（Windows 上还有 SYSTEM 和以管理员身份运行的程序）总是可以使用，不用列出。",
        empty: "[local] 里还没有列出其他账户。",
        header: ["账户", "角色", "对应"],
        unresolvable: "找不到",
        endpoint: "本机接口",
    },
    login: Login {
        controller: "入网地址",
        device: "设备",
        fingerprint: "公钥指纹",
        open: |code| format!("在浏览器中打开下面的网址，登录之后核对短码 {code}，再批准这台设备："),
        elsewhere: |uri, code| format!("也可以在别的设备上打开 {uri}，输入短码 {code}"),
        browser_failed: |reason| format!("没能打开浏览器（{reason}），请手动打开上面的网址"),
        waiting: |minutes| format!("等待授权，{minutes} 分钟内有效。按 Ctrl-C 取消"),
        approved: |network| format!("已获准加入网络 {network}，正在加入……"),
        denied: "授权被拒绝：浏览器里拒绝了这台设备，或者批准之后权限被收回了",
        expired: "审批或注册超时。重新执行 i3t login 再试",
        cancelled: "申请在 controller 上被取消了",
        cancel_unconfirmed: "本机已停止等待，尚未收到 controller 的取消确认。请检查申请状态",
        wait_timeout: "等待 controller 返回入网结果超时",
        registration_finished: "controller 已完成注册，无法取消申请。请用 i3t status 查看本机状态",
        join_unconfirmed: "本机已停止等待，入网结果尚未确认。请用 i3t status 查看进度",
        key_changed: "等待批准时本机公钥发生变化，请重新申请",
        already_joined: |network| {
            format!("这台设备已经加入了网络 {network}。请先执行 i3t leave。在同一 controller 内换网还需管理员删除原节点")
        },
        needs_operator: "经浏览器授权加入网络要 operator 权限：管理员可以执行 i3t local allow <账户> --operator 授权；或者用 sudo（管理员）执行",
        bad_key: "节点程序给的公钥读不懂",
        address: |problem| match problem {
            i3t_login::AddressError::Empty => "没有填写入网地址".to_owned(),
            i3t_login::AddressError::Invalid => "入网地址不是一个网址".to_owned(),
            i3t_login::AddressError::NotHttps => "入网地址要用 https://（只有本机的回环地址可以用 http://）".to_owned(),
            i3t_login::AddressError::Credentials => "入网地址里不能带用户名和密码".to_owned(),
            i3t_login::AddressError::Query => "入网地址里不能带查询参数和 #".to_owned(),
        },
        unreachable: |url, reason| format!("连不上 {url}：{reason}"),
        certificate: |url, reason| {
            format!("{url} 的证书不受这台机器信任（{reason}）。确认地址写对了；用自己的 CA 时先把它装进系统的信任列表")
        },
        not_enabled: |url| {
            format!(
                "{url} 没有启用浏览器登录：地址写错了，或者这个 controller 没有开浏览器入网。也可以改用注册令牌：echo <令牌> | i3t join"
            )
        },
        refused: |message| format!("controller 拒绝了申请：{message}"),
        too_many: "controller 现在的申请太多，过一会儿再试",
        bad_answer: |reason| format!("controller 的回答读不懂：{reason}"),
    },
    network: Net {
        device: "网卡",
        guard_rule: "防冒充的规则",
        guard_at: |position, rule| format!("raw PREROUTING 的第 {position} 条，{rule}"),
        guard_none: "无（未安装 nft，且 raw PREROUTING 链中无对应规则）",
        accept_rule: "放行的规则",
        accept_at: |device, position| format!("-i {device}，INPUT 的第 {position} 条"),
        accept_not_needed: "无需安装：本机没有 iptables 的 INPUT 链",
        legacy: "旧版透明访问残留项",
        unreadable: |error| format!("无法读取（需要 root 权限）：{error}"),
        nothing_installed: "系统中未检测到虚拟网卡相关资源",
        leftover: "节点未在运行，以上为上次遗留的规则：下次启动时将自动替换，也可运行 i3t network cleanup 立即清理",
        leftover_removed: |count| format!("已清理上次遗留的 {count} 条规则"),
        leftover_remove_failed: "无法清理上次遗留的规则（需要 root 或管理员权限）",
        cleanup_nothing: "系统中没有残留的虚拟网卡规则",
        cleanup_no_privilege: |missing| format!("缺少清理防火墙规则所需的权限（需要 {missing}）"),
        hosts_written: |count, path| format!("已向 {path} 写入 {count} 条主机记录"),
        hosts_write_failed: |path, command| format!("访问 {path} 失败。若权限不足，请以管理员权限运行 {command}。"),
        hosts_removed: |path| format!("已从 {path} 移除 i3t hosts 条目区块"),
        hosts_no_block: |path| format!("未在 {path} 中找到完整的 i3t hosts 条目区块"),
        hosts_left: |path| {
            format!(
                "检测到 {path} 中由 i3t hosts --apply 写入的残留条目。虚拟网卡不可用时，无法通过这些名称访问节点。可运行 i3t hosts --remove 移除条目。"
            )
        },
    },
    service: Service {
        run_is_service: |start| format!("这台机器上的节点由系统服务运行，不在终端里运行。启动服务：{start}"),
        needs_admin: if cfg!(windows) { "这个命令要以管理员身份运行" } else { "这个命令要 root：在前面加上 sudo" },
        not_started_by_system: "--service 只在由 Windows 的服务管理器启动时使用",
        unsupported: "这个系统上没有 i3t service：用自己的服务管理器运行 i3t run",
        no_systemd: "这台机器上没有 systemd，i3t service 装不了服务。用自己的 init 运行 i3t run（可以带 --join-token-file）",
        not_installed: |install| format!("ice3tier 的系统服务没有安装。安装它：{install}"),
        manager_failed: |command, said| format!("{command} 失败：{said}"),
        token_unreadable: |file| format!("读不了注册令牌的文件 {file}"),
        placing: |path| format!("安装程序 {path}"),
        kept_newer: |path, installed, seed| format!("{path} 是更新的 {installed}（节点自己更新过），留着它；这个程序是 {seed}"),
        noexec: |state, dir| format!("{state} 所在的文件系统不许执行程序（noexec），节点的程序放在 {dir}"),
        selinux_unlabeled: |dir| format!("SELinux 开着，却没有 semanage 和 chcon：服务起不来（203/EXEC）时给 {dir} 打上 bin_t 标签"),
        defining: |path| format!("写服务的定义 {path}"),
        polkit: |path| format!("装上让节点设置 systemd-resolved 的 polkit 规则 {path}"),
        no_polkit_dir: "systemd-resolved 在运行，却没有 /etc/polkit-1/rules.d：装上 polkit，或者用 sudo i3t hosts --apply 把名字写进 hosts 文件",
        creating_user: |user| format!("建服务账户 {user}"),
        no_wintun: |dir| format!("{dir} 里没有 wintun.dll：虚拟网卡用不了"),
        starting: "启动服务",
        restarting: "重启服务，换上新的程序和定义",
        no_answer: |seconds, logs| format!("服务 {seconds} 秒内没有回应。查看它的日志：{logs}"),
        stop_timeout: |seconds, logs| format!("服务 {seconds} 秒内没有停下。查看它的日志：{logs}"),
        joining: "加入网络",
        leaving_first: "这个节点加入过网络：先离开，再用新的令牌加入",
        ready_unjoined: "装好了，服务在运行，等着加入网络。下一步：echo <令牌> | i3t join（需要时加 --can-relay 或 --can-exit）",
        ready_running: "装好了，节点在运行。查看：i3t status",
        ready_not_running: "装好了，服务在运行，节点没在运行：",
        firewalld: |device| {
            format!(
                "firewalld 开着：别的节点连不上本机经 {device} 提供的服务时，执行 sudo firewall-cmd --permanent --zone=trusted --add-interface={device} && sudo firewall-cmd --reload"
            )
        },
        stopping: "停下服务",
        removed: |dir| format!("已卸载服务、删掉程序。节点的密钥和设置留在 {dir}（加 --purge 一起删）"),
        exit_locked: "公司出口保护尚未完全解除。请先运行 i3t set exit-node off，确认成功后再卸载",
        exit_locked_install: |option| {
            format!(
                "公司出口保护尚未完全解除，不能按 {option} 安装（解除它要用虚拟网卡的权限，换网络也要先解除）。什么都没有改。\
                 请先运行 i3t set exit-node off，确认成功后再安装"
            )
        },
        not_stopped: "服务没有停下，没有卸载",
        purged: |dir| format!("已卸载服务、删掉程序和状态目录 {dir}"),
        started: "服务已启动。",
        stopped: "服务已停下。",
        already_running: "服务本来就在运行。",
        already_stopped: "服务本来就停着。",
        field_service: "服务",
        field_state: "状态",
        field_pid: "进程",
        field_since: "启动于",
        field_last_exit: "上次退出",
        field_restarts: "重启过",
        field_definition: "定义",
        running: "在运行",
        stopped_state: "停着",
        not_installed_state: "没有安装",
        unknown_state: "问不到",
        exit_code: |code| format!("退出码 {code}"),
        killed_by: |signal| format!("被信号 {signal} 终止"),
        no_log: |path| format!("还没有日志文件 {path}"),
    },
    #[cfg(target_os = "linux")]
    linux: Linux {
        tune_title: |kernel| format!("内核参数（Linux {kernel}）"),
        tune_header: ["结论", "参数", "现在", "建议", "原因"],
        tune_fine: "正常",
        tune_change: "建议修改",
        tune_skipped: "没有检查",
        tune_missing: "内核没有这个参数",
        tune_rmem: "UDP 接收缓冲的上限：节点申请 4 MB，默认值常常只有 200 KB，突发的包会被丢掉",
        tune_wmem: "UDP 发送缓冲的上限，同上",
        tune_slow_start: "经过节点的 TCP 连接空闲之后不收回发送窗口，流式应答停顿之后不用重新慢启动",
        tune_tw_reuse: "开了 ice3proxy 时连接用完就关，TIME_WAIT 会占满本地端口；1 让拨出的连接复用它们",
        tune_mtu_probing: "由旧版 i3t tune 开启。在存在丢包的链路上，内核会将连续重传超时误判为路径 MTU 黑洞并反复将 TCP 分段减半（最低至 48 字节），且难以恢复，导致传输变慢甚至中断。节点自身 TCP 已降低 MSS，无需开启此项",
        tune_mtu_probe_floor: "当前已开启路径 MTU 黑洞探测（tcp_mtu_probing 非 0）：丢包链路上内核会将连续重传超时误判为黑洞并将 TCP 分段减半至此下限，默认 48 字节会导致传输几乎停滞",
        tune_bbr: "经过节点的 TCP 连接在有丢包的链路上用 BBR 快得多（节点之间的 QUIC 不受影响）",
        tune_no_bbr: "内核未加载 bbr 模块：请先执行 modprobe tcp_bbr，再运行 i3t tune",
        tune_reserved: "节点端口位于系统临时出站端口范围内，重启时可能被其他程序占用",
        tune_write_failed: |key| format!("写入 {key} 失败：需要 root 权限，请运行 sudo i3t tune --apply"),
        tune_file_header: "由 i3t tune --apply 写入，原因见 i3t tune 的输出。",
        tune_nothing: "无需修改",
        tune_wanted: |count, file| format!("有 {count} 项建议修改。运行 sudo i3t tune --apply 立即生效并写入 {file}"),
        tune_read_failed: |file| format!("无法读取 {file}，未作任何修改"),
        tune_persist_failed: |file| format!("参数修改已生效，但写入 {file} 失败，系统重启后将恢复原值"),
        tune_changed: |count, file| format!("已修改 {count} 项并立即生效，配置已写入 {file}"),
        tune_files: |soft, hard| format!("最大打开文件数：软上限 {soft}，硬上限 {hard}。i3t run 启动时会自动将软上限提高至硬上限"),
        tune_files_low: "硬上限偏低，高并发出口和中继节点可能不足，可通过系统服务的 LimitNOFILE 配置调整。",
        tune_files_unknown: |error| format!("最大打开文件数：无法读取（{error}）"),
        tune_rto_cap: "TCP 重传上限：支持。断网恢复后，ice3proxy 和 TCP 中转最多在 2 秒内恢复通信",
        tune_no_rto_cap: "TCP 重传上限：当前内核不支持（需要 Linux 6.15 及以上）。断网恢复后，ice3proxy 和 TCP 中转恢复较慢，最长可能额外等待断网时长的一半",
    },
};

static EN: Texts = Texts {
    help: Help {
        about: "ice3tier node",
        state_dir: "State directory: key, configuration and cache",
        join: "Join a network with an enrollment token read from stdin: echo <TOKEN> | i3t join",
        can_exit: "Declare it can be an exit",
        can_relay: "Declare it can be a relay (needs a port other nodes can reach)",
        login: "Join a network through the browser: sign in with the identity provider of a self-hosted controller and approve this device, no enrollment token to copy",
        login_controller: "The controller's join address (HTTPS), e.g. https://join.example.com",
        login_no_browser: "Do not open a browser; only show the address and code, to approve on another device",
        run: "Run the node",
        run_static: "For tests: read the netmap from this JSON file instead of the controller",
        run_join_token_file: "If the node has never joined a network, join with the enrolment token in this file (- for standard input); unused once joined or revoked",
        set: "Change local declarations, switches, the performance profile, the virtual adapter's MTU and the ice3proxy pool; the node restarts itself to apply it",
        status: "Node status",
        routes: "Routes to peers",
        ping: "Measure round trips over the connection to another node (not ICMP) and show its route",
        ping_node: "Node name, full name or virtual IP",
        ping_count: "How many round trips, 1 to 10",
        key: "Node public key",
        restart: "Restart the node: read the configuration again and reconnect. The node program stays up",
        down: "Stop the node (leave the network, take the virtual adapter down) and keep the node program; it stays down across boots until i3t up",
        up: "Bring a node stopped by i3t down back up",
        leave: "Leave the network: forget the controller and what it sent; the node's key is kept",
        tune: "Check kernel parameters that affect the node (Linux); read-only",
        tune_apply: "Apply and persist the suggested values; needs root",
        network: "Virtual network adapter",
        network_status: "Virtual adapter state and what it installed in the system",
        network_cleanup: "Remove leftover virtual adapter firewall rules from an earlier run (running adapters are untouched)",
        hosts: "Names in the network as hosts-file lines (for machines without systemd-resolved)",
        hosts_apply: "Write them into the hosts file, replacing only the block written last time; needs root or administrator",
        hosts_remove: "Remove that block from the hosts file; needs root or administrator",
        self_check: "Self-check: read configuration and state, handshake with the controller",
        local: "Local interface: accounts that use the i3t commands and the desktop app without admin rights",
        local_allow: "Let an account (or the members of a group) use the local interface, at once",
        local_account: "Account name, or group:<name>; on Windows a SID works too",
        local_operator: "As operator: also join and leave networks, change settings and restart the node (default: reader, look only)",
        local_deny: "Stop letting this account use the local interface, at once",
        local_list: "List the accounts allowed to use the local interface",
        service: "System service: install, uninstall, start, stop, and show its state and log",
        service_install: "Install this program as the system service and start it; needs root or administrator. Run again to upgrade or repair; the node's identity is kept",
        service_operator: "Let this account use the local interface as operator (repeatable)",
        service_reader: "Let this account use the local interface as reader (repeatable)",
        service_no_vnet: "No virtual adapter (i3t set network off); on Linux the service also goes without the capabilities the adapter needs",
        service_no_polkit: "Linux: do not install the polkit rule that lets the node set up systemd-resolved",
        service_join_token_file: "Once installed, join the network with the enrolment token in this file (- for standard input); a node that has joined before leaves first",
        service_uninstall: "Stop and remove the system service and the program; the node's key and settings are kept. Needs root or administrator",
        service_purge: "Delete the state directory (key, configuration) as well",
        service_start: "Start the system service; needs root or administrator",
        service_stop: "Stop the system service (the node and its local interface stop); needs root or administrator",
        service_status: "Ask the service manager about the system service: not through the local interface, no admin rights needed",
        service_logs: "The system service's log; needs root or administrator (while the node runs, operators can watch it in the desktop app)",
        service_follow: "Keep waiting for new lines",
        service_lines: "Start with this many last lines",
    },
    values: Values { dir: "DIR", file: "FILE", node: "NODE", count: "COUNT", account: "ACCOUNT", lines: "LINES", url: "URL" },
    ui: Ui {
        none: "None",
        unknown: "unknown",
        period: ".",
        bad_version: "This program's version is invalid",
        lock_core: "Could not acquire the node process lock",
        core_running: "An i3t node is already running on this machine. Stop it before starting another node",
        read_token: "Reading the enrollment token from stdin",
        joined: |network| format!("Joined network {network}"),
        node: "Node",
        fqdn: "DNS name",
        virtual_ip: "Virtual IP",
        config_file: "Configuration",
        public_key: "Public key",
        start_runtime: "Starting the runtime",
        setting_set: |setting, state| format!("{setting} set to {state}"),
        declare_hint: "Declaring enables nothing: an admin enables it in the WebUI.",
        exit_control_hint: "The network's admin can now choose this device's exit on the controller, and with it where all of this device's traffic goes. i3t set exit-node or exit-mode on this device takes that back, and so does leaving or changing the network.",
        exit_control_off: "The controller chose this device's exit until now. The choice made here counts instead, and exit-control is off. To let the controller choose again, run i3t set exit-control on",
        forward_by_admin: "A port forward target isn't declared here: an admin switches it on (i3tctl node set <node> --forward-target on). Nothing changed.",
        profile_chosen: |profile| format!("The controller chose {profile} for this node; that one applies."),
        ping_summary: |sent, received, min, avg, max| {
            format!("{sent} round trips, {received} back, {} lost: min {min}, avg {avg}, max {max}", sent.saturating_sub(received))
        },
        ping_all_lost: |sent| format!("None of {sent} round trips came back"),
        ping_route_changed: |start, end| format!("{start} → {end}"),
        ping_unknown_node: |node| format!("{node} isn't in this node's configuration: no such node, or no access rule connects them"),
        ping_myself: "That is this node",
        ping_not_allowed: |node| format!("Access rules don't allow this node to reach {node} (only the other way)"),
        ping_refused: |node| format!("{node} refused: its access rules don't allow this node"),
        ping_unreachable: |node| format!("Can't reach {node}: offline, or no path"),
        ping_connect_timeout: |node| format!("The connection to {node} didn't come up in time; try again"),
        ping_unsupported: |node| format!("{node} is too old to answer pings"),
        ping_busy: "Another ping is running on this node; try again shortly",
        ping_unknown: |node| format!("{node}: the node gave an answer this version doesn't know"),
        self_check_passed: |version| format!("Self-check passed: i3t {version}"),
        wrong_version: |running, expected| format!("This program is {running}, the manifest says {expected}"),
        state_unreadable: |reason| format!("Can't read configuration and state: {reason}"),
        handshake_failed: |reason| format!("Handshake with the controller failed: {reason}"),
        handshake_timeout: |secs| format!("No handshake with the controller within {secs} s"),
        tune_linux_only: "i3t tune supports Linux only",
        tune_default_port: |port| format!("Can't ask the node for its port; checking with the default, {port}"),
        bad_log_env: |filter, error, level| format!("I3T_LOG value {filter:?} is invalid ({error}); using {level} from the configuration"),
        bad_log_size_env: |size, default| {
            format!(
                "I3T_LOG_MAX_SIZE value {size:?} is invalid (a number of bytes, optionally with K, M or G, such as 64M); using the default, {default} MiB"
            )
        },
        no_state_dir: "No place for the state directory: give one with --state-dir",

        state_dir: "State directory",
        port: "Port",
        declared: "Declared",
        exit: "exit",
        relay: "relay",
        relay_address: "Relay address",
        lane_pool: "ice3proxy pool",
        not_joined: "Not joined yet: create an enrollment token under \"Add node\" in the WebUI, then echo <TOKEN> | i3t join",
        network: "Network",
        netmap: |version, peers, relays| format!("v{version}, peers {peers}, relays {relays}"),
        running: |version, uptime| format!("Running i3t {version}, up {uptime}"),
        link_static: "static mode, no controller",
        link_online: "connected",
        link_offline: "disconnected; running on the last settings, reconnecting",
        link_revoked: "revoked",
        link_rejected: "rejected; join again",
        netmap_version: |version| format!("v{version}"),
        flows: "Flows",
        endpoints: "Endpoints",
        nat: "NAT",
        mapping_varies: "Port mapping varies by peer; no hole punching",
        attached: "Attached",
        relay_counts: |sessions, packets, bytes, dropped| {
            format!("sessions {sessions}, packets forwarded {packets} ({bytes}), dropped {dropped}")
        },
        update: "Update",
        state: "State",
        draining: "Draining: no new flows",
        quota: "Traffic quota",
        listeners: "Listeners",
        listeners_header: ["NAME", "LISTEN", "CONNECTIONS", "TRAFFIC", "STATE"],
        listening: "listening",
        listening_on: |local| format!("Listening on {local}"),
        on_virtual_ip: "On the virtual IP",
        not_bound: "Not bound",
        lanes: "ice3proxy (TCP flows only; the shared connection stays, its route is under Routes)",
        lanes_header: ["PEER", "ROLE", "CONTROL", "IDLE", "IN-USE", "CLAIMS (WAITED)", "FALLBACKS", "DIAL-FAILURES", "TRAFFIC"],
        dial: "dials",
        accept: "dialled",
        up: "up",
        down: "down",
        handshake_failures: |total, deadline, unknown_key, tls, protocol, busy| {
            format!(
                "Incoming handshakes failed: {total} (timeout {deadline}, unknown key {unknown_key}, TLS {tls}, protocol {protocol}, too many {busy})"
            )
        },
        routes: "Routes",
        routes_header: ["PEER", "VIRTUAL-IP", "ROUTE", "RTT-MS", "DIRECT", "SINCE"],
        routes_origin: "NEXT-HOP BGP",
        routes_trace_as: "INFERRED AS HOPS (TRACEROUTE)",
        trace_reached: |ago| format!("reached {ago}"),
        trace_incomplete: |ago| format!("reached {ago} with unknown AS hops"),
        trace_unreached: |ago| format!("destination not reached, {ago}"),
        routes_local_bgp: "LOCAL BGP (FRR)",
        no_peers: "No peers: no node in the configuration can reach this one",
        update_record_unreadable: "Update record unreadable",
        profile: "Profile",
        profile_running: |profile, threads| format!("{profile}, worker threads: {threads}"),
        restart_pending: "fully applies after a restart",
        cannot_self_update: "Can't update itself",

        vnet: "Virtual network",
        vnet_traffic: |sent, received, traffic, dropped| format!("packets sent {sent}, received {received}, {traffic}, dropped {dropped}"),
    },
    core: Core {
        not_installed: |install| {
            format!(
                "The ice3tier service isn't installed. Install it: {install}; to run in a terminal instead, start i3t run in another one"
            )
        },
        service_stopped: |start| format!("The ice3tier service is stopped. Start it: {start}"),
        no_endpoint: |endpoint, logs| {
            format!(
                "The ice3tier service is running, but its local interface {endpoint} isn't there: it may have just started, or it couldn't open the interface. Try again in a moment, or look at the service's log: {logs}"
            )
        },
        not_found: |endpoint| format!("No running node found (local interface {endpoint}). Start it: i3t run"),
        endpoint_too_long: |endpoint| {
            format!(
                "The path of the local interface, {endpoint}, is too long for the node to open. Use a state directory with a shorter path (--state-dir)"
            )
        },
        unreachable: |endpoint, error| format!("Can't reach the node's local interface {endpoint}: {error}"),
        impostor: |endpoint, who| {
            format!("The other end of the local interface {endpoint} isn't the node (it belongs to {who}); sent it nothing")
        },
        refused: |message| format!("The node refused the connection: {message}"),
        core_newer: |api| format!("The node's local interface is version {api}, newer than this i3t: update i3t"),
        core_older: |api| {
            format!(
                "The node's local interface is version {api}, older than this i3t: wait for the node to update, or use the same version of i3t"
            )
        },
        failed: |code, message| format!("The node failed ({code}): {message}"),
        stopping: "The node is stopping",
        closed: "The node closed the connection",
        timeout: "Timed out waiting for the node",
        unreadable: "Can't read what the node returned",
        old_node: "An older node is running; it only answers status, routes and ping. Wait for it to update, or restart it",
        no_interface: |version, endpoint, logs| {
            format!(
                "Node {version} is running, but it couldn't open its local interface {endpoint}. Look at its log (for the service: {logs})"
            )
        },
        via_old_interface: "(An older node is running; asked through its status interface)",
        starting: "The node is starting; try again in a moment",
        down: "The node is down (i3t down). Bring it up: i3t up",
        revoked: "The controller revoked this node. Join again: echo <TOKEN> | i3t join; to stop using this network: i3t leave",
        rejected: "The controller doesn't know this node (it may have been deleted). Join again: echo <TOKEN> | i3t join; to stop using this network: i3t leave",
        joining: "The node is joining a network; try again in a moment",
        config_error: |path, message| format!("Error in {path}; the node didn't start: {message}\nFix it, then run i3t restart"),
        backoff: |message, seconds| match seconds {
            Some(seconds) => format!("The node couldn't start; retrying in {seconds} s: {message}"),
            None => format!("The node couldn't start; retrying soon: {message}"),
        },
        restarting: "The node is restarting; try again in a moment",
        unknown_state: "The node is in a state this i3t doesn't know: update i3t",
        set_restarted: "The node restarted with the new setting.",
        set_later: "The node isn't running; this applies the next time it starts.",
        restarted: "The node restarted.",
        went_down: "The node is down. Bring it up: i3t up",
        is_up: "The node is running.",
        left: "Left the network; the node's key is kept. An admin removes this node from the controller in the WebUI.",
        joined_starting: "The node is starting. Check on it: i3t status",
        bad_peer: |peer| format!("{peer:?} isn't a node name or a virtual IP"),
    },
    local: Local {
        allowed: |account, role| format!("{account} may now use the local interface as {role}"),
        denied: |account| format!("{account} may no longer use the local interface"),
        not_listed: |account| format!("{account} isn't listed in [local]; nothing changed"),
        always: "root and the account that runs the node (on Windows also SYSTEM and programs run as administrator) always can; they aren't listed.",
        empty: "No other accounts listed in [local].",
        header: ["ACCOUNT", "ROLE", "RESOLVES TO"],
        unresolvable: "not found",
        endpoint: "Local interface",
    },
    login: Login {
        controller: "Join address",
        device: "Device",
        fingerprint: "Key fingerprint",
        open: |code| format!("Open the address below in a browser, sign in, check that the code is {code}, then approve this device:"),
        elsewhere: |uri, code| format!("Or open {uri} on another device and enter the code {code}"),
        browser_failed: |reason| format!("Could not open a browser ({reason}); open the address above yourself"),
        waiting: |minutes| format!("Waiting for approval, valid for {minutes} minutes. Press Ctrl-C to cancel"),
        approved: |network| format!("Approved to join network {network}, joining…"),
        denied: "Not approved: this device was denied in the browser, or the permission was withdrawn after approval",
        expired: "The approval or enrollment window expired. Run i3t login again",
        cancelled: "The request was cancelled on the controller",
        cancel_unconfirmed: "Stopped waiting locally. The controller has not confirmed cancellation. Check the request status",
        wait_timeout: "Timed out waiting for the controller to return a decision",
        registration_finished: "The controller has already registered this device. Check local progress with i3t status",
        join_unconfirmed: "Stopped waiting. The result of joining is still unknown. Check progress with i3t status",
        key_changed: "The device key changed while waiting for approval. Start a new request",
        already_joined: |network| {
            format!(
                "This device has joined network {network}. Run i3t leave first. To switch networks on the same controller, ask an administrator to remove the old node as well"
            )
        },
        needs_operator: "Joining through the browser needs the operator role: an administrator can grant it with i3t local allow <ACCOUNT> --operator, or run this with sudo (as administrator)",
        bad_key: "The node program gave a public key that cannot be read",
        address: |problem| match problem {
            i3t_login::AddressError::Empty => "No join address given".to_owned(),
            i3t_login::AddressError::Invalid => "The join address is not a URL".to_owned(),
            i3t_login::AddressError::NotHttps => {
                "The join address must use https:// (http:// only on this machine's loopback address)".to_owned()
            }
            i3t_login::AddressError::Credentials => "The join address must not contain a user name or password".to_owned(),
            i3t_login::AddressError::Query => "The join address must not contain a query or #".to_owned(),
        },
        unreachable: |url, reason| format!("Could not reach {url}: {reason}"),
        certificate: |url, reason| {
            format!(
                "The certificate of {url} is not trusted on this machine ({reason}). Check the address; with your own CA, add it to the system trust store first"
            )
        },
        not_enabled: |url| {
            format!(
                "{url} does not offer browser sign-in: the address is wrong, or this controller has browser enrollment turned off. You can join with an enrollment token instead: echo <TOKEN> | i3t join"
            )
        },
        refused: |message| format!("The controller refused the request: {message}"),
        too_many: "The controller has too many requests right now; try again later",
        bad_answer: |reason| format!("Could not read the controller's answer: {reason}"),
    },
    network: Net {
        device: "Adapter",
        guard_rule: "Anti-spoofing rule",
        guard_at: |position, rule| format!("raw PREROUTING rule {position}, {rule}"),
        guard_none: "none: no nft, and none in raw PREROUTING",
        accept_rule: "Accept rule",
        accept_at: |device, position| format!("-i {device}, INPUT rule {position}"),
        accept_not_needed: "not needed: this machine has no iptables INPUT chain",
        legacy: "Left by the old transparent access",
        unreadable: |error| format!("unreadable (needs root): {error}"),
        nothing_installed: "Nothing from the virtual adapter in the system",
        leftover: "Node not running; these are left from the last run: the next start replaces them, i3t network cleanup removes them now",
        leftover_removed: |count| format!("Removed rules left from the last run: {count}"),
        leftover_remove_failed: "Can't remove rules left from the last run (needs root or administrator)",
        cleanup_nothing: "No leftover virtual adapter rules to remove",
        cleanup_no_privilege: |missing| format!("No privilege to remove firewall rules (missing {missing})"),
        hosts_written: |count, path| format!("Names written to {path}: {count}"),
        hosts_write_failed: |path, command| format!("Writing {path}: needs root or administrator, sudo {command}"),
        hosts_removed: |path| format!("Removed the i3t hosts block from {path}"),
        hosts_no_block: |path| format!("No i3t hosts block in {path}"),
        hosts_left: |path| {
            format!("{path} still has names from i3t hosts --apply, which don't work without the virtual adapter: i3t hosts --remove")
        },
    },
    service: Service {
        run_is_service: |start| {
            format!("The node on this machine is run by the system service, not in a terminal. Start the service: {start}")
        },
        needs_admin: if cfg!(windows) {
            "This command needs to run as administrator"
        } else {
            "This command needs root: put sudo in front of it"
        },
        not_started_by_system: "--service is only for the Windows service manager",
        unsupported: "i3t service isn't available on this system: run i3t run with your own service manager",
        no_systemd: "This machine has no systemd, so i3t service can't install the service. Run i3t run with your own init (--join-token-file works there)",
        not_installed: |install| format!("The ice3tier service isn't installed. Install it: {install}"),
        manager_failed: |command, said| format!("{command} failed: {said}"),
        token_unreadable: |file| format!("Can't read the enrolment token file {file}"),
        placing: |path| format!("Installing the program {path}"),
        kept_newer: |path, installed, seed| {
            format!("{path} is the newer {installed} (the node updated itself), so it stays; this program is {seed}")
        },
        noexec: |state, dir| {
            format!("The file system of {state} doesn't allow running programs (noexec); the node's program goes to {dir}")
        },
        selinux_unlabeled: |dir| {
            format!("SELinux is on, but neither semanage nor chcon is here: if the service fails with 203/EXEC, label {dir} bin_t")
        },
        defining: |path| format!("Writing the service definition {path}"),
        polkit: |path| format!("Installing the polkit rule that lets the node set up systemd-resolved: {path}"),
        no_polkit_dir: "systemd-resolved runs, but /etc/polkit-1/rules.d isn't there: install polkit, or write the names into the hosts file with sudo i3t hosts --apply",
        creating_user: |user| format!("Creating the service account {user}"),
        no_wintun: |dir| format!("No wintun.dll in {dir}: the virtual adapter won't work"),
        starting: "Starting the service",
        restarting: "Restarting the service with the new program and definition",
        no_answer: |seconds, logs| format!("The service didn't answer within {seconds} s. Its log: {logs}"),
        stop_timeout: |seconds, logs| format!("The service didn't stop within {seconds} s. Its log: {logs}"),
        joining: "Joining the network",
        leaving_first: "This node has joined a network before: leaving it first, then joining with the new token",
        ready_unjoined: "Installed. The service runs and waits to join a network. Next: echo <token> | i3t join (add --can-relay or --can-exit if needed)",
        ready_running: "Installed; the node is running. Check it: i3t status",
        ready_not_running: "Installed; the service runs, but the node doesn't:",
        firewalld: |device| {
            format!(
                "firewalld is on: if other nodes can't reach services on this node over {device}, run sudo firewall-cmd --permanent --zone=trusted --add-interface={device} && sudo firewall-cmd --reload"
            )
        },
        stopping: "Stopping the service",
        removed: |dir| format!("Removed the service and the program. The node's key and settings stay in {dir} (--purge deletes them)"),
        exit_locked: "Company exit protection is still active. Run i3t set exit-node off successfully before uninstalling",
        exit_locked_install: |option| {
            format!(
                "Company exit protection is still active, so nothing was installed with {option} (lifting it needs the \
                 virtual adapter's privileges, and switching networks needs it lifted first). Run i3t set exit-node off \
                 successfully, then install again"
            )
        },
        not_stopped: "The service didn't stop; nothing was uninstalled",
        purged: |dir| format!("Removed the service, the program and the state directory {dir}"),
        started: "The service is started.",
        stopped: "The service is stopped.",
        already_running: "The service was already running.",
        already_stopped: "The service was already stopped.",
        field_service: "service",
        field_state: "state",
        field_pid: "process",
        field_since: "since",
        field_last_exit: "last exit",
        field_restarts: "restarts",
        field_definition: "definition",
        running: "running",
        stopped_state: "stopped",
        not_installed_state: "not installed",
        unknown_state: "unknown",
        exit_code: |code| format!("exit code {code}"),
        killed_by: |signal| format!("killed by signal {signal}"),
        no_log: |path| format!("No log file yet: {path}"),
    },
    #[cfg(target_os = "linux")]
    linux: Linux {
        tune_title: |kernel| format!("Kernel parameters (Linux {kernel})"),
        tune_header: ["VERDICT", "PARAMETER", "CURRENT", "SUGGESTED", "REASON"],
        tune_fine: "ok",
        tune_change: "change",
        tune_skipped: "skipped",
        tune_missing: "not in this kernel",
        tune_rmem: "UDP receive buffer cap: the node asks for 4 MB, defaults are often 200 KB and bursts get dropped",
        tune_wmem: "UDP send buffer cap, same as above",
        tune_slow_start: "TCP connections through the node keep their window after idling; streamed replies don't restart slowly",
        tune_tw_reuse: "With ice3proxy each connection closes after use and TIME_WAIT fills local ports; 1 lets outgoing ones reuse them",
        tune_mtu_probing: "Switched on by an earlier i3t tune. On lossy lines the kernel takes repeated retransmission timeouts for a path-MTU black hole and halves the TCP segment size each time (down to 48 bytes); it rarely grows back, so transfers crawl or break. The node's own TCP already uses a lower MSS and doesn't need it",
        tune_mtu_probe_floor: "Path-MTU black hole probing is on (tcp_mtu_probing isn't 0): on lossy lines the kernel takes repeated retransmission timeouts for a black hole and halves the TCP segment size each time, down to this floor. At the default of 48 bytes a connection barely moves",
        tune_bbr: "TCP connections through the node are much faster with BBR on lossy links (QUIC between nodes is unaffected)",
        tune_no_bbr: "bbr isn't loaded: run modprobe tcp_bbr, then i3t tune again",
        tune_reserved: "The node's port is inside the ephemeral range; another program may take it during a restart",
        tune_write_failed: |key| format!("Writing {key} failed: needs root, sudo i3t tune --apply"),
        tune_file_header: "Written by i3t tune --apply; see i3t tune for the reasons.",
        tune_nothing: "Nothing to change",
        tune_wanted: |count, file| format!("Changes suggested: {count}. sudo i3t tune --apply applies them now and writes {file}"),
        tune_read_failed: |file| format!("Couldn't read {file}; nothing changed"),
        tune_persist_failed: |file| format!("Applied, but writing {file} failed; a reboot reverts them"),
        tune_changed: |count, file| format!("Changed {count}, applied and written to {file}"),
        tune_files: |soft, hard| {
            format!("Open files: soft limit {soft}, hard limit {hard}. i3t run raises the soft limit to the hard limit")
        },
        tune_files_low: "The hard limit is low for busy exits and relays: LimitNOFILE in the service sets it.",
        tune_files_unknown: |error| format!("Open files: unknown ({error})"),
        tune_rto_cap: "TCP retransmission cap: supported. ice3proxy and TCP relay legs resume within 2 s once a blackout ends",
        tune_no_rto_cap: "TCP retransmission cap: not supported by this kernel (Linux 6.15+). After a blackout, ice3proxy and TCP relay legs \
                          resume late, up to half the blackout's length",
    },
};

#[cfg(test)]
mod tests {
    use i3t_lang::cli::plural_after_one;

    use super::*;

    #[test]
    fn english_counts_read_right_for_one() {
        let ui = &EN.ui;
        let said = [
            (ui.netmap)(1, 1, 1),
            (ui.relay_counts)(1, 1, "1 B", 1),
            (ui.handshake_failures)(1, 1, 1, 1, 1, 1),
            (ui.profile_running)("balanced", 1),
            (ui.vnet_traffic)(1, 1, "↑ 1 B  ↓ 1 B", 1),
            (EN.network.hosts_written)(1, "/etc/hosts"),
            (EN.network.leftover_removed)(1),
            (ui.handshake_timeout)(1),
        ];
        for text in said {
            assert_eq!(plural_after_one(&text), None, "{text}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn english_counts_of_the_linux_commands_read_right_for_one() {
        let linux = &EN.linux;
        let said = [
            (linux.tune_wanted)(1, "/etc/sysctl.d/90-i3t.conf"),
            (linux.tune_changed)(1, "/etc/sysctl.d/90-i3t.conf"),
            (linux.tune_files)(1, 1),
        ];
        for text in said {
            assert_eq!(plural_after_one(&text), None, "{text}");
        }
    }
}
