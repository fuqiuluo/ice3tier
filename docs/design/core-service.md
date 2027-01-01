# 节点服务模型：Core 常驻，命令行和 GUI 都是客户端（SPEC 草案）

状态：方向已定（2026-12-03），阶段 A、B 已按本文实现（分支 `feat/local-rpc-issue-102`），实现时定下的细节和与前文不同的地方见第 16、17 节；阶段 C 还没有做。建立在 [`local-rpc.md`](local-rpc.md)（本机 RPC，issue #102）之上，并改动了其中几节，见第 11 节。

下文的 **Core** 指节点进程（`i3t run`，通常由系统服务拉起），**服务** 指把 Core 登记到服务管理器（systemd、launchd、SCM）的那一份定义，**客户端** 指命令行 `i3t` 和桌面 GUI。

## 1. 背景

本机 RPC 的第一阶段已经把 `status`、`routes`、`ping` 改走 RPC。其余的操作还是老样子：

- `i3t join`、`i3t set`、`i3t key`、`i3t local allow / deny` 由命令行直接读写状态目录。Core 正在运行时，命令行和 Core 两边都在写同一个目录；改了设置要手动重启才生效。
- 状态目录只有服务账户、root、管理员进得去，所以这些命令都要提权。Linux 上 `install.sh` 装的 `i3t` 包装脚本甚至把每条命令都用 `sudo -u i3t` 转给服务账户执行。
- 没加入网络、被吊销、被拒绝、配置文件有误时，Core 以 78 退出，服务随之停下。这时 GUI 没有可以对话的对象，没法让节点"加入网络"。
- 只有 Windows 有 `i3t service install`；Linux 和 macOS 的服务定义写在 `install.sh` 里。GUI 在 Windows 上跑不了 shell 脚本，在 Linux、macOS 上也不该依赖它。

本文换一种模型，参照 Docker（`dockerd` 加 `docker`）和 Tailscale（`tailscaled` 加 `tailscale`）：装好之后有一个一直在的 Core，所有对节点的操作都由它做，命令行和 GUI 只是它的客户端。

## 2. 原则

1. **装好就有 Core。** GUI 装好之后的第一步、安装脚本的主要一步，都是安装并启动服务。服务装着，Core 就在运行，本机 RPC 就开着，不论节点有没有加入网络、配置对不对。
2. **Core 是节点状态唯一的写入者。** 身份（密钥、`controller.json`、netmap）、`config.toml`、运行时的开关，只有 Core 写。客户端经本机 RPC 请 Core 去做。
3. **连不上就报错，不绕过。** 命令行连不上 Core 时，像 `docker` 一样报错，说清楚是哪一种情况、下一步做什么（第 6.1 节），不退回去直接读写状态目录。
4. **改这台机器的事不归 Core。** 装卸服务、写 hosts 文件、改内核参数、清理残留的网卡和防火墙规则，改的是机器而不是节点。它们仍然是要提权的命令行，属于"安装器"这一层。`dockerd` 也不负责安装它自己。Linux 上 Core 以 `i3t` 账户运行，本来也做不了这些事，不为它们给 Core root 权限。
5. **一个程序文件。** Core 和命令行仍然是同一个 `i3t`。"ice3tierd" 只是这个服务的叫法，不另外做一个程序（第 10 节）。

## 3. 命令的归属

| 命令 | 现在 | 以后 | 要的权限 |
|---|---|---|---|
| `status`、`routes`、`ping` | RPC（第一阶段） | 不变 | reader |
| `key` | 直接读，没有就生成 | RPC `identity` | reader |
| `join` | 直接写状态目录 | RPC `join` | operator |
| `set` | 直接改 `config.toml` | RPC `set`，Core 自己按需重启 | operator |
| `restart`、`down`、`up`、`leave`（新） | 没有 | RPC | operator |
| `local allow / deny / list` | 直接改 `config.toml` | RPC `local.*`，不用重启 | admin |
| `hosts` | 读 netmap，打印条目 | 条目经 RPC `hosts` 取 | reader |
| `hosts --apply / --remove` | 直接读 netmap、写 hosts 文件 | 条目经 RPC 取；写 hosts 文件要提权 | reader + 系统管理员 |
| `tune` / `tune --apply` | 读 `config.toml` 里的端口 | 端口经 RPC `settings` 取；`--apply` 要提权 | reader + 系统管理员 |
| `network status` | 状态目录 + RPC | RPC + 查看本机网卡和防火墙（不读状态目录） | reader |
| `network cleanup` | 离线，提权 | 不变：残留只在 Core 不在时才有 | 系统管理员 |
| `service install / uninstall` | 只有 Windows | 三个平台（第 7.1 节） | 系统管理员 |
| `service start / stop / status / logs`（新） | 没有 | 三个平台，直接问服务管理器 | `status` 不用；其余要系统管理员 |
| `run` | Core | Core，常驻（第 4 节） | — |
| `self-check` | 更新时旧 Core 调新程序 | 不变：Core 内部用的，不是给人的操作 | 服务账户 |

"reader / operator / admin"是本机 RPC 的角色（`local-rpc.md` 第 7.2 节）。"系统管理员"指 root、sudo、提权的管理员终端：它是操作系统层面的，不经 RPC。

## 4. Core 常驻

### 4.1 进程的结构

- **RPC 在进程级别。** 现在 RPC 在 `node::run` 里、建好监听和连接之后才开（`LocalServers::start`）。改为 `i3t run` 一开始就开，跑在自己的线程（单线程运行时）上，进程活多久它就活多久。之后才读配置、打开状态目录、启动节点。
- **节点可以在进程内重启。** 节点（连 controller、虚拟网卡、转发）跑在另一个运行时里。它可以停下，像今天收到停止信号时一样收拾干净（拆网卡、撤防火墙规则、断开 controller），丢掉运行时，再重新读配置、算性能档位（`node::starting_performance`）、按新的线程数建运行时、启动。RPC 连接不断，订阅了 `state` 的客户端会看到 `restarting`，然后看到新的状态。
- **进程只在三种情况下退出：**
  - 被要求停止，比如停服务或者 Ctrl-C，以 0 退出。
  - 更新换了程序文件，以 75 退出，由服务管理器拉起，和现在一样。
  - 崩溃，由服务管理器拉起。
- 现在以 78 退出的几种情况（`StopError`、`InvalidConfig`）都改为留在对应的状态（4.2），不再退出。老的服务定义里的 `RestartPreventExitStatus=78` 留着也不碍事。

### 4.2 状态

在 `local-rpc.md` 第 6.7 节的 `CoreState` 上增改：

```jsonc
{"state": "starting"}                                   // RPC 已开，节点在起来
{"state": "running"}
{"state": "down"}                                       // operator 调了 down；重启之后还是 down
{"state": "unjoined"}                                   // 没加入过网络
{"state": "revoked"}                                    // 被 controller 吊销
{"state": "rejected"}                                   // controller 不认识这个节点
{"state": "joining"}                                    // 正在注册
{"state": "config_error", "message": "……", "path": "/var/lib/i3t/config.toml"}
{"state": "backoff", "message": "……", "retry_at": "2026-12-03T10:00:05Z"}
{"state": "restarting", "reason": "settings"}           // update、settings、requested、joined、retry
{"state": "stopping"}
```

- **`config_error`**：`config.toml` 读不出来或者有不合法的值。只开着 RPC，不启动节点。`[local]` 读不出来时只放 admin 进来。
- **`backoff`**：节点起不来，但原因可能自己消失，比如端口被占、建不了网卡、DNS 还没好。现在这种错误会让进程以非 0 退出，再由服务管理器拉起来。改为 Core 在进程内退避重试：1 秒起，每次翻倍，最长 60 秒。RPC 一直开着，GUI 能把 `message` 显示出来，而不是只能说"服务没在运行"。
- **`down`**：节点停着，RPC 开着。controller 那边看到它离线。这个开关记在状态目录的一个文件里，不放进 `config.toml`：它是开关，不是配置。重启进程之后还是 `down`。
- 老客户端不认识的状态按 `#[serde(other)]` 收成"未知"（第一阶段已有）。

