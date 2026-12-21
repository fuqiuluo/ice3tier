# 节点本机 RPC（SPEC 草案）

状态：草案，待讨论。第一阶段已按本文实现（分支 `feat/local-rpc-issue-102`），实现时定下的细节和与初稿不同的地方见第 13 节。合并之前以 issue 里的结论为准。

[`core-service.md`](core-service.md)（Core 常驻、命令行和 GUI 都是客户端）改动了本文第 6.5、6.7、6.8、7.3、8、10、11 节，列在那篇的第 11 节。两篇不一致的地方以那篇为准。

下文的 **Core** 指正在运行的节点进程（`i3t run`，通常由系统服务拉起）；**客户端**指连上来的程序：以后的桌面 GUI，以及 `i3t status`、`i3t routes`、`i3t ping` 这些命令。

## 1. 背景

想给 Windows、Linux、macOS 做一个简易 GUI。做法参考 Clash Verge Rev：GUI 和内核是两个进程，GUI 以普通用户运行、从不提权，干活的内核由系统服务以特权运行，两边经本机 IPC 说话。

ice3tier 的节点已经能装成系统服务（Linux 上是 systemd，macOS 上是 launchd，Windows 上是 SCM，见 `deploy/install.sh`、`deploy/install.ps1`、`bins/i3t/src/service.rs`），所以不需要 Clash Verge Rev 那样单独的服务进程，GUI 加 Core 两个进程就够了。缺的是两者之间的接口。

现在的本机接口（`crates/i3t-agent/src/local.rs`）：

- 回环地址上一个系统挑的端口，加每次启动生成的随机令牌，两者写进状态目录的 `local.json`。
- 只有两个 `GET`：`/status`（`LiveStatus`）和 `/ping`。每条连接一个请求，回完就关。
- 状态目录只有属主能进（Unix 上 0700；Windows 上 SYSTEM 和 Administrators），所以能问状态的只有 root、服务账户、提权的管理员。普通用户连 `i3t status` 都要 `sudo` 或管理员终端，GUI 更读不到令牌。
- 加入网络（`i3t join`）和改设置（`i3t set`）是命令行直接写状态目录，同样要提权。
- 尚未加入网络时 `i3t run` 直接退出（`StopError::NotJoined`，退出码 78），服务就此停下。所以就算有了接口，GUI 也没有对象可以让它"加入网络"。

## 2. 目标

1. 经过授权的普通用户不提权就能看节点状态、`ping` 对端、订阅状态的变化。
2. 经过授权的普通用户不提权就能加入网络、改本机设置、重启节点（第二、三阶段）。
3. GUI 和 Core 的版本可以不同。Core 会自己更新，GUI 不会。
4. 节点程序不增加重量级依赖。
5. 命令行和 GUI 用同一个接口。

## 3. 不做的

- 远程访问：只在本机，不经网络。
- 替代管理 API：网络、分组、规则、代理这些仍然在 controller 上管（WebUI、`i3tctl`）。本机 RPC 只管这一台节点自己。
- GUI 本身的实现。
- `/metrics` 不变，仍然是给 Prometheus 抓的 HTTP。

## 4. 总览

- 一条本机长连接。Unix 上是 Unix 域套接字，Windows 上是命名管道（第 5 节）。
- 连接上的每条消息是一帧：**4 字节大端长度 + 一个 JSON 对象**，对象里的 `type` 字段说明是哪一种消息。和节点与 controller 之间的帧格式一样（`i3t-model::control`），不引入 gRPC、JSON-RPC 之类的框架。
- 三种交互：握手（`hello` / `welcome`）、请求与应答（`call` / `result` / `error`）、订阅与推送（`subscribe` / `event`）。
- 消息类型放在 `i3t-model` 的新模块 `local` 里。和 `i3t-model` 其它模块一样，那是 Core 和客户端共同遵守的约定，兼容规则也一样：新增字段带 `#[serde(default)]`，接收方忽略不认识的字段。
- Core 按操作系统报告的对端身份决定这条连接能做什么（第 7 节）。不再靠"谁能读到令牌文件"。

