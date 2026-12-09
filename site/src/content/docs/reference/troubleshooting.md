---
title: 常见问题
description: 常见的现象和处理办法。
---

## `i3t join` 连不上 controller

确认这台机器连得上 controller 的 TCP 20331，以及安装 controller 时 `--public-addr` 写的是节点能用的地址。

## 注册令牌无效：不存在、已经用过或者已经过期

一个令牌只能用一次，新建一个。

## 节点一直不在线

先看服务在不在运行，再看它的日志：

```sh
i3t service status
sudo i3t service logs -n 50    # Windows：在以管理员身份运行的终端里执行 i3t service logs -n 50
```

Linux 上日志在 journald 里（`journalctl -u i3t`），macOS 上是 `/var/log/i3t.log`，Windows 上是 `%ProgramData%\i3t\i3t.log`。

## 两个节点都在线，互相却不通

它们之间没有直连的路，也没有两边都连得上的中继，见 [配置中继](../../deploy/relay/)。`sudo i3t status` 里有到每个节点的路由。

## 开着梯子（Clash 等）的 TUN 模式，直连总是打不通

梯子开 TUN 模式时会接管默认路由，节点自己的 UDP 也会进梯子，按梯子的规则走：去国外的被代理，那边看到的是代理服务器的地址，直连就很难打通。这时 `sudo i3t status` 里有一行"梯子/VPN"，写着"各处看到的本机公网地址不一样"；WebUI 的节点详情和路径诊断里也有同样的提示。

在梯子里给 `i3t` 程序加一条直连规则，放在别的规则前面。Mihomo（Clash Meta、Clash Verge Rev）这样写：

```yaml
rules:
  - PROCESS-NAME,i3t.exe,DIRECT   # Windows
  - PROCESS-NAME,i3t,DIRECT       # Linux、macOS
```

别的梯子写法不一样，找"按进程直连"或者"绕过"的设置。VPN 开全局模式时也一样，把 `i3t` 排除在外。

加好规则后，在梯子里断开现有的连接（或者重启梯子），再 `sudo i3t restart`：已经走着代理的连接不会自己换成直连。过两三分钟，那一行会变成"默认路由在 VPN 类的网卡上"：包照样先进梯子的网卡，再由梯子直接发出去，各处看到的地址一样了。这时可以不管它。

Tailscale、EasyTier、WireGuard 和梯子的 TUN 这类虚拟网卡上的内网地址，节点不拿来当直连地址，免得节点之间的流量套进别的工具的隧道里；它们和 i3t 可以同时开着。以前两个节点只能经这些工具直连上的话（比如两边都在打不通的 NAT 后面），现在要靠中继，见 [配置中继](../../deploy/relay/)。

## 开着 firewalld，别的节点连不到这台机器

```sh
sudo firewall-cmd --permanent --zone=trusted --add-interface=i3t0
sudo firewall-cmd --reload
```

## `sudo i3t status` 里写着"未找到 iptables"或"未找到 nft"

Linux 上，节点会加两条防火墙规则：

- **放行**：在 iptables 的 INPUT 链最前面放行从 `i3t0` 进来的连接。这样 ufw 这类默认拒绝入站的防火墙就挡不住别的节点。这条规则要用 `iptables`。
- **防冒充**：从别的网卡进来、却发往本机虚拟 IP 或冒用组网网段地址的包，一律丢掉。不然同一局域网里的机器可以绕过组网的访问控制，连上只监听在虚拟 IP 上的服务。这条规则优先用 `nft`，没有 nft 时用 `iptables`。

这两个程序都找不到，多半是因为节点跑在精简的容器镜像里。装上 `iptables` 包（容器的话装进镜像），然后重启节点。两条规则都能用它。

没有 iptables 时，节点只在确认这台机器没有 iptables 的 filter 表时才写"放行不需要"，确认不了就写"添加失败"。这是因为容器用宿主的网络（`--network host`）时，宿主的 ufw 可能正在挡别的节点。不想装 iptables 的话，也可以在宿主上自己放行 `i3t0`：

```sh
sudo ufw allow in on i3t0
```

## 名字解析不了

```sh
sudo i3t hosts --apply
```

或者直接用虚拟 IP。

## 安装时没有看到管理令牌

```sh
docker compose logs controller                  # Docker
sudo journalctl -u i3t-controller --no-pager    # 安装脚本
```

## 安装脚本要求给 `--database-url`

controller 要一个 PostgreSQL 数据库，见 [安装 controller](../../deploy/controller/)。从 0.1.34 或更早的版本升级时也要给一次，见 [升级](../../maintain/upgrade/)。

## controller 连不上数据库

确认 PostgreSQL 在运行，以及 `/var/lib/i3t-controller/database.url` 里的连接串是对的。