### 4.3 每种状态下能调的方法

| 方法 | running | starting / restarting / joining / stopping | down | unjoined | revoked / rejected | config_error | backoff |
|---|---|---|---|---|---|---|---|
| `status`、`ping`、`routes` 用到的 | ✓ | `wrong_state` | `wrong_state` | `wrong_state` | `wrong_state` | `wrong_state` | `wrong_state` |
| `state`、`identity`、`settings`、`hosts` | ✓ | ✓ | ✓ | ✓ | ✓ | `settings` 回 `wrong_state`，其余 ✓ | ✓ |
| `set` | ✓ | `wrong_state` | ✓ | ✓ | ✓ | 文件是合法的 TOML 时 ✓ | ✓ |
| `restart` | ✓ | `wrong_state` | ✓ | ✓ | ✓ | ✓（重读配置） | ✓（立刻重试） |
| `down` | ✓ | `wrong_state` | 什么也不做 | ✓ | ✓ | ✓ | ✓ |
| `up` | 什么也不做 | `wrong_state` | ✓ | 什么也不做 | 什么也不做 | 什么也不做 | 什么也不做 |
| `join` | `already_joined` | `wrong_state` | `already_joined` | ✓ | ✓ | `wrong_state` | `already_joined` |
| `leave` | ✓ | `wrong_state` | ✓ | 什么也不做 | ✓ | `wrong_state` | ✓ |
| `local.*` | ✓ | ✓ | ✓ | ✓ | ✓ | `wrong_state` | ✓ |

- 节点 `down` 时 `up`：先回到 `starting`。`down` 时调 `join`：`already_joined`（已经加入过，只是关着）。
- `config_error` 时，`config.toml` 不是合法的 TOML，`set` 也改不了，只能由系统管理员手工改文件，再 `restart`。GUI 显示 `message` 和 `path`。

### 4.4 进程内重启用在哪里

- `join` 成功之后（`reason: joined`）。
- `set` 改了要重启才生效的设置之后（`settings`）。
- `restart`、`up`（`requested`）。
- `backoff` 到点重试（`retry`）。

进程内重启不依赖服务管理器，所以终端里运行的 Core 也能 `join`、`restart`。`local-rpc.md` 的 `unsupervised` 错误码不再需要。

只有更新才退出进程：换了程序文件，只能换进程。

### 4.5 终端里运行和自动化

- 终端里的 `i3t run` 和服务里的是同一个常驻 Core：没加入就停在 `unjoined`，在终端打印"在另一个终端执行 `echo <令牌> | i3t join`"。
- **`i3t run --join-token-file <文件>`**：Core 在 `unjoined` 时用这个令牌加入，成功后进程内重启。`-` 表示从标准输入读。
  - 只在 `unjoined` 时用。`revoked`、`rejected` 时不用：被吊销、被拒绝之后回不回来由人决定，不由放在那里的一个文件决定。注册令牌只能用一次（同一把公钥重试除外），文件里的那个多半也已经用掉了。
  - 已经加入过时忽略，记一条 info。
  - 令牌经文件传，不经命令行参数：参数别的用户用 `ps` 就看得到。读完不删文件，容器的 secret 一般是只读的。令牌不进日志。
  - 给容器、测试（`tests/e2e/harness.py`）、没有 systemd 的 Linux 用。

## 5. 方法

在 `local-rpc.md` 第 6.5 节上增改。没列出的不变（`status`、`ping`、`state`，订阅 `status`、`state`、`log`）。

| 方法 | 角色 | 参数 | 结果 |
|---|---|---|---|
| `identity` | reader | 无 | `{"public_key", "network", "node", "fqdn", "virtual_ip"}`；没加入时除 `public_key` 外都是 `null`。密钥由 Core 启动时生成 |
| `settings` | reader | 无 | `i3t set` 能改的每一项现在的值，加上 `down` |
| `set` | operator | `changes`：`[{"setting", "value"}]`，写法和校验同 `i3t set` | `{"restarted": bool}` |
| `restart` | operator | 无 | 先回 `result`，然后进程内重启 |
| `down` / `up` | operator | 无 | `{}` |
| `join` | operator | `token`，`can_relay`，`can_exit` | `{"network", "node", "fqdn", "virtual_ip"}`，然后进程内重启 |
| `leave` | operator | 无 | `{}`；删掉 `controller.json`、netmap 和随之来的记录，回到 `unjoined` |
| `hosts` | reader | 无 | hosts 条目，和 `i3t hosts` 打印的一样 |
| `local.list` | admin | 无 | `[local]` 的每一项和它现在解析成的账户 |
| `local.allow` | admin | `account`，`role` | `{}` |
| `local.deny` | admin | `account` | `{"removed": bool}` |

- **`set`**：先校验全部改动，都合法才写，写一次 `config.toml`。如果其中有要重启才生效的，就进程内重启一次。GUI 的设置页一次提交多项，只重启一次。
- **`local.*`**：改完立刻生效，Core 重新解析账户。已经连着的连接保持握手时定下的角色，新连接按新规则。`set` 仍然不能改 `[local]`：operator 不能给自己升权。
- **`leave`**：密钥留着。controller 上这个节点还在，要由管理员删。要不要通知 controller、要不要换密钥，见第 12 节。
- 新错误码 `wrong_state`：这个方法在 Core 现在的状态下用不了，`error` 里带上 `"state"`。`not_running` 并入它。

## 6. 命令行

### 6.1 连不上 Core 时

客户端按下面的顺序找原因，告诉用户是哪一种：

1. **端点不存在，或者没人在听。** 接着问服务管理器（`systemctl is-active`、`launchctl print`、SCM 的查询；Windows 上任何账户都能查服务状态）：
   - 服务没装："ice3tier 服务没有安装。安装：`sudo i3t service install`（Windows：管理员终端里的 `i3t service install`）"。
   - 装了但停着："ice3tier 服务已停止。启动：`sudo i3t service start`"。
   - 在运行，但端点不在：服务正在启动，或者端点建不出来（被别人占了）。提示看日志：`sudo i3t service logs`。
   - 问不到服务管理器（终端里自己运行、用别的 init）："没有找到正在运行的节点（端点 X）"。
2. **连上了，被拒（`unauthorized`）**："账户 X 没有权限使用本机接口。管理员执行：`sudo i3t local allow X`（加上 `--operator` 才能改设置、加入网络）"。
3. **`api_mismatch`**：按 `local-rpc.md` 第 6.3 节提示更新哪一边。

退出码：

- 连不上 Core：1。
- `i3t status`：节点在 `running` 时 0；Core 在但节点不在 `running`（`unjoined`、`down`、`backoff`……）时 3，和 LSB 的"服务没在运行"一样；连不上时 1。脚本据此判断节点能不能用。

### 6.2 不再需要进入状态目录

- `--state-dir X` 只用来推出端点（`local-rpc.md` 第 5.1 节），命令行不再打开 X。普通用户只要列在 `[local]` 里就能用，不必进得去状态目录。
- `status` 里"本机配置"那一段（现在由 `show::local` 读 `config.toml`）改为取 `settings` 和 `identity`。

### 6.3 用哪一份程序