为什么不用现在的"回环端口 + 令牌"来承载：

- 令牌只能说明"读到过这个文件"，分不出是谁在调用，没法按人给不同的权限，也没法在日志里记是谁做的。
- 要让普通用户读到令牌，就得在每个平台上给令牌文件单独管访问控制。把令牌复制出去以后，拿到的人就都一样了。
- Unix 套接字的 `SO_PEERCRED` / `getpeereid` 和命名管道的客户端令牌，都是内核给的身份，伪造不了。tokio 自带 `UnixListener` 和 `named_pipe`，不需要新依赖。`local.rs` 当初选回环端口是为了三个平台一份代码；改用套接字以后，协议和处理仍然是一份代码，只有监听和取对端身份这两小块按平台分开写。

## 5. 传输与端点

### 5.1 端点在哪里

| 情况 | Linux | macOS | Windows |
|---|---|---|---|
| 系统服务（状态目录是 `/var/lib/i3t` 或 `%ProgramData%\i3t`） | `/run/i3t/local.sock` | `/var/run/i3t/local.sock` | `\\.\pipe\i3t` |
| 其它状态目录（终端里以普通用户运行、测试） | `<状态目录>/local.sock` | `<状态目录>/local.sock` | `\\.\pipe\i3t-<状态目录绝对路径的 SHA-256 前 16 个十六进制字符>` |

- 判断"是不是系统服务"用 `bins/i3t/src/main.rs` 里已有的 `system_state_dir()`：状态目录就是它。
- Linux 上 `/run/i3t` 是 systemd 单元里 `RuntimeDirectory=i3t` 建的，属主是服务用户，别人只能进、不能写。macOS 上由 Core（root）建 `/var/run/i3t`，0755，属主 root；已经存在但属主不是 root 或者别人能写的，就不用它、记一条错误（和状态目录的检查一样）。
- 其它状态目录下的套接字放在状态目录里。状态目录是 0700，所以只有运行节点的那个用户连得上，和现在一样。
- Unix 套接字的路径有长度上限（macOS 104 字节，Linux 108 字节）。超了就报错，提示换一个短一点的状态目录。
- 客户端用同样的规则从状态目录推出端点：`i3t --state-dir X status` 问的就是 X 那个节点。GUI 默认问系统服务那个。
- Core 退出时删掉 Unix 套接字文件；启动时发现残留的同名文件，先确认没有人在听，再删掉重建。

### 5.2 操作系统层面的权限

谁能连上来由 Core 在握手时决定（第 7 节），操作系统层面放宽，只防冒充：

- **Unix**：套接字文件 0666。放它的目录只有 Core 的账户能写，别人建不了同名文件。
- **Windows**：管道的访问控制给 SYSTEM、Administrators 和 Core 自己的账户完全控制；给 Authenticated Users 读写，但不给"新建管道实例"（`FILE_CREATE_PIPE_INSTANCE`）。第一个实例用 `FILE_FLAG_FIRST_PIPE_INSTANCE` 建（tokio 的 `ServerOptions::first_pipe_instance(true)`）：别人抢先建了同名管道时 Core 建不出来，记一条错误。
- 其它状态目录的 Windows 管道只给当前账户、SYSTEM 和 Administrators。

### 5.3 客户端确认对面是 Core

第三阶段会经这条连接传入网令牌，客户端在发任何东西之前都要先确认对面是 Core：

