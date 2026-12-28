---
title: 其他安装方式
description: 连不上 GitHub 时怎么装、手动下载、从源码构建。
---

## 连不上 GitHub 时

在一台连得上 GitHub 的电脑上，下载脚本和目标机器所在平台的程序（文件名见 [手动下载](#手动下载)）：

```sh
curl -fLO https://raw.githubusercontent.com/fuqiuluo/ice3tier/main/deploy/install.sh
curl -fLO https://github.com/fuqiuluo/ice3tier/releases/latest/download/i3t-linux-x86_64
```

把它们拷到目标机器的同一个目录里，从这个目录安装：

```sh
sh install.sh --from . --token <注册令牌>
```

装 controller 的话，下载 `i3t-controller-<平台>` 和 `i3tctl-<平台>`，执行：

```sh
sh install.sh --from . --controller --public-addr <公网地址>:20331 \
  --database-url postgres://<用户>:<密码>@<主机>/<库名>
```

有和 GitHub Releases 目录结构相同的镜像的话，改用 `--release-base <地址>`。

节点的更新是从 controller 取的，所以之后只有 controller 需要一个连得上的发布源：

```sh
i3tctl update set --source <地址或目录>
```

## 手动下载

从 [最新的发布](https://github.com/fuqiuluo/ice3tier/releases/latest) 下载对应平台的程序。每个平台有三个文件：节点 `i3t-<平台>`、controller `i3t-controller-<平台>`、命令行 `i3tctl-<平台>`。

| 平台 | 文件名里的 `<平台>` |
| --- | --- |
| Linux x86_64 | `linux-x86_64` |
| Linux aarch64 | `linux-aarch64` |
| Windows x86_64 | `windows-x86_64`，节点是 `.zip`，另外两个是 `.exe` |
| macOS（Apple 芯片） | `macos-aarch64` |
| macOS（Intel） | `macos-x86_64` |

不用安装脚本时，controller 直接运行：

```sh
i3t-controller --data-dir /var/lib/i3t-controller \
  --database-url postgres://<用户>:<密码>@<主机>/<库名> --public-addr <公网地址>:20331
```

节点程序自己就能装成系统服务（Linux 上要有 systemd）。把注册令牌放进一个文件，装好就加入：

```sh
chmod +x i3t-<平台>
sudo ./i3t-<平台> service install --join-token-file <令牌文件>
```

Windows 上在以管理员身份运行的终端里，在解压出来的目录里执行 `.\i3t.exe service install --join-token-file <令牌文件>`，`wintun.dll` 要在旁边。再执行一次就是升级，节点的身份不变。

只想在前台运行（容器里、自己的 init 下）：

```sh
i3t run --join-token-file <令牌文件>
```

它一直运行，没加入网络时也不退出；别的终端里的 `i3t status`、`i3t join` 都是问它。

controller 的数据目录里是它的密钥 `controller.key`、签 MCP 令牌的密钥 `mcp.key`、更新包的缓存，和 `geo/` 里的[城市级地址库](../../maintain/node-locations/)（装了才有）；网络、节点和设置都在 PostgreSQL 数据库里，16 或更新的版本。连接串写成 `postgres://用户:密码@主机[:端口]/库名`，也可以写成 `host=… user=… dbname=…` 的形式。`i3t-controller` 先看选项 `--database-url`，再看环境变量 `I3T_DATABASE_URL`，最后读数据目录里只有一行的 `database.url` 文件。连接串里有密码，所以最好用环境变量或者文件，不要写在命令行上。到数据库的连接不加密：数据库要放在同一台机器上，或者可信的内网里。

systemd 单元和 polkit 规则文件在 [`deploy/systemd`](https://github.com/fuqiuluo/ice3tier/tree/main/deploy/systemd) 与 [`deploy/polkit`](https://github.com/fuqiuluo/ice3tier/tree/main/deploy/polkit)。

直接运行时，虚拟网卡需要：

| 平台 | 需要 |
| --- | --- |
| Linux | `CAP_NET_ADMIN`、`CAP_NET_RAW`、`CAP_NET_BIND_SERVICE`（`deploy/systemd/i3t.service` 里已授予）；非 root 配合 `systemd-resolved` 解析名字另装 `deploy/polkit/50-i3t-resolved.rules` |
| Windows | 以管理员运行；`i3t.exe` 旁边要有 `wintun.dll`（发布的 zip 里带着） |
| macOS | 以 root 运行 |

## 桌面程序

macOS 和 Windows 上有桌面程序：菜单栏（任务栏）里一个图标加一个小窗口，看本机和网络里的设备、连接或断开、加入网络。它只是系统服务里那个节点的客户端；服务没装时窗口上给一个"安装服务"，要管理员授权。

| 平台 | 文件 |
| --- | --- |
| macOS（Apple 芯片） | `i3t-desktop-macos-aarch64.zip` |
| macOS（Intel） | `i3t-desktop-macos-x86_64.zip` |
| Windows x86_64 | `i3t-desktop-windows-x86_64.zip` |

- macOS：解压出 `ice3tier.app`，拖进"应用程序"。它还没有 Apple 的签名和公证，第一次打开之前在终端里执行 `xattr -dr com.apple.quarantine /Applications/ice3tier.app`。
- Windows：解压到一个长期放着的目录，运行 `ice3tier.exe`。`i3t.exe`、`wintun.dll` 要留在它旁边：安装服务时用的就是这份 `i3t.exe`。程序没有签名，UAC 的对话框上写"未知发布者"。

Linux 上还没有桌面程序的包。

## 从源码构建

需要 Rust 1.91 或更新的版本；Web 界面要 Node.js 22 和 pnpm。

```sh
git clone https://github.com/fuqiuluo/ice3tier.git
cd ice3tier
(cd web && pnpm install && pnpm build)   # controller 会把 Web 界面编进去
cargo build --release
```

程序在 `target/release/` 下。controller 的 Docker 镜像用 [`deploy/docker/Dockerfile`](https://github.com/fuqiuluo/ice3tier/blob/main/deploy/docker/Dockerfile) 构建。