- **Windows**：命令行和 Core 是同一个 `%ProgramFiles%\ice3tier\i3t.exe`。Core 以 SYSTEM 运行，自己更新这个文件；别人能执行，但改不了。
- **Linux、macOS**：自己更新的那份在状态目录里（`/var/lib/i3t/bin/i3t`），别人进不去。Linux 上它还对 `i3t` 账户可写：普通用户执行它，就等于给了服务账户一条在别的账户下执行代码的路。所以命令行用 root 所有、不自己更新的那份（`/usr/local/libexec/i3t/i3t`）。`/usr/local/bin/i3t` 不再用 `sudo -u i3t` 转给服务账户，以调用者自己的身份执行这一份。
  - 代价是命令行和 Core 的版本会错开（`docker` 和 `dockerd` 也是这样），靠 `local-rpc.md` 第 6.3 节的兼容规则。重新执行服务安装时这一份随之更新。GUI 更新自己时只换随包的种子。
  - 要提权的子命令（`service`、`hosts --apply`、`tune --apply`、`network cleanup`）由 root 执行同一份，和现在"root 从不执行服务账户可写的程序"一致。

## 7. 安装

### 7.1 `i3t service`

三个平台都有，要系统管理员（`status` 除外）。

- **`install`**：
  - 参数：`[--operator <账户>]…`、`[--reader <账户>]…`、`[--no-vnet]`、`[--join-token-file <文件>]`、`[--can-relay]`、`[--can-exit]`。
  - 依次做：
    1. 建服务账户（Linux）和状态目录，属主和权限按平台来，和现在的安装脚本一样。
    2. 把自己复制到 Core 的位置，Linux、macOS 上另外放一份 root 所有的（6.3）。
    3. 写服务定义：systemd 单元、launchd plist 或 SCM 登记。Linux 上还有 polkit 规则。
    4. `config.toml` 不存在时，写初始的配置：`[local]` 的账户、`--no-vnet` 对应的 `network = off`。
    5. 启动服务，等 RPC 回应。
    6. 带了令牌时经 RPC `join`。root 和管理员是 admin，不必列进 `[local]`。
  - 已经装过时，再执行一次就是升级或修复：覆盖程序和服务定义，不动身份。这时要加的账户经 RPC `local.allow` 加，不直接改 `config.toml`（原则 2）。
  - 服务定义里和设置有关的部分以 `config.toml` 为准，比如 Linux 单元里给不给虚拟网卡要的能力（`AmbientCapabilities`）。在 `network off` 的机器上 `set network on` 之后，Core 建不了网卡，会停在 `backoff`，`message` 提示重新执行 `i3t service install`。
  - Linux 上没有 systemd 时报错，提示用自己的 init 运行 `i3t run`（可以带 `--join-token-file`）。GUI 不支持这种机器。
- **`uninstall [--purge]`**：停服务（Core 停下时自己收拾网卡和防火墙规则），再执行 `network cleanup` 兜底，`hosts --remove`，删掉服务定义和程序。`--purge` 连状态目录一起删。
- **`start`、`stop`**：交给服务管理器。
- **`status`**：直接问服务管理器，不经 RPC，不要特权：它就是 RPC 连不上时要用的。报：没装、停着、在运行（进程号、启动了多久），以及服务管理器记下的上一次退出码。
- **`logs [-f] [-n <行数>]`**：读服务的日志（`journalctl -u i3t`、`/var/log/i3t.log`、`%ProgramData%\i3t\i3t.log`）。要系统管理员，因为日志里有出口替别人连的目标地址。Core 在运行时，operator 可以用 RPC 订阅 `log`。

安装脚本跟着变薄：`install.sh`、`install.ps1` 只负责下载、校验签名，然后执行 `i3t service install …`。现在脚本里的那些加固（原子替换、SELinux 标签、noexec 挂载的检查、状态目录的属主和权限检查）要搬进 Rust 实现，由 `scripts/test-install.sh` 继续覆盖。

### 7.2 GUI 第一次启动

1. 连 RPC。连上了、角色够用，就是正常的界面。
2. 连不上，就按 6.1 的顺序判断：
   - 服务没装：界面上只有一个主操作"安装 ice3tier 服务"。
   - 服务停着："启动服务"，要提权。
3. "安装"就是提权执行 GUI 自带的那份 `i3t service install --operator <当前账户>`：
   - **Windows**：UAC（`ShellExecuteW`，`runas`）。
   - **macOS**：请求管理员授权后执行（Authorization Services，或 `osascript … with administrator privileges`）。不用 `SMAppService` 登记 daemon：它要求程序放在 `.app` 包里面，而 Core 会自己更新、换掉程序文件，这会破坏 App 的签名，和 App 自己的更新也会互相覆盖。
   - **Linux**：`pkexec`。
   - GUI 自带的程序只当种子：`install` 把它复制到 Core 的位置，之后由 Core 自己更新，GUI 不再碰它。GUI 自己更新时也不碰 Core。
4. 装好之后 Core 在 `unjoined`。GUI 显示"加入网络"，输入令牌，经 RPC `join`。
5. 连上了但被拒（另一个账户装的服务）：提示"请管理员把你加进来"，同时给一个"用管理员权限把我加进来"的按钮，提权执行 `i3t local allow <当前账户> --operator`。它以 admin 身份经 RPC 生效。

### 7.3 卸载 GUI

- Windows 的卸载程序问一句"同时卸载 ice3tier 服务吗"，选是就执行 `i3t service uninstall`。
- macOS 的 App 拖进废纸篓时什么也执行不了，所以 GUI 的菜单里放一个"卸载服务"。文档写明：只删 App 不会停掉节点。
- 默认不连服务一起卸：服务可能是先用安装脚本装的，GUI 只是后来加的。

## 8. 安全

- **GUI 进程自己从不提权运行。** 需要提权时，临时拉起一个提权的 `i3t`，执行一条命令就退出。提权只发生在安装器这一层（`service`、`hosts`、`tune`、`network cleanup`），以及 admin 角色的 RPC（`local.*`）。
- **提权执行的种子程序要可信。** 现在没有谁核对它：桌面程序只看同一个目录里有没有 `i3t`，有就请系统提权执行它（第 18 节）。osascript、pkexec 都不看签名；UAC 默认也只在对话框上写发布者，没签名的写"未知"（只有开了"只提升签名并验证的可执行文件"这条策略的机器才核对，那时没签名的种子提权不了）。
  - 同一账户下的程序换得了种子，也就换得了旁边的桌面程序，或者自己弹一个要密码的框：对它来说这不是新的口子。
  - 别的账户换不了：程序要放在只有自己、root 或管理员写得了的地方。安装包装的、拖进"应用程序"的都是这样。
  - 发布流程有了签名之后（macOS 的 Developer ID，Windows 的 Authenticode），提权的一侧先把种子复制到只有 root 写得了的地方，核对签名，再执行复制的那一份：免得核对完、执行前被换掉。
  - Linux 上如果 GUI 是放在用户目录里的 AppImage，`pkexec` 执行的是用户自己可写的文件。所以 Linux 的 GUI 优先做成 deb/rpm，程序放在 root 所有的位置（第 12 节）。
- **令牌**：经 RPC 传的令牌，按 `local-rpc.md` 第 5.3 节，客户端要先确认对面是 Core 才发。`--join-token-file` 的令牌不进日志、不出现在错误说明里。
- **operator 能让节点下线**（`down`、`leave`）：这是这个角色本来就有的权力，安装时只加执行安装的那个人。

## 9. 兼容与迁移

- **老的服务定义**：新 Core 被老的单元、plist、SCM 登记拉起时，同样常驻，不需要重装服务。
- **老的包装脚本加新程序**：Linux 上老的 `/usr/local/bin/i3t` 用 `sudo -u i3t` 执行自己更新的那份程序。那份是新的：它的 `join`、`set` 改走 RPC，服务账户是 admin，所以照样能用。脚本在 `join` 之后重启服务，多重启一次，无害。
- **不再支持的用法**：
  - 服务没装、Core 没在运行时先 `i3t join` 再 `i3t run`。改为先 `i3t run` 再 `i3t join`，或者 `i3t run --join-token-file`。
  - `tests/e2e/harness.py` 的 `join` 改用 `--join-token-file`。`test_backup.py` 原来检查"被拒绝之后进程退出"，改为检查状态是 `rejected`。