- **Unix**：客户端一侧取对端身份（Linux `SO_PEERCRED`，macOS `getpeereid`）。对面要是 root、自己，或者状态目录的属主（系统服务是 `/var/lib/i3t` 的属主，也就是服务账户）。
- **Windows**：看管道的属主（`GetSecurityInfo`）。Core 建管道时明确写上属主：以 SYSTEM 运行时是 SYSTEM，提权的管理员是 Administrators，否则是当前账户。系统服务的管道要求属主是 SYSTEM 或 Administrators；其它状态目录还可以是自己。普通用户建不出属主是这两者的对象，所以抢先建了同名管道的冒充不了 Core。不用 `GetNamedPipeServerProcessId` 去开服务端进程的令牌：普通用户一般打不开 SYSTEM 进程的令牌。客户端打开管道时只给"识别"级别的模拟权限（`SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION`），冒充的服务端拿不到客户端的身份去做别的事；要的权限是 `GENERIC_READ | FILE_WRITE_DATA`，不要 `GENERIC_WRITE`：它含 `FILE_APPEND_DATA`，对管道来说就是 Core 不给普通用户的"新建实例"。

## 6. 协议

### 6.1 帧

- 4 字节大端长度（不含它自己），后面是 UTF-8 的 JSON 对象。
- 客户端发给 Core 的一帧最长 64 KiB。请求都很小，这样一个客户端撑不大 Core 的内存。
- Core 发给客户端的一帧最长 `i3t_model::control::MAX_FRAME_LEN`（16 MiB）。上千个对端时 `LiveStatus` 也有几百 KB。
- 长度超限就断开连接。长度合法、内容不是 JSON 对象或者缺 `type` 的，回 `error`（`code` 为 `bad_frame`，没有 `id`），连接继续可用。

### 6.2 一条连接的过程

1. 客户端连上之后 5 秒内发 `hello`，否则 Core 断开。第一条不是 `hello` 的，回 `refused`（`bad_request`）后断开。
2. Core 回 `welcome`，或者回 `refused` 后断开（没有权限、接口版本不兼容）。
3. 之后客户端可以连着发多个 `call`、`subscribe`，不用等前一个的应答。Core 的应答可以不按顺序到，客户端按 `id` 对上。
4. Core 正常停止或者要重启时（停服务、更新完、`restart`），先给每条连接发 `bye`，再断开。
5. 任何一方都可以随时断开。断开时这条连接上的订阅一并取消。

### 6.3 版本与能力

- `api` 是一个整数，现在是 `1`。只有不兼容的改动才加一。
- `caps` 是 Core 支持的可选功能列表，比如 `"set"`、`"join"`、`"log"`。客户端按能力判断能用什么，不按 Core 的版本号判断。
- Core 收到 `api` 比自己新的 `hello` 时，用自己的 `api` 回 `refused`（`code` 为 `api_mismatch`），客户端提示"节点版本过旧"。客户端遇到 `api` 比自己新的 Core 也一样提示。
- 不认识的消息 `type` 回 `error`（`code` 为 `unknown_message`）；不认识的方法、订阅主题回 `error`（`unknown_method`、`unknown_topic`）。连接都继续可用。

### 6.4 消息

客户端发给 Core 的：

```jsonc
{"type": "hello", "api": 1, "client": "i3t-gui/0.1.0", "lang": "zh"}   // lang 可选：错误说明用哪种语言
{"type": "call", "id": 1, "method": "status"}
{"type": "call", "id": 2, "method": "ping", "params": {"peer": "nas", "count": 4}}
{"type": "subscribe", "id": 3, "topic": "status", "params": {"interval_ms": 1000}}
{"type": "unsubscribe", "id": 3}
```

Core 发给客户端的：

```jsonc
{"type": "welcome", "api": 1, "version": "0.1.30", "caps": ["subscribe"], "role": "reader",
 "state": {"state": "running"}, "supervisor": "systemd"}            // supervisor：systemd、launchd、scm，或 null（终端里运行）
{"type": "refused", "code": "unauthorized", "message": "……"}
{"type": "result", "id": 1, "value": { /* LiveStatus */ }}
{"type": "error", "id": 2, "code": "bad_request", "message": "……"}
{"type": "event", "id": 3, "topic": "status", "value": { /* LiveStatus */ }}
{"type": "bye", "reason": "restarting"}                             // stopping、restarting
```

