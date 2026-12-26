# 分流路由的配置与预览

[手动选择公司出口](company-exit-v1.md)仍按原有逻辑运行。[#138](https://github.com/fuqiuluo/ice3tier/issues/138) 本阶段实现本地 controller 的规则管理、下发和预览。**当前节点仍按原有出口设置转发。** 虚拟网卡和代理还没有执行分流规则，预览中的“阻断”不能用来保证流量不会直出。

## 配置

在管理台打开 **节点 → 分流路由**，添加规则并调整顺序。保存后，选来源节点和入口，填入一个目标 IPv4 地址或域名，按需提供应用标识，点击“查询”。预览使用已保存的规则，既不解析域名，也不连接目标。

命令行示例中，节点 1 是来源，2 和 3 是同一网络中已经启用的出口。先按本网络的节点编号调整示例。以下示例用 `jq` 只为初始版本 0 填入规则，保留读取时的版本信息。已有规则的网络请按下文的多人编辑流程操作。

```sh
i3tctl split-routes show --json | jq -e 'select(.revision == 0) | .rules = [
    {"match":{"type":"cidr","value":"10.20.0.0/16"}, "action":{"type":"gateway","node":2}},
    {"match":{"type":"cidr","value":"10.1.0.0/16"}, "action":{"type":"gateway","node":3}},
    {"match":{"type":"domain","value":"*.corp.example"}, "action":{"type":"gateway","node":2}},
    {"match":{"type":"application","value":"Editor"}, "action":{"type":"block"}},
    {"match":{"type":"default"}, "action":{"type":"direct"}}
  ]' | i3tctl split-routes set -
i3tctl split-routes show
i3tctl split-routes preview 1 10.20.3.4
i3tctl split-routes preview 1 mail.corp.example --via proxy
i3tctl split-routes preview 1 example.org --application Editor
```

`set` 也可以接收 JSON 文件路径。每次保存整表替换，校验失败时保留原表。用 `i3tctl split-routes clear` 清空。表按网络管理，只有管理员能改，目前没有本机追加或覆盖规则的入口。

## 编辑同一张表

每个网络各自记录版本号 `revision` 和版本标识 `etag`。新网络从 0 开始。修改内容、调整顺序、清空非空表或继任时改写网关引用，都会使版本号加 1 并生成新的标识。恢复备份后，即使版本号再次相同，旧草稿也无法覆盖新表。规范化后内容相同、网关上下线或授权变更时，两者都保持不变。

多人编辑时，用 `i3tctl split-routes show --json > rules.json` 导出，编辑文件里的 `rules` 后执行 `i3tctl split-routes set rules.json`，保留原来的 `revision` 和 `etag`。如果期间有人保存过，提交会失败。重新读取最新表，核对并合入自己的改动后再提交。管理台也会保留冲突的草稿，确认放弃并成功加载新表后才清除草稿。

显式指定版本时，`--revision N` 和 `--etag TAG` 必须成对使用。用 `show` 核对最新表后，可用 `set backup.json --revision N --etag TAG` 覆盖文件中的版本，或用 `clear --revision N --etag TAG` 只清空该版本。旧版导出文件如果只有 `revision`，请重新导出并合入修改，或核对后显式提供两个参数。

只含 `rules` 的文件和不带参数的 `clear` 仍可使用。CLI 在提交前读取当前版本，只能检测这次读取到写入之间发生的修改。

## 匹配顺序

1. 本网络虚拟网段和带本网络后缀的名字优先交给组网，即使对端不存在也不会继续分流。例如在 `home` 网络中，两个入口都把 `nas.home.i3t` 视为组网目标。两个入口都按普通域名处理 `nas` 等短名，避免抢占局域网同名主机。网络根域 `home.i3t` 由虚拟网卡的名称服务处理，代理将它视为普通目标。
2. 自上而下取第一条命中的规则。网段必须是没有主机位的 IPv4 CIDR。域名忽略大小写和末尾的点，`corp.example` 只匹配自身，`*.corp.example` 匹配一级或多级子域。规范化后的域名规则最长 253 字节，包含 `*.`。代理目标原文最长 253 字节，末尾的点也占一个字节。应用标识区分大小写，未填时跳过应用条件。
3. 非空表最后一条必须是唯一的默认规则，最多 256 条（含默认规则）。只有动作明确为 `direct` 才预览为直连。空表沿用已有的 `full`、`subnets` 或代理固定出口设置。
4. 命中网关后检查该入口的资格。默认入口 `vnet` 按公司出口分组授权和节点能力判断，`proxy` 按从来源到出口的访问规则判断。选择网关不会增加权限，目标网段、端口、局域网访问等仍由出口核查。预览显示网关只说明选中了它，不保证连通。
5. 网关离线、已停用、已删除、指向自己或未获授权时，预览返回阻断并保留命中行和网关编号，不继续匹配。虚拟网卡入口还会检查两端的网卡是否可用。在线状态取自 controller 当前连接，不能据此判断两个节点之间的链路状态。

## 管理 API 与下发

管理 API 需要管理令牌，路径以 `/api/v1/networks/{network}` 开头。

| 请求 | 含义 |
| --- | --- |
| `GET /split-routes` | 读取版本和有序表，例如 `{"revision":0,"etag":"a683fb42-7d72-45d9-aedd-48e257a31f81","rules":[]}` |
| `PUT /split-routes` | 原样带回读取时的 `revision` 和 `etag`，提交新的 `rules`。清空时将 `rules` 设为 `[]` |
| `POST /split-routes/preview` | 例如 `{"node":1,"via":"proxy","target":"mail.corp.example","application":"Editor"}` |

直接调用 API 时，PUT 必须在 JSON 正文中同时带上 `revision` 和 `etag`，缺失时返回 HTTP 400。任一值与当前表不符时返回 HTTP 409，错误字段为 `code=conflict`、`what=network`、`field=revision`，原表不变。PostgreSQL 迁移 0007 保留 0006 中的已有规则，非空表从第 1 版开始。迁移 0008 给每个网络分配独立标识，已有规则和版本号保持不变。

预览里的 `rule` 从 1 开始，只在响应的 `revision` 和 `etag` 对应的表中有效。组网目标（`mesh`）和空表（`legacy`）返回 `null`。若节点 1 有权使用示例中的出口 2 但出口离线，返回 `{"revision":1,"etag":"3e13c4ed-026d-4483-bfd3-5d250306b862","rule":3,"result":"block","gateway":2,"reason":"offline"}`。其他阻断原因有 `unauthorized`、`unavailable` 和 `no_vnet`。显式阻断无需附加原因。管理台发现版本不符时会刷新表。来源或命中网关的相关状态变化时，管理台也会隐藏旧结果并保留输入，核对后可重新查询。

分流表和版本随普通 netmap 的 `split_routes`、`split_routes_revision` 下发，不参与公司出口授权版本计算。初始空表省略这两个字段，清空后保留版本。旧版节点可忽略新增字段。网关对某节点的两种入口都不可见时，该节点收到的对应动作会变为阻断，匹配条件和次序不变。只有一种入口可用时仍须按实际入口核对授权。删除或停用网关不会移除匹配条件。显式继任和令牌继任都会把引用移交给新节点，但不会自动启用出口角色。

controller 预览和节点的 `Netmap::split_decision` 共用 `i3t_model::split::SplitPolicy::decide`。前者读取当前配置和连接状态，后者用节点实际收到的授权、网卡状态和调用方提供的网关可用性。`etag` 用于管理端的并发编辑和预览核对，不下发到节点。节点侧可能因授权过滤只看到阻断动作，或因当前链路不可用而阻断。

节点逐版收到快照且只有分流表变更时，出口保留现有 UDP 关联的回包来源，已发起的公司 DNS 查询也可继续。若跳过中间版本，节点无法确认期间是否撤销过授权，会取消在途的公司 DNS 查询，并在下次发送 UDP 报文时重新检查目标。实际撤权和监听器变化仍按原有规则处理。

## 尚未接入的节点能力

- 代理能获得请求域名。虚拟网卡通常只能看到 IP，后续如使用本机 DNS 应答关联域名，多个域名共用 CDN 地址时无法可靠区分，应用自带加密 DNS 或使用旧缓存时也可能没有对应记录。
- 应用标识由管理员在预览时输入。Linux、Windows 和 macOS 均未接入进程识别或应用分流。当前不接受 IPv6 网段，IPv4 映射地址按 IPv4 预览。
- 多网关并发转发、规则变更对已有连接的影响及离线防直出，仍需在节点实现后做端到端抓包验证。