- **回环 HTTP 状态接口**：按 `local-rpc.md` 第 9 节保留两个小版本后删掉。这期间命令行只在"没人在听"时退回去用它，连上了但出错时不退回。
- **文档**：所有写着 `echo <令牌> | sudo i3t join` 的地方，服务装好之后照样有效（经 RPC），不必改。写着"改完设置重启 i3t"的地方改为"立即生效"。

## 10. 命名

- 程序仍叫 `i3t`，systemd 单元 `i3t.service`、launchd 的 `com.github.fuqiuluo.ice3tier`、Windows 服务 `i3t` 都不改。文档和 GUI 里把它叫作"ice3tier 服务"。
- 不另做一个 `ice3tierd` 程序：
  - 一个文件，Core 自己更新时只换一个文件。Windows 上命令行和 Core 也永远是同一个版本。
  - 改单元名和服务名，要给所有已有的安装做迁移，换来的只是一个名字。
- 如果要用 `ice3tierd` 这个名字，最便宜的做法是只在文档和 GUI 的文案里这么叫（第 12 节）。

## 11. 对 `local-rpc.md` 的改动

- **第 6.5 节**：
  - `set` 的参数改为 `changes` 列表，结果改为 `restarted`。
  - `restart` 改为进程内重启，不再要求有服务管理器。
  - `join` 加入之后进程内重启，不再以 75 退出。
  - 新增 `identity`、`down`、`up`、`leave`、`hosts`、`local.*`。
- **第 6.7 节**：新增 `starting`、`down`、`joining`、`config_error`、`backoff` 五个状态，`restarting` 的 `reason` 增加 `joined`、`retry`。
- **第 6.8 节**：新增 `wrong_state`，`not_running` 并入它，删掉 `unsupervised`。
- **第 7.3 节**：`i3t local` 改走 RPC（admin），改完立即生效，不用重启。
- **第 8 节**整节由本文第 4 节代替：
  - 没有 `--wait`，常驻是唯一的行为。
  - 配置文件有误时也不再退出。
  - `i3t join` 只走 RPC，不再有"否则照旧直接写状态目录"。
- **第 10 节**：第二、三阶段并入本文第 13 节的阶段 A。
- **第 11 节待定的问题**：
  - 第 2 问：安装时把执行安装的人加进 `operators`。GUI 加的是当前账户，`install.sh` 加 `$SUDO_USER`。
  - 第 4 问：总是常驻，不只在服务管理器下。
  - 第 5 问：在进程内重启。

## 12. 待定的问题

下面标着"本文"的做法都已经按本文定下（2026-12-03）。第 1 问定了：只当叫法，程序名和服务名都不改。第 2、4、7 问里
没有"本文"的那一半还开着：`leave` 现在不通知 controller、不换密钥；令牌只从文件来；Linux 的 GUI 先做 deb/rpm。

1. **名字**：只把"ice3tierd"当作叫法（本文），还是改程序名或服务名？
2. **`leave`**：要不要通知 controller，让它把这个节点标成离开？离开时要不要换一把新密钥？
3. **`down` 的持久化**：重启进程之后还是 `down`（本文，同 Tailscale），还是每次启动都回到运行？
4. **`--join-token-file` 要不要也收环境变量**（容器里常见的写法）？环境变量同一账户下能从 `/proc/<pid>/environ` 读到。
5. **`i3t status` 的退出码**：用 3 表示"Core 在、节点没在运行"（本文），还是只分 0 和 1？
6. **`local.list` 给 admin**（本文）还是 reader？列表里有这台机器上的账户名。
7. **Linux 的 GUI 怎么打包**：只做 deb/rpm（本文推荐），还是也做 AppImage、Flatpak？Flatpak 的沙盒连不了 `/run/i3t/local.sock`，要额外开权限。
8. **`backoff`**：哪些错误算"会自己消失"、该重试（本文：除了缺身份、配置有误之外都算），退避的上限是不是 60 秒。

## 13. 分阶段与验收

开工之前，先在 fork 的 CI 上用 Windows 标准用户把 `\\.\pipe\i3t` 的连接和授权跑一遍。第一阶段的这一种情况还没有测过，而在 Windows 上整个模型都靠它。

### 阶段 A：Core 常驻，命令行只是客户端

- RPC 移到进程级别；第 4.2 节的状态；进程内重启；`backoff`。
- 第 5 节的方法，加上 `local-rpc.md` 第二阶段的 `log` 订阅。
- `run --join-token-file`。
- 命令行：`join`、`set`、`key`、`local`、`hosts`、`tune`、`network status` 改走 RPC；新增 `restart`、`down`、`up`、`leave`；第 6.1 节的报错和退出码；不再打开状态目录。
- `tests/e2e/harness.py` 和 `test_backup.py` 跟着改。
- 验收：
  - 没加入、被吊销、被拒绝、配置有误时，Core 都不退出，`i3t status` 报出对应的状态，退出码是 3。
  - 普通用户列在 `operators` 里就能 `join`、`set`、`restart`，不用 sudo；只在 `readers` 里的调这些被拒；`set` 改不了 `[local]`。
  - `set` 一次改多项只重启一次；`config_error` 时 `set` 修好配置之后回到 `running`。
  - 进程内重启 100 次之后，内存、文件描述符、线程数不上涨。
  - `down` 之后重启进程仍是 `down`；`up` 回到 `running`。
  - `--join-token-file` 只在 `unjoined` 时用；被吊销之后不会自动加入回来。
  - Core 没在运行时，命令行按第 6.1 节报出是哪一种情况，不读写状态目录。
  - 节点起不来（端口被占）时停在 `backoff`，RPC 一直能连；端口空出来之后自己回到 `running`。

### 阶段 B：三个平台的 `i3t service`

- 第 7.1 节的 `install`、`uninstall`、`start`、`stop`、`status`、`logs`。
- `install.sh`、`install.ps1` 改为调用它；Linux、macOS 的命令行改用 root 所有的那份程序。
- 验收：
  - `scripts/test-install.sh` 在 systemd 容器和 macOS 上：装好之后服务在运行、停在 `unjoined`，安装者是 operator；不用 sudo 就能 `join`；`uninstall` 之后没有残留的网卡、防火墙规则和 hosts 区块。
  - Windows CI：管理员 `service install`；标准用户能 `status`、`join`；没加进去的标准用户被拒。
  - 再执行一次 `install` 不动身份。

### 阶段 C：GUI

- 第 7.2、7.3 节的流程。GUI 只依赖 `i3t-model` 和抽出来的客户端那一小块（端点、帧、确认对面是 Core 的连接）。

## 14. 涉及的地方

- `crates/i3t-model/src/local.rs`：新状态、新方法的参数和结果、`wrong_state`。
- `crates/i3t-agent/src/node.rs`：RPC 移出 `run`；`StopError` 改为状态；进程内重启的循环；`backoff`。
- `crates/i3t-agent/src/local/`：服务端能在节点停着时回应；`local.*`；访问规则能在运行中替换。
- `crates/i3t-agent/src/config.rs`：`set` 一次改多项；`down` 的开关。
- `crates/i3t-agent/src/join.rs`：被 Core 调用；`leave`。
- `bins/i3t/src/main.rs`：`run` 的重启循环、`--join-token-file`；各子命令改走 RPC；第 6.1 节的报错；`service` 三个平台。
- `bins/i3t/src/service.rs`：拆成 Windows、systemd、launchd 三份实现。
- `deploy/install.sh`、`deploy/install.ps1`、`deploy/systemd/i3t.service`：变薄，调用 `i3t service install`；包装脚本改为执行 root 所有的那份。
- `tests/e2e/harness.py`、`tests/e2e/test_backup.py`、`scripts/test-install.sh`。
- 文档站：服务模型、`i3t service`、`[local]`、`i3t status` 的退出码。

## 15. crates 的划分

节点的代码按"谁碰得到状态目录"分开。产物仍然是一个程序 `i3t`（第 10 节）。