- `id` 由客户端选，在一条连接上唯一，`call` 和 `subscribe` 共用一个编号空间。用了一个还没结束的 `id`，回 `error`（`bad_request`）。
- `message` 是给人看的说明，按 `hello` 里的 `lang` 写（`i3t-lang` 支持的语言），没给就按 Core 所在系统的语言。客户端判断用 `code`，不要解析 `message`。

### 6.5 方法

| 方法 | 需要的角色 | 参数 | 结果 | 阶段 |
|---|---|---|---|---|
| `status` | reader | 无 | `LiveStatus`，JSON 和现在 `/status` 的一样 | 一 |
| `ping` | reader | `peer`，`count`（1 到 `ping::MAX_COUNT`，默认 5） | `PingReport`，和现在 `/ping` 的一样：找不到对端、是自己、访问规则不允许都写在它的 `outcome` 里，不回 `error` | 一 |
| `state` | reader | 无 | `CoreState`（6.7） | 一 |
| `settings` | reader | 无 | `i3t set` 能改的每一项现在的值 | 二 |
| `set` | operator | `setting`，`value`，和 `i3t set` 的写法、校验相同 | `{"restart_required": true}` | 二 |
| `restart` | operator | 无 | 先回 `result`，再发 `bye`（`restarting`），以退出码 75 退出，由服务管理器拉起 | 二 |
| `join` | operator | `token`，`can_relay`，`can_exit` | `{"network", "node", "fqdn", "virtual_ip"}` | 三 |

- `set` 不能改 `[local]`（7.3）：经 RPC 不能改 RPC 自己的权限。
- `restart` 只在 `supervisor` 不是 `null` 时可用；否则回 `error`（`unsupervised`），因为没有人会把进程拉起来。
- `join` 只在 `unjoined`、`revoked`、`rejected` 状态下可用（第 8 节）。浏览器注册结果待确认期间，`join` 和 `leave` 返回 `enroll_pending`。令牌不进日志，也不出现在任何错误说明里。
- 这些不经 RPC，仍然是要提权的命令行：`hosts --apply`、`tune --apply`、`network cleanup`、`service install` / `uninstall`。它们改的是系统设置，不是节点自己的状态。

### 6.6 订阅主题

| 主题 | 需要的角色 | 参数 | 推送的内容 | 阶段 |
|---|---|---|---|---|
| `status` | reader | `interval_ms`（500 到 60000，默认 1000） | `LiveStatus` 快照 | 一 |
| `state` | reader | 无 | `CoreState`，变化时推 | 一 |
| `log` | operator | `level`（默认 `info`） | `{"at", "level", "target", "message"}` | 二 |

- 订阅后立即推一次当前值，之后按间隔或者变化时推。
- `status` 推的是整份快照。客户端读得慢时，还没写出去的旧快照直接换成新的，不排队。
- `log` 有上限（比如每条连接 1024 条）。超了就丢，下一条带上 `"dropped": <丢了几条>`。日志里有出口替别人连的目标地址，所以要 operator。
- `log` 订阅时可以先补发最近若干条（比如 200 条），GUI 打开日志页就有内容。这一条是可选的。

### 6.7 `CoreState`

```jsonc
{"state": "running"}
{"state": "stopping"}
{"state": "restarting", "reason": "update"}   // update、settings、requested
{"state": "unjoined"}                         // 第三阶段起
{"state": "revoked"}                          // 第三阶段起
{"state": "rejected"}                         // 第三阶段起
```

第一、二阶段只有前三种：别的情况下 Core 照旧退出，客户端连不上，按"节点没有在运行"显示，具体原因 GUI 再去问服务管理器。

### 6.8 错误码

