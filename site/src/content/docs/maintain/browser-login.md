---
title: 用浏览器登录添加设备（OIDC）
description: 自托管 controller 接一个 OIDC 身份源，设备在浏览器里登录、批准之后自动加入网络，不用复制注册令牌。
---

配好之后，加设备的人不用再找管理员要注册令牌：在设备上执行 `i3t login --controller https://join.example.com`（桌面程序里是「浏览器登录」），浏览器打开，用公司的账号登录，核对设备上显示的短码，点「批准」，设备就加入了网络。谁能往哪个网络加设备、加进哪些分组，由你在配置里写的规则决定，默认谁都不行。

这个功能默认关着。不配置时 controller 不多开任何端口，注册令牌照常用。

## 准备

- 一个支持 OIDC 的身份源：Keycloak、Authentik、Authelia、Google、Microsoft Entra ID、Okta 都行。在里面建一个客户端（confidential，授权码流程），回调地址填 `https://<入网地址>/login/callback`。
- 一个 HTTPS 的对外地址，下面叫入网地址（例子里是 `https://join.example.com`）。controller 的入网入口是明文 HTTP，放在反向代理后面，由反向代理做 TLS。
- 入网入口上只有申请、登录、批准这几页：管理 API、MCP 和 Web 界面都不在这个端口上，可以放心对外。

## 写配置

存成 `/etc/i3t-controller/login.toml`（只让 controller 的账户读得了，里面有客户端密钥）：

```toml
# 入网入口的监听地址：只让反向代理连它
listen = "127.0.0.1:20333"
# 设备上填的、浏览器打开的地址
public_url = "https://join.example.com"
# 反向代理连过来的地址：按它在 X-Forwarded-For 里写的客户端地址限速、记录
trusted_proxies = ["127.0.0.1"]

[oidc]
# 和身份源发现文档里的 issuer 一字不差（末尾的 / 也算）
issuer = "https://auth.example.com/realms/corp"
client_id = "ice3tier"
# 客户端密钥写在单独的文件里（相对这个文件所在的目录），也可以直接写 client_secret = "…"
client_secret_file = "oidc-secret"
# 默认是 ["email", "profile"]；按组授权时加上身份源给出 groups 声明的那个 scope
scopes = ["email", "profile", "groups"]
# 登录页上显示的名字
name = "公司账号"
# 身份源用自己的 CA 时：只信这些证书
# ca_file = "/etc/i3t-controller/idp-ca.pem"

# 规则：满足任意一项的人可以往 network 加设备，设备进 groups 里的分组。
[[allow]]
network = "office"
groups = ["laptops"]
email_domains = ["example.com"]

[[allow]]
network = "lab"
emails = ["alice@example.com"]
subjects = ["f3a1c2d4-…"]
claim_groups = ["ops"]
```

- 邮箱和邮箱的域名只在身份源说它核实过（`email_verified`）时才算；`email_domains` 不含子域名。
- 以身份源给的 `(issuer, sub)` 认人。操作记录显示已核实的邮箱，没有时显示 `sub`。登录不给 controller 的任何管理权限。
- 网络和分组按名字配置。批准时，controller 记录确认页上的网络和分组编号。设备领取令牌和实际注册时都会复核。授权范围扩大、缩小、分组改名或同名重建，都要重新申请。
- 申请等待批准的时间为 10 分钟。批准后，设备须在 2 分钟内完成注册，且不能超过本次 ID Token 的有效期。轮询不会延长这个期限。同一设备公钥一次只能有一份有效批准。
- controller 用登录时取得的身份声明复核本地规则。身份源之后的账号停用、移组不会实时同步。要立即阻止入网，请在 controller 上取消申请。
- 配置写错时 controller 不启动，日志里说哪里不对。

## 启动

在原来的启动参数后面加上 `--login-config`（或者环境变量 `I3T_LOGIN_CONFIG`）：

```sh
i3t-controller --data-dir /var/lib/i3t-controller --public-addr ctl.example.com:20331 \
  --login-config /etc/i3t-controller/login.toml
```

用 Docker 装的，在 `compose.yaml` 旁边放一个 `compose.override.yaml`，把配置挂进去，把入口发布到本机：

```yaml
services:
  controller:
    environment:
      I3T_LOGIN_CONFIG: /etc/i3t-controller/login.toml
    volumes:
      - ./login:/etc/i3t-controller:ro
    ports:
      - "127.0.0.1:20333:20333"
```

容器里 `listen` 要写 `0.0.0.0:20333`。日志里出现「浏览器入网的入口已打开」和回调地址就好了。

## 反向代理

Caddy：

```caddy
join.example.com {
    reverse_proxy 127.0.0.1:20333
}
```

nginx：

```nginx
server {
    listen 443 ssl;
    server_name join.example.com;
    # ssl_certificate …;

    location / {
        proxy_pass http://127.0.0.1:20333;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $remote_addr;
    }
}
```