| crate | 内容 | 依赖 |
|---|---|---|
| `i3t-model`（`local` 模块） | 本机 RPC 的消息、状态、参数和结果 | — |
| `i3t-local` | 客户端一侧：端点在哪里、帧、连上并确认对面是 Core、握手、调用，出的错带类型、不带界面文字。Windows 上两端都要用的几个安全对象小工具也在这里 | `i3t-model` |
| `i3t-cli` | 命令行的前端：连不上时的诊断、各个经 RPC 的命令、状态的样子、`i3t` 的全部文字 | `i3t-local`、`i3t-model`、`i3t-lang` |
| `i3t-agent` | Core：常驻的循环（`daemon`）、本机 RPC 的服务端（`local`）、节点本身 | `i3t-local`（端点和帧）及各层 |
| `bins/i3t` | 一个程序：命令行的定义；`run`、`self-check`、`init` 是 Core 一侧的；`service`、`hosts --apply`、`tune`、`network cleanup`、`network status` 的本机勘查是改机器、看机器的；其余交给 `i3t-cli` | 以上全部，加 `i3t-vnet`、`i3t-underlay` |
| 桌面程序（阶段 C） | GUI 和桌面更新 | `i3t-local`、`i3t-model`、`i3t-lang`、`i3t-update` |

- `i3t-cli` 和桌面程序不依赖 `i3t-agent`：它们打不开状态目录，对节点的操作只能请 Core 去做（原则 2）。
- 改机器的命令要 `i3t-vnet`（网卡、防火墙规则、hosts 区块）和 `i3t-underlay`（内核参数），所以留在 `bins/i3t`，不进 `i3t-cli`。
  它们要的节点那一半（hosts 条目、节点的端口、网卡的状态）经 RPC 问来。
- 客户端用 tokio：Windows 上同步打开的管道句柄读写互相排队，订阅和调用并行不了。桌面程序在后台线程上跑一个运行时。
- 桌面程序（`desktop/`）和别的包在同一个 workspace、同一份 `Cargo.lock` 里，但不在 `default-members` 里：不写包名的
  `cargo build`、`cargo test` 不编它，GUI 框架的几百个依赖、Rust 1.100、Linux 上的图形库只在 `-p i3t-desktop` 时才要。

## 16. 实现（阶段 A）

代码：`crates/i3t-agent/src/daemon.rs`（常驻的循环）、`crates/i3t-agent/src/local/`（服务端，`log.rs` 是日志订阅）、
`crates/i3t-local/`、`crates/i3t-cli/`、`bins/i3t/src/main.rs`。和前面各节不同、或者前面没写到的：

- **进程的结构**（4.1）：主线程上一个单线程的运行时，跑本机 RPC 和看护节点的循环；节点在自己的线程和运行时里，
  每次进程内重启都丢掉重建。问节点的事（`ping`）放到节点的运行时上做，运行时没了就算没问到。
- **看一轮该做什么的顺序**：配置有误（`config_error`）→ 没加入（`unjoined`）→ `down` → controller 的裁决（`revoked`、
  `rejected`）→ 运行。所以没加入时 `down` 只是记下开关，阶段仍是 `unjoined`；加入之后节点停着。
- **静态模式**（`run --static`）：没有 controller，没有 `unjoined`；`join`、`leave` 回 `wrong_state`，说明里写原因。
- **`revoked`、`rejected`** 记在进程里，不落盘：重启进程之后节点再连一次 controller，再被告知一次。`restart` 让它重试；
  `up` 不重试。被吊销过的节点不拿 `--join-token-file` 的令牌加入回来（状态目录里还有加入过的记录）。
- **`--join-token-file`**：连不上 controller 时退避着重试（1 秒起，最长 60 秒）；令牌写法不对、被 controller 拒绝时不再试，
  停在 `unjoined` 等 `i3t join`。读不了文件时记一条错误，Core 照样起来。
- **`backoff`**：节点运行满 30 秒才把下次的间隔放回 1 秒。读状态目录出错（比如 `netmap.json` 坏了）也算在里面。
  Windows 上节点绑得上别的程序占着的端口，那里端口被占不是起不来的原因。
- **`set`**：所有设置现在都要重启才生效，所以节点在运行时 `restarted` 总是 `true`。配置本来就不合法时照样写进去
  （一项一项地修），原来合法的不许改成不合法；不是 TOML 的文件改不了。`can-forward` 照收、什么也不改。
- **`settings`** 多了三项只读的：`port`（`i3t tune` 要）、`down`、`config_path`。**`identity`** 多了 `controller`、
  `network_cidr`、`netmap`（版本、对端数、relay 数）：`i3t status` 开头那一段用它们，不读状态目录。
- **`down`、`leave`** 在节点收拾完之后才回应答，收拾期间阶段是 `restarting`（`requested`）；`set`、`restart`、`up`、`join`
  先回应答再重启。命令行的 `set`、`restart`、`up` 等节点回到 `running` 才返回，停在别的阶段时说它怎么了、以非 0 退出。
- **日志订阅**：只推 Core 自己记下来的级别（配置是 `info` 时要不到 `debug`）。参数 `backlog` 先补发最近若干条（最多 200）。
  每个订阅最多排 64 条没写出去的，落下的丢掉，丢了几条写在下一条的 `dropped` 里。握手的 `caps` 现在是
  `subscribe`、`set`、`join`、`local`、`log`。
- **日志级别**跟着配置走：进程内重启时按新读到的 `[log] level` 调整；`I3T_LOG` 给了的话一直用它。
- **同一个状态目录的第二个 Core**：Unix 上套接字有人在听，直接以错误退出。Windows 上管道被占时（可能是别的程序抢先建的）
  记一条错误、不开本机 RPC、节点照常运行：不能让一个普通用户占住管道名就把节点停掉。
- **连不上时的报错**（6.1）：`i3t service …` 还没有（阶段 B），所以"服务已停止"给的是各平台自己的启动命令
  （`systemctl start i3t`、`launchctl kickstart …`、`Start-Service i3t`），"没有安装"指向安装脚本。套接字路径太长
  （Unix 上约 100 字节）时单独说明。
- **`i3t status`** 正好问在"节点刚自己停下、Core 还没定下阶段"的那一小段时等一下再问（最多 5 秒）。
- **`i3t network status`** 连不上 Core 时照样做本机的勘查：节点被杀掉之后留下的规则就是这时候来查的。
- **`i3t init`**（不在帮助里）：建好状态目录和密钥、打印公钥，和 Core 启动时做的一样。安装的那一层和测试用；
  阶段 B 的 `i3t service install` 第一步就是它。它不是哪个客户端命令的退路。
- **老的状态接口**：`status`、`routes`、`ping` 在本机 RPC 上没有人听时读状态目录里的 `local.json` 去问（只读，读得了
  状态目录的账户才行，地址必须是回环地址）；别的命令这时说"正在运行的是旧版本的节点程序"。
- **安装脚本**（阶段 A 只改到够用，变薄留给阶段 B）：服务装好就启动，没加入时也开着；带了令牌时等 Core 回应之后经它加入，
  已经加入过的先 `leave`；`--no-vnet` 的 `set network off` 也在启动之后经 Core 做。`/usr/local/bin/i3t` 包装脚本：
  别的账户执行除 `run`、`self-check` 之外的命令时用 root 所有的那一份（它们都是 Core 的客户端）；root 的 `join` 先确保服务在运行。
  没有 systemd 的 Linux 上不替人加入：把令牌留在状态目录里，提示用 `i3t run --join-token-file` 启动。
- **第 12 节里还开着的**，现在的做法：`leave` 不通知 controller、不换密钥；`local.list` 要 admin；`status` 的退出码用 3。
- **还没有做的**（阶段 A 之外）：三个平台的 `i3t service`、包装脚本改为总是执行 root 所有的那一份、GUI。
  `service install` 重复执行时只在种子程序不比已装的 Core 旧的时候才覆盖程序（Core 会自己更新，不能被装回旧的）。
  GUI 第一版不做改机器的那几条命令的界面；Linux 上没有 `pkexec` 时不替人调 `sudo`，把要执行的命令给人复制。