| `code` | 意思 |
|---|---|
| `bad_frame` | 帧的内容不是带 `type` 的 JSON 对象 |
| `bad_request` | 参数不对、`id` 重复 |
| `unknown_message` / `unknown_method` / `unknown_topic` | 不认识 |
| `unauthorized` | 角色不够（`refused` 里表示连接被拒绝） |
| `api_mismatch` | 接口版本不兼容（只出现在 `refused` 里） |
| `busy` | 连接数超限（只出现在 `refused` 里） |
| `not_running` | 节点不在 `running` 状态，这个方法用不了（比如 `unjoined` 时调 `status`） |
| `already_joined` | 已经加入了网络 |
| `unsupervised` | 没有服务管理器，`restart` 用不了 |
| `invalid_token` / `enroll_failed` | 入网令牌不对 / controller 拒绝或连不上 |
| `enroll_aborted` | 浏览器注册确定未完成，客户端可收回这份申请 |
| `enroll_pending` | Core 正在核实原注册，暂停新的加入和离开，详见[浏览器入网](browser-enrollment.md) |
| `internal` | Core 自己出错 |

### 6.9 一次会话的例子

```text
C → {"type":"hello","api":1,"client":"i3t-gui/0.1.0","lang":"zh"}
S → {"type":"welcome","api":1,"version":"0.1.30","caps":["subscribe"],"role":"reader","state":{"state":"running"},"supervisor":"systemd"}
C → {"type":"subscribe","id":1,"topic":"status","params":{"interval_ms":1000}}
S → {"type":"event","id":1,"topic":"status","value":{...}}
C → {"type":"call","id":2,"method":"ping","params":{"peer":"nas","count":4}}
S → {"type":"event","id":1,"topic":"status","value":{...}}
S → {"type":"result","id":2,"value":{...}}
...（节点自己更新完）
S → {"type":"bye","reason":"restarting"}
（GUI 显示"节点正在重启"，退避重连：0.5 秒起，最长 5 秒）
```

## 7. 授权

### 7.1 对端是谁

- **Unix**：`UnixStream::peer_cred()` 得到 uid 和主组；属于哪些附加组用 `getgrouplist` 按该 uid 的用户名查。
- **Windows**：握手时 `ImpersonateNamedPipeClient`，取线程令牌，得到账户 SID 和令牌里已启用的组，然后 `RevertToSelf`。不用客户端的进程号去开进程，避免进程号被复用。

### 7.2 角色

`reader` < `operator` < `admin`。每条连接在握手时定一次，`welcome` 里告诉客户端，GUI 据此把用不了的按钮置灰。

| 角色 | 能做的 | 谁 |
|---|---|---|
| `admin` | 全部 | Unix：root，Core 自己的账户。Windows：SYSTEM，Core 自己的账户（提权的管理员运行系统服务的 Core 时除外：未提权的另一半算普通用户），令牌里 Administrators 组已启用（提权）的 |
| `operator` | reader 的全部，加上 `set`、`restart`、`join`、`log` | `[local] operators` 里列出的 |
| `reader` | `status`、`ping`、`state`、`settings`，订阅 `status`、`state` | `[local] readers` 里列出的 |
| 其他人 | 握手被拒（`refused`，`unauthorized`） | |

默认谁也不列，也就是和现在一样：只有 root、服务账户、提权的管理员能问。

Windows 上受限的令牌（`CreateRestrictedToken` 建的、账户本身只用于拒绝的）和 AppContainer 里的程序一律握手失败：它们是账户故意关进沙箱的程序，不能凭账户的名义用节点。

### 7.3 配置

```toml
[local]
# 账户名，或者 "group:组名"。Windows 上也可以直接写 SID。
readers = []
operators = []
```

- 启动时把名字解析成 uid、gid 或 SID，解析不了的记一条警告、忽略。改了之后重启生效，和其它设置一样。
- 用 `i3t local allow <账户> [--operator]`、`i3t local deny <账户>`、`i3t local list` 来改。要管理员，因为改的是状态目录里的 `config.toml`。`allow` 在这台机器上解析不了的名字不写进去（写进去也不起作用，还不容易看出来）；`list` 列出每一项现在解析成什么。
- 安装脚本可以顺手把执行安装的人加进 `operators`（`install.sh` 用 `$SUDO_USER`，`install.ps1` 用当前登录的账户）。默认加不加见第 11 节。
- 经 RPC 的 `set` 不能改这一节。