用户填写的入网地址应与 `public_url` 一致。CLI 和桌面端都会核对两个验证页地址的协议、主机和端口。请让受信任的反向代理覆盖 `X-Forwarded-For`，或在末尾追加它看到的客户端 IP。Controller 只读取最后一行的最后一个地址。

入网地址可以带路径前缀。以 `https://example.com/ice3tier` 为例，反向代理去掉前缀再转给入口，`public_url` 保留前缀，登录 Cookie 的路径为 `/ice3tier/login`。前缀中如有分号请写成 `%3B`。

## 加设备

命令行（Linux 服务器上要 operator 权限，或者用 sudo）：

```sh
i3t login --controller https://join.example.com
```

它显示设备名、公钥指纹和一个短码，打开浏览器。没有图形界面的服务器上加 `--no-browser`，在任意一台电脑上打开显示的网址、输入短码。`--can-relay`、`--can-exit` 和 `i3t join` 的一样。

在桌面程序的「加入网络」页填入网地址，点「浏览器登录」。如果批准时本机服务已停止，可以直接启动服务或取消申请。桌面程序会在原期限内重新核对授权和设备公钥。

每个浏览器标签页单独核对一份申请。关闭页面或身份源登录失败后，仍可在待批期限内用原短码重试。核对页上点「拒绝」会结束这份申请。

提交给 Core 前按 Ctrl-C 会请求取消。若未收到确认，请在管理端查申请状态。提交后按 Ctrl-C 只停止命令行等待，用 `i3t status` 查看结果。

如果注册回包丢失或本地写入失败，Core 会自动向原 controller 核实，重启后也会继续。状态目录的 `enrollment.pending` 只记录控制器信息、设备公钥、注册摘要和入网选项。原节点仍在时，Core 会重新获取快照。若注册尚未提交，controller 会同时取消这次未使用的授权。确认没有加入后可以重新申请。

切换网络前先执行 `i3t leave`。这只清除本机的网络信息，保留设备公钥。要在同一 controller 上重新申请，请管理员先删除旧节点。

## 管理

- 操作记录包含批准（`login.approve`）、拒绝（`login.deny`）、管理员取消（`login.cancel`）和收回授权（`login.withdrawn`）。令牌签发和节点加入记录也会注明批准人。
- 管理 API 的 `GET /api/v1/logins` 按申请编号倒序返回，默认 100 条，最多 1000 条。用 `?before=<上一页末条编号>&limit=100` 继续。审批时间 `decided_at`、签发时间 `issued_at`、入网时间 `joined_at` 和结束时间 `ended_at` 分开记录。
- 正常入网依次经过 `pending`、`approved`、`issued`、`joined`。拒绝（`denied`）、取消（`cancelled`）、收回授权（`withdrawn`）和过期（`expired`）也会结束申请。`joined` 表示 controller 已创建节点，设备可能仍在同步。申请历史保留约 30 天，清理历史不影响节点。
- `POST /api/v1/logins/<编号>/cancel` 取消未完成的申请，同时收回未用的令牌。通过原有令牌管理入口收回未用令牌也会取消申请，继续轮询不会重新签发。
- 移除 `--login-config` 和 `I3T_LOGIN_CONFIG` 并重启会关闭入口、取消待批申请并收回未完成的授权。手工注册令牌继续有效。启动时复核失败，浏览器入网会保持关闭，修复数据库问题后请重启 controller。
- 入网完成后，再取消申请不会改写入网记录。要撤销设备，请删除节点。删除时同一公钥尚未完成的申请也会失效。已入网节点的重连不依赖身份源。

## 出问题时

| 看到的 | 原因和办法 |
| --- | --- |
| 设备上说「没有启用浏览器登录」 | 地址写错了，或者反向代理没有转到入口；用 `curl -X POST https://join.example.com/login/v1/start` 看回的是不是 JSON |
| 设备上说证书不受信任 | 入网地址的证书不是公开 CA 签的：把你的 CA 装进设备系统的信任列表 |
| 浏览器里「身份源暂时连不上」 | controller 连不上 issuer，或者发现文档里的 issuer 和配置的不一致；看 controller 的日志。自签的身份源要配 `ca_file` |
| 浏览器里「登录没有成功：身份源的回答验不过」 | 客户端编号、密钥不对，回调地址没有在身份源登记，或者两边的时钟差太多；controller 的日志里有具体原因 |
| 「没有往任何网络添加设备的权限」 | 规则里没有这个人：看邮箱是否核实过、`groups` 声明有没有给（要那个 scope）、网络和分组的名字对不对 |
| 「这次登录已经失效了」 | 身份声明或浏览器会话已过期、换了浏览器，或者浏览器挡掉了 Cookie。请在设备上重新开始 |
| 设备上说申请过期 | 检查是否已等了 10 分钟，或批准后未在 2 分钟及身份有效期内完成注册。重新执行 `i3t login` |