- **验收**：`cargo test`（`daemon` 的测试用真的套接字、假的 controller，把第 13 节阶段 A 的各条走了一遍；
  `tests/restarts.rs` 数进程内重启前后打开的文件和线程，平时 20 次，`I3T_TEST_RESTARTS=100` 是 100 次）；
  `tests/e2e`、`scripts/test-install.sh`、`scripts/test-install.ps1` 跟着改了。开工前的那一项（Windows 标准用户连
  `\\.\pipe\i3t`）在 fork 的 CI 上跑过，windows-2022 和 windows-2025 都通过。

## 17. 实现（阶段 B）

代码：`bins/i3t/src/service/`。`mod.rs` 是三个平台共用的流程，`systemd.rs`、`launchd.rs`、`windows.rs` 各一份；
`unix.rs` 是 Linux、macOS 共用的命令行那一份，`place.rs` 以 root 身份放文件，`tail.rs` 是 macOS、Windows 上看日志。
和第 6、7 节不同、或者没写到的：

- **`install` 的顺序**：先问在跑的 Core（版本、虚拟网卡开着没有）→ 机器上的那一半（服务账户、目录、程序、服务的定义）
  → 启动服务，或者有东西换过时重启它 → 等 Core 回应（最多 30 秒，正在停的不算）→ 经 RPC：每个 `--operator`、`--reader`
  做 `local.allow`；`--no-vnet` 时 `set network off`；带令牌时 `join`，加入过的先 `leave`（密钥不变，和以前的安装脚本一样）。
- **不直接写 `config.toml`**（7.1 第 4 步原来写的是"不存在时写初始的配置"）：第一次安装也经 RPC 做。没加入的 Core 没有网卡，
  先起来再关虚拟网卡没有坏处；第一次安装和再装一次走同一条路。
- **不换回旧的**：Core 的程序是什么版本，先问在跑的 Core，问不到时执行装着的那份的 `--version`（最多等 5 秒）。Linux 上
  那份对服务账户可写，所以以服务账户、在新的会话里执行它，root 从不执行它。装着的更新时留着它，说一声；一样新时照样覆盖（修复）。
  root 所有的那一份同样处理。要装回旧版本得先卸载。
- **只在变了时重启**：程序、单元、drop-in、plist 的内容和属主、权限都和要装的一样时不动它们，服务在运行就不重启。所以只为
  加一个 `--operator` 再执行一次 `install` 不打断节点。
- **以 root 往服务账户的目录里放文件**（Linux 的 `/var/lib/i3t/bin`）：只经目录的文件描述符做，新建用
  `O_CREAT | O_EXCL | O_NOFOLLOW`，换上用 `renameat`；已有的文件从不改属主和权限（它可能是硬链接），要改就整个换掉。
  代替了以前脚本里"以服务账户执行 `cp`"的做法。系统的目录（`/etc/systemd/system`、`/usr/local/bin`、polkit 的规则目录）
  不改它们的属主和权限：别的软件也用它们（Intel 的 Mac 上 Homebrew 把 `/usr/local/bin` 给了用户）。
- **单元和 polkit 规则**编进程序里，就是 `deploy/systemd/i3t.service`、`deploy/polkit/50-i3t-resolved.rules` 原样。CI 里
  "脚本里的副本和 `deploy/` 一致"那一项只剩 controller 的单元。noexec 时的 `bin-dir.conf`、SELinux 的 `bin_t` 和以前的脚本一样。
- **虚拟网卡的 drop-in**（`no-vnet.conf`）：`--no-vnet` 时写；没给时跟着在跑的 Core 的设置（开着就删掉它，关着就写），
  问不到时保持原样。7.1 说的"设置里打开了、服务却没有能力时 Core 停在 `backoff` 并提示重装"没有做：Core 照旧报虚拟网卡建不了。
- **`/usr/local/bin/i3t`** 是指向 root 所有那一份的符号链接，不再是包装脚本（6.3）。包装脚本做过的另一件事搬进了程序：
  `i3t run` 用的是系统服务的状态目录、服务装着、父进程不是 1（不是 systemd、launchd 拉起来的）时拒绝，指向
  `sudo i3t service start`；三个平台一样（Windows 上看 `--service`，原来就有）。检查在打开状态目录之前，root 不会在服务账户的
  目录里留下自己的文件。
- **`install.sh` 加的 operator** 是执行脚本的账户：`sudo` 下是 `SUDO_USER`，`doas` 下是 `DOAS_USER`，root 自己不加。
  `install.ps1` 不加人：以管理员身份运行的终端本来就是 admin。
- **Windows**：`install` 把自己和旁边的 `wintun.dll`、许可文件复制进 `%ProgramFiles%\ice3tier`，内容变了才复制，复制前停下服务。
  状态目录由 `StateDir::open` 检查或者建出，规则和 Core 自己的一样（不信任的属主、重解析点都拒绝），代替了 `install.ps1`
  里的 `EnsureSecureStateDirectory`。机器的 PATH、卸载之后删安装目录、`I3T_PURGE` 删状态目录仍在 `install.ps1` 里：
  正在执行的程序删不掉自己，状态目录沿用脚本里先查属主和访问控制再删的那一段。"是不是管理员"按能不能在 SCM 里登记服务判断。
- **macOS**：程序或者 plist 换过时先卸下（`bootout`），等进程和 launchd 里的记录都没了再装载。`stop` 就是卸下：装载着的
  守护进程停了会被 launchd 拉起来。`start` 是装载，已经装载着就 `kickstart`。
- **`uninstall`**：停下服务、删掉定义 → `network cleanup` 和去掉 `hosts --apply` 写的区块（在这个进程里做）→ 删程序 →
  `--purge` 删状态目录（Linux 上还有 `/opt/i3t`，macOS 上还有日志）。`install.sh --uninstall` 先执行 root 所有那一份的
  `service uninstall`，它不在、太旧（没有 `service`）或者失败时，退回脚本里原来的步骤。
- **`status`**：退出码 0 是在运行，3 是没在运行（停着或者没装）。systemd 报启动的时刻和重启的次数，launchd 报重启的次数，
  SCM 只有进程号和退出码。
- **`logs`**：Linux 上执行 `journalctl -u i3t`，谁能看由 journald 定（root、`adm`、`systemd-journal` 组）。macOS、Windows
  读日志文件，`-f` 时每半秒看一次，文件变短了（被轮转、被清空）就从头读新的。macOS 的 `/var/log/i3t.log` 一直是 0644
  （newsyslog 的配置），这次没有改。
- **连不上时的报错**改成 6.1 原来写的：`sudo i3t service start`、`sudo i3t service install`、`sudo i3t service logs`
  （Windows 上不带 `sudo`）。
- **没有 systemd 的 Linux**：`service install` 报错；`install.sh` 照旧把程序装到 `/usr/local/bin/i3t`，提示用自己的 init 运行
  `i3t run --join-token-file`。
- **验收**：
  - `scripts/test-install.sh`（systemd 容器里跑过，macOS 靠 CI）：装好之后服务在运行、停在 `unjoined`；执行安装的账户不用
    `sudo` 就能 `status`、`join`；`i3t service stop / start / status / logs`；再装一次进程号、密钥都不变；卸载之后没有虚拟网卡、
    `nft` 里没有 `i3t` 的表、`/etc/hosts` 里没有区块；`/usr/local/bin/i3t` 指向 root 所有的那一份，服务账户可写的那一份
    没有被任何 `sudo i3t …` 执行过。
  - `scripts/test-install.ps1`：没列进 `[local]` 的标准用户被拒；列成 operator 之后不提权就能 `status`、`restart`，
    `join` 时报的是令牌不对而不是没有权限；`i3t service stop / start / status / logs`；再装一次服务的进程、密钥都不变。