### 7.4 限制

- 同时最多 64 条连接（含还在握手的，超了不等 `hello` 就回 `refused`）；同一个身份最多 16 条。超了回 `refused`（`busy`）。
- 其中 8 条留给 admin：别的账户占满了，root 和管理员照样连得上。
- Unix 上接受连接时内核就给出了对端的 uid：同一个身份的 16 条、留给 admin 的 8 条从那时就算，连上不握手的连接也算在它名下，一个账户挤不掉别人。Windows 上读到 `hello` 之前认不出对端，这样的连接最多 16 条，占满了只挡住新的握手，已经连着的不受影响。
- 同时最多 8 条 `busy` 在写；再多的直接断开，不为它们开任务。
- 握手 5 秒超时。
- 一条连接上还没写出去的应答（含正在做的调用）最多 32 个，到了就先不读新的请求：只发不读的客户端撑不大 Core 的内存。
- 一条连接最多 16 个订阅，超了回 `error`（`bad_request`）。
- 订阅的连接没有空闲超时。

## 8. "等待加入"状态（第三阶段）

现在 `i3t run` 遇到 `NotJoined`、`Revoked`、`Rejected` 以退出码 78 退出：systemd 用 `RestartPreventExitStatus=78` 拦住不再重启；launchd 拦不住，每 10 秒重试一次；Windows 服务以 0 停止。

改为：

- Core 由服务管理器拉起、带 `--wait` 时（安装脚本写进 systemd 单元的 `ExecStart`、launchd 的 `ProgramArguments`、Windows 服务的命令行），遇到这三种情况不退出，留在 `unjoined`、`revoked`、`rejected` 状态。这时只开着本机 RPC，不连 controller，不建虚拟网卡。
- operator 调 `join`：Core 在进程内完成注册（`join::join`，和 `i3t join` 同一份代码），写好状态目录，回 `result`，然后发 `bye`（`restarting`）并以退出码 75 退出，由服务管理器按正常流程重新拉起。走重启而不是在进程内接着跑，因为性能档位、线程数这些是在启动时定的（`node::starting_performance`），重启后的路径和今天一样。
- 不带 `--wait`（终端里运行、老的服务定义）的行为不变：打印原因，以 78 退出。所以没重装服务的老安装不受影响。
- 配置文件有误时仍然退出。等待状态只为"缺身份"服务，不为"配置坏了"服务。
- `i3t join` 发现 Core 正在等待加入时，改为经 RPC 让 Core 去加入，operator 就不用 `sudo` 了；否则照旧直接写状态目录。

## 9. 兼容与迁移

- 现在的回环 HTTP 状态接口（`local.json`、`/status`、`/ping`）在本机 RPC 发布后再保留两个小版本，然后删掉。这期间新的 `i3t status` 先连 RPC，连不上再退回去用 `local.json`，这样新命令行问老 Core 也能用。
- `LiveStatus`、`PingReport` 和它们用到的类型从 `i3t-agent` 挪到 `i3t-model::local`，JSON 的样子不变。`i3t-access` 依赖 `i3t-model`，所以 `LiveStatus` 现在引用的 `i3t_access::{ListenCause, ListenState, TargetCause, TargetFailure}` 要换成 `i3t-model` 里已有的对应类型，或者一起挪过去。GUI 只依赖 `i3t-model`，不把 tokio、quinn、虚拟网卡这些带进来。
- `install.sh` 装的 `i3t` 包装脚本现在让非 root 用户执行 `status` 时提示"try: sudo"（服务用户的程序目录别人进不去）。改为普通用户也能执行 `status`、`routes`、`ping`，它们不用再读状态目录。这需要一份普通用户能执行的程序：Linux 上有 root 所有的那份（`ROOT_BIN`，`/usr/local/libexec/i3t/i3t`），macOS 上现在只有状态目录里那一份，另外在同一位置放一份 root 所有的。这两份不自己更新，和 Core 的版本错开是常态，靠第 6.3 节的兼容规则。
- GUI 和 Core 的版本错开是常态：Core 自己更新，GUI 不会。GUI 要能面对更新的 Core（忽略不认识的字段和能力）和更老的 Core（按 `caps` 判断，`api` 不兼容时提示更新）。