- **还没有做的**：上面说的 `backoff` 里提示重装；`install` 的降级开关。GUI 见第 18 节。


## 18. 实现（阶段 C）

代码：`desktop/`（包名 `i3t-desktop`，要点名才编，见第 15 节）。`core.rs` 在后台线程上和 Core 说话，`service.rs` 问服务管理器、提权执行
随附的 `i3t`，`window.rs` 是窗口，`tray.rs` 是菜单栏图标，`texts.rs` 取界面文字（`desktop/locales/` 下每种语言一个 Fluent 文件），
`settings.rs` 记着选的语言。和第 7.2、7.3 节不同、或者没写到的：

- **样子**：照 Tailscale 的 macOS App，只做它的菜单栏图标和一个小窗口，不做侧边栏、设备详情、设置页。
  - 菜单栏菜单：第一行是现在怎么样，然后是连接 / 断开、本机、"网络设备"子菜单（点一下复制地址）、打开窗口、退出。
    只在内容变了时重建菜单，延迟不放进去：菜单开着时换掉它会闪。
  - 窗口：顶上是状态和连接开关（`up` / `down`）；节点在运行时是本机和网络里的设备（直连 / 中继 / 不通、延迟，点一行复制
    地址）；不在运行时是下一步该做的那一件事：安装服务、启动服务、把我加进来、加入网络、重新读取配置、立即重试。
    底下是版本，和不常用的"离开网络…"、"卸载服务…"，都先弹系统的确认框；最右边是语言菜单（地球图标）。
  - 菜单栏图标是 ice3tier 的标志，三块冰叠成"品"字（`desktop/assets/logo.svg`），冰块是 Noto Emoji 的 🧊（Apache-2.0），
    用 resvg 画成位图。连上了是原色的，没连上是灰的、淡一些。macOS 上画成 18 点、两倍像素，不是模板图（系统自带的
    Apple 表情不能随程序分发）。
- **语言**（#110）：
  - 文字在 `desktop/locales/<BCP 47 标记>.ftl`（Fluent），`build.rs` 构建时把目录里的文件都编进程序，加一种语言只放一个文件。
    现在有简体中文、英文、日文。以简体中文为准：代码里用 `t!("键", 变量 = 值)`，键不在 `zh-CN.ftl` 里、变量对不上时
    编译不过（`build.rs` 记下每条消息用到的变量，`t!` 在编译时对照）；别的语言少了、多了键，用了简体中文那条没有的
    变量，测试不过。不要 Fluent 默认的双向隔离符。万一运行时某种语言缺了一条，用英文的。
  - 窗口底下和菜单栏菜单里各有一个语言菜单："跟随系统"加上每种语言（用它自己的文字写名字）。Linux 上只有窗口里的。
  - 选择记在用户的配置目录里：macOS `~/Library/Application Support/ice3tier/desktop.json`，Windows
    `%APPDATA%\ice3tier\desktop.json`，Linux `$XDG_CONFIG_HOME/ice3tier/desktop.json`。一个 JSON 对象，`language` 是标记，
    没有这一项是跟随系统；改的时候留着不认识的键。每次存都在同一个目录里独占新建一个临时文件，落盘后原子地换上去：
    同时开着的几个桌面程序一起存，各写各的，最后换上去的那一份赢。Windows 上目标正被别人打开、替换时，读和换会暂时被拒绝
    （`ERROR_ACCESS_DENIED`），稍等再试，最多一秒多。记不下来时这次照样换，说一句。
  - 跟随系统：检测的顺序和命令行一样（`I3T_LANG`、`LC_ALL`/`LC_MESSAGES`/`LANG`、系统设置），拿原始的标记
    （`i3t_lang::detected_tag`）去配有的语言：先找完全一样的，再只比主语言，所以 `ja_JP` 是日文、`zh_TW` 是简体中文，
    都不像时用英文。
  - 换了语言：窗口和菜单栏菜单马上重画；和 Core 重新握手，之后 Core 回的说明是新语言；macOS 上提权时经 `I3T_LANG` 传给
    `i3t` 的也跟着换。Core 和命令行只会中英两种，选了日文时它们说英文。
- **轮询，不订阅**：连上之后每 1.5 秒问一次 `state`、`identity`，节点在运行时再问 `status`（取 `routes`）。一样的结果不交给
  界面。连不上时每 2 秒再试；Core 重启、换了程序，下一轮重新连上就是。界面放掉发请求的一头，后台线程就结束：它给自己
  发"马上再问"用的是弱的一头。结果一直一样时什么也不交，靠交的时候失败是发现不了界面没了的。结束时不等还在做的提权。
- **连不上时**按第 6.1 节分：系统服务的端点上没人在听时问服务管理器（规则和 `i3t service status` 一样，桌面程序里另写了
  一份只分"没装、停着、在运行"的）。服务管理器说不清时也给"安装服务"：再装一次本来就是修复。`--state-dir` 指定的节点
  （开发时用）没人在听时只说端点，不给安装、启动。
- **提权**（第 7.2 节第 3 步）：
  - macOS：`osascript` 的 `do shell script … with administrator privileges`，每个参数用 `quoted form of` 括起来，对话框上写
    为什么；`I3T_LANG` 跟着传过去，`i3t` 的报错和桌面程序说同一种语言。取消（-128）什么也不说，失败时显示命令自己的报错。
    没用 Authorization Services：能执行程序的 `AuthorizationExecuteWithPrivileges` 早就弃用了。
  - Linux：`pkexec`；对话框被关掉（126）当作取消。没有 `pkexec` 时显示要在终端里执行的 `sudo …`（第 16 节）。
  - Windows：`ShellExecuteExW` 的 `runas`，等它退出。看不到它的输出，失败时只有退出码。所以种子旁边没有 `wintun.dll`
    时不提权安装，先说缺了什么：`i3t service install` 缺它时只在提权的窗口里警告一句，照样装上，装好的节点没有虚拟网卡，
    窗口上却是"已连接"。装完再看一眼 `%ProgramFiles%\ice3tier`，那里没有也说。
  - 账户：Unix 上是账户名；Windows 上写 SID，域账户、微软账户都不会认错。
  - 种子是和桌面程序在同一个目录里的 `i3t`（macOS 上是 `ice3tier.app/Contents/MacOS/i3t`）。没有核对它的签名（第 8 节）。
    做完马上重新连。
- **只能看的账户**（reader）：开关和按钮都是灰的，窗口里说一句；菜单栏菜单里的连接 / 断开也是灰的。输入框里按回车和点
  "加入"走同一处，也不发。
- **离开网络**只在 Core 收得下 `leave` 的阶段有：运行、停着、退避、被吊销、被拒绝。配置有误、正在起来、重启、注册、停止时
  节点还记着网络和 controller，Core 却一定拒绝。静态模式（`identity.controller` 是空的）没有。
- **注册令牌**在 Core 回答 `join` 成功之后从输入框里清掉：它只能用一次，已经用掉了。没成时留着，改一改再试（同一把公钥、也就是
  同一个状态目录里的身份拿同一个令牌重试，controller 认得出来，不算第二次）。不按"加入过网络"来清：被吊销、被拒绝的节点还记着原来的网络。
- **退避**页上"几秒后自动重试"由窗口自己每半秒重画：后台只在 Core 的回答变了时才交来更新，退避时每次都一样。
- **Linux 上没有菜单栏图标**：托盘要 GTK 的事件循环，和 GPUI 的不是一个。关掉窗口程序就退出；macOS、Windows 上关掉窗口
  程序还在菜单栏里，再打开 App 或者点菜单里的"打开"回到窗口。
  - macOS 上再打开 App，系统交给在运行的那个（`on_reopen`），不起第二个进程。
  - Windows 上系统会再起一个进程（`desktop/src/instance.rs`）。先起来的那个建两个有名字的事件（叫醒、回答）和一小块写着
    自己进程号的共享内存（`Local\…`，名字里带着端点），等着叫醒。后起来的看到共享内存已经在了：只准许那个进程号把窗口
    放到最前面，叫醒它，等它打开窗口之后回答，再退出。等不到回答（它正在退出）就过一会儿重来，一直等不到就照常启动。
    这几个对象只给这个账户、完整性级别标成"中"：以管理员身份运行的那个建的，普通启动的也触发得了。