## 10. 分阶段与验收

### 第一阶段：只读

- `i3t-model::local`：帧、消息、`CoreState`、错误码；`LiveStatus` 等类型挪过来。
- Core：三个平台的端点、操作系统层面的权限、取对端身份、角色、`[local]` 配置；方法 `status`、`ping`、`state`；订阅 `status`、`state`；`bye`。
- 命令行：`status`、`routes`、`ping` 改走 RPC，连不上退回 HTTP；`i3t local allow / deny / list`；包装脚本让普通用户能执行 `status` 这几个子命令。
- 验收：
  - 没列在 `[local]` 里的普通用户被拒；列在 `readers` 里的能 `status`、订阅；root、服务账户、提权的管理员不用列也能用。
  - Windows：没提权的管理员算普通用户；提权的算 `admin`。在 CI 上用 `New-LocalUser` 建标准用户来测（#81 用过的办法）。
  - 抢先建了同名管道或套接字时，Core 建不出端点并记错误；客户端发现对面不是 Core 就不发任何东西。
  - 帧超长断开；坏帧回 `bad_frame` 后连接仍可用；不认识的消息、方法、主题回对应错误。
  - 客户端读得慢时 `status` 订阅只留最新一份，不堆积内存。
  - Core 停止、更新重启时客户端收到 `bye`。
  - 新命令行问老 Core 时退回 HTTP 仍然能用。

### 第二阶段：设置、重启、日志

- 方法 `settings`、`set`、`restart`；订阅 `log`。
- 验收：reader 调 `set` 被拒；`set` 不能改 `[local]`；`restart` 之后服务被拉起，`supervisor` 为 `null` 时 `restart` 回 `unsupervised`；`log` 丢弃时带 `dropped`。

### 第三阶段：等待加入

- `run --wait`；`unjoined`、`revoked`、`rejected` 三个状态；方法 `join`；安装脚本给服务加上 `--wait`；`i3t join` 在 Core 等待加入时走 RPC。
- 验收：没加入网络的服务一直开着、不重试 controller；operator 经 RPC 加入后 Core 以 75 退出并以 `running` 回来；被吊销后停在 `revoked`，可以重新加入；令牌不出现在日志和错误里；不带 `--wait` 时行为和现在一样。

## 11. 待定的问题

1. 授权通道用本文的方案（Unix 套接字和命名管道，按对端身份授权），还是保留"回环端口 + 令牌"、只把令牌文件开放给授权账户？本文推荐前者，理由见第 4 节。
2. 安装脚本默认要不要把执行安装的人加进 `operators`？还是只加进 `readers`，或者都不加、由人手执行 `i3t local allow`？
3. 要不要给"本机所有用户"开 `reader`（Tailscale 的套接字就是人人可读状态）？本文默认不开：状态里有对端名字、虚拟 IP、公网端点和路由，现在只有 root 能看。
4. 等待加入只在带 `--wait` 时生效（本文），还是在服务管理器下默认生效？
5. 加入之后以 75 退出重启（本文），还是在进程内接着启动节点？
6. `log` 订阅放在 operator（本文）还是 reader？
7. 命名：`[local]` 这一节、`/run/i3t/local.sock`、`\\.\pipe\i3t`、`i3t local` 子命令。

## 12. 涉及的地方

- `crates/i3t-model`：新模块 `local`。
- `crates/i3t-agent/src/local.rs`：本机 RPC 的监听、握手、分发；老的 HTTP 状态接口保留到迁移结束。新增按平台分开的取对端身份、端点和访问控制。
- `crates/i3t-agent/src/status.rs`、`ping.rs`：类型挪到 `i3t-model`。
- `crates/i3t-agent/src/config.rs`：`[local]` 这一节；`set` 不能改它。
- `crates/i3t-agent/src/node.rs`：等待加入的状态（第三阶段）。
- `crates/i3t-agent/src/state.rs`：`local.json` 在迁移结束后去掉。
- `bins/i3t/src/main.rs`、`show.rs`：`status` / `routes` / `ping` 走 RPC，`local` 子命令，`run --wait`，`join` 走 RPC。
- `bins/i3t/src/service.rs`：Windows 服务的命令行加 `--wait`（第三阶段）。
- `deploy/install.sh`、`deploy/install.ps1`、`deploy/systemd/i3t.service`：加 `--wait`、包装脚本让普通用户能执行 `status` 这几个子命令、按第 11 节的结论决定要不要加 `operators`。
- 文档站：本机 RPC 的说明、`[local]` 的配置、`i3t local`。
- 测试：第 10 节的验收项。Unix 部分用 `cargo test`；Windows 的访问控制和标准用户在 CI 上测。

## 13. 实现（第一阶段）

代码：`crates/i3t-model/src/local.rs`（消息）、`crates/i3t-agent/src/local/`（`server.rs` 握手和分发，`access.rs` 授权，`unix.rs`、`windows.rs` 监听和对端身份）、`crates/i3t-local/`（端点、帧、客户端；后来从 `i3t-agent` 里分出来的，见 `core-service.md` 第 15 节）。和前面各节不同、或者前面没写到的：

- **Windows 客户端确认对面是 Core**：看管道的属主，不看服务端进程的令牌（5.3）。
- **`ping` 找不到对端**：照旧回 `PingReport`，`outcome` 是 `unknown_node`，不另设 `unknown_peer` 错误码（6.5、6.8）。
- **第一条不是 `hello`**：回 `refused`（`bad_request`）后断开（6.2）。
- **背压**：每条连接最多 32 个还没写出去的应答、16 个订阅（7.4）。
- **告别的顺序**：订阅了 `state` 的先收到新的状态（`stopping`、`restarting`），然后是 `bye`，最多等 1 秒写出去。订阅任务自己不推要告别的那几个状态，只由告别推一次。
- **`supervisor`**：Windows 由 `i3t run --service` 定为 `scm`；Linux 上父进程是 1 号进程、带着 systemd 设的 `INVOCATION_ID` 时是 `systemd`；macOS 上父进程是 1 号进程、带着 launchd 设的 `XPC_SERVICE_NAME` 时是 `launchd`；别的是 `null`。单元文件和 plist 不用改，老的安装也认得出。
- **Unix 上查对端所在的组**只在 `[local]` 里写了 `group:` 时才做，放在阻塞线程上：查组可能要问目录服务。
- **systemd 单元**明确写 `RuntimeDirectoryMode=0755`（本来就是默认值）：别的账户要能进 `/run/i3t` 才连得上套接字。
- **第 11 节的待定问题**，实现先按本文推荐的做：用套接字和命名管道（1）；安装脚本不自动往 `[local]` 里加人（2）；不给本机所有用户开 `reader`（3）；命名照本文（7）。4、5、6 是第二、三阶段的事，还没有做。
- **验收**：Unix 和协议部分是 `cargo test`（`local::server` 的测试用内存里的连接和假的身份，`local::unix` 的测试用真的套接字）；`scripts/test-install.sh` 加了一步：没列出的普通用户 `i3t status` 被拒，`i3t local allow` 并重启之后不用 sudo 就能看。Windows 的管道和身份只有 `cfg(windows)` 的测试，在 CI 的 Windows 上跑；没提权的管理员、标准用户这两种还没有测。