- **第 7.3 节**：Windows 卸载程序里那一问属于安装包，没有做；"卸载服务…"在窗口底下，三个平台都有。
- **Core 的一处修正**：`join` 失败时"不是注册令牌"的说明原来用 Core 自己的语言写，现在按这条连接握手时要的语言（桌面程序
  跟着 macOS 的语言，launchd 拉起来的 Core 不跟）。controller 的拒绝是它写的，照旧原样转过去。
- **打包**：`scripts/build-desktop-macos.sh` 在 macOS 上编出桌面程序和 `i3t`，打成 `ice3tier.app`（`LSUIElement`，ad-hoc 签名）。
  - 程序在哪里问 cargo 自己（`--message-format=json` 里程序那一行的 `executable`）：设了 `CARGO_TARGET_DIR`、
    `CARGO_BUILD_TARGET` 时都不在 `target/release`。配置了几个 `build.target` 时同一个程序有几份，停下，要用
    `CARGO_BUILD_TARGET` 选一个。
  - 应用图标是 `desktop/assets/app-icon.svg`（深蓝圆角方块上的同一个标志），打包时用系统自带的 `sips` 画成各种大小、
    `iconutil` 合成 `Contents/Resources/ice3tier.icns`，`Info.plist` 的 `CFBundleIconFile` 指着它。仓库里不放画好的图片。
  - 许可证放在 `Contents/Resources`：ice3tier 自己的两份，和图标里冰块的 `LICENSE-noto-emoji`（Apache-2.0 要求随分发附上）。
  - 发布流程（`release.yml`）在 macOS、Windows 上各发一个 `i3t-desktop-<平台>.zip`，签进清单的 `files`：
    - macOS：`scripts/package-desktop-macos.sh` 把发布用的 dist 档位编出的桌面程序和 i3t 打成 App（打包从
      `build-desktop-macos.sh` 里拆出来，平时那个先编再调它），`ditto` 压成 zip。
    - Windows：`ice3tier.exe`（桌面程序改个名字）、`i3t.exe`、`wintun.dll` 和许可证平铺在 zip 里。
    - 包里的 `i3t` 就是单独发布的那个节点程序。桌面程序另起一次 cargo 编：和节点程序一起编的话，cargo 会把桌面程序要的
      依赖特性合进节点程序。macOS 上签 App 时种子跟着重签（x86_64 的节点程序本来没有签名，不签过不了 App 的签名校验），
      所以和单独发布的那个只差签名。冒烟时核对种子：Windows 上逐字节一样，macOS 上 Mach-O 的 `LC_UUID` 一样；还核对
      两个程序的架构、Windows 上桌面程序是图形程序，macOS 上验 App 的签名、只链接系统的库。
    - Linux 上不发：怎么打包还没定（第 8 节倾向 deb/rpm，种子放在 root 所有的地方）。dmg、安装程序、Developer ID 签名和公证、
      Authenticode 也还没有做。
- **桌面更新**（`desktop/src/update.rs`）由正式版发布流程为 macOS 和 Windows 开启 `desktop-auto-update`。普通构建、本机打包、预发布版、未打包的可执行文件和 `--state-dir` 跳过检查和安装。
  - 启动时、每隔 6 小时或从托盘菜单触发。和 controller 共用 `i3t_update::release`，直接取项目正式版的清单与签名。即使节点服务没装也能更新。
  - `TrustedKeys::compiled_in()` 验签通过后才比较版本。只接受更高的正式版，从 `files` 中精确匹配 `i3t-desktop-<平台>.zip`，按签过名的版本取包并核对长度和 SHA-256。
  - 下载至安装目录下的 `.ice3tier-updates`，原子写入含签名清单的 `state.json`。待安装时继续检查，只有完整的更高版本才能替换待安装包。登录或服务操作期间禁用重启按钮。
  - 重启时原程序先消费待安装记录，离线复验清单和 ZIP，只解出约定的文件。候选进程处理窗口首帧并持续运行一秒后回报自身版本。45 秒内没有确认、启动失败或提交失败就回到上一版。同一失败版本只允许手动重试，后续新版仍会自动检查。
  - macOS 直接解析 Info.plist 核对应用标识、程序名和版本，并用 codesign 验证整个 App。候选程序成功后一次交换两个 App 目录。
  - Windows 保持原来的 `ice3tier.exe` 入口及其配套文件，确认后原子更新 `active` 清单。每次从本地验证并解出完整包，子进程使用同目录下的种子和 DLL，退出时由启动程序清理临时目录。启动前还会回收上次异常退出留下的 `trial-*` 目录。只清理符合发布包布局且所有文件均未被使用的目录，跳过重解析点和含未知文件的目录。新版本启动失败时优先尝试上一个已确认版本，最后可直接运行原入口内的 GUI。
  - 全程使用当前账户权限，已安装的 Core、系统命令行和节点状态目录都不改动。
- **验收**：
  - `cargo test -p i3t-desktop live_signed_release -- --ignored --nocapture` 从项目发布源下载真实安装包，在临时目录验证下载与解包，macOS 还会交换并再次验签。不启动真实 GUI。
  - `cargo test -p i3t-desktop`：界面的测试在 GPUI 的无头窗口里点按钮，看发给后台的是不是对的那件事：
    没装时"安装服务"、停着时"启动服务"、被拒时"把我加进来"、输入令牌之后"加入"、回车也是（Core 回答成功之后输入框清空，被吊销的
    节点加入没成时令牌留着）、运行时的开关是 `down`、停着时的按钮是 `up`；只能看的账户点了、按回车什么也不发；静态模式、
    Core 收不下 `leave` 的阶段没有"离开网络"；退避时窗口按时重画，不退避了就停；在语言菜单里用键盘选日文，界面、输入框的
    提示换成日文，选择记进设置文件，后台收到重新握手的请求。
  - 文字：每个 `.ftl` 都解析得了、没有重复的键；每种语言的键和简体中文一样；译文不用简体中文那条没有的变量；变量两边
    没有隔离符；缺的一条退回英文；系统的标记配到最像的语言。
  - 不开窗口的：界面放掉通道后后台线程结束；种子旁边缺 `wintun.dll` 时（Windows）不提权；Windows 上第二个启动的叫醒第一个、
    等它回答再退出，第一个不回答时照常启动，第一个写着自己的进程号；Windows 上问服务管理器一个没有的服务，答"没装"；
    给 `ShellExecuteExW` 的字符串只在结尾有一个 0。
  - 两个默认不跑的测试对真的 Core：`I3T_DESKTOP_TEST_STATE_DIR` 指一个在运行的节点，看到它在运行、让它停下再运行；
    `I3T_DESKTOP_TEST_UNJOINED_DIR` 指一个没加入的节点，写法不对的令牌，Core 的说明回到界面。
  - CI 的 `desktop app` 任务在三个平台上做 clippy、测试（格式和别的包一起在 `cargo fmt --all` 里查）。
  - 在 macOS 上对着 `run --static` 的节点、没加入的节点、端口被占的节点、配置有误的节点、没有节点看过窗口（`--features
    snapshot` 加 `I3T_DESKTOP_SNAPSHOT=<文件>` 把窗口离屏渲染成 PNG，不用系统的截屏权限）。
  - 没有在真机上走过的：提权安装、启动、卸载服务、把我加进来（要管理员密码）；Windows、Linux 的窗口没有亲眼看过，只有 CI。
