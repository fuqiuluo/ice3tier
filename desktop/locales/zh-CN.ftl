# 桌面程序的文字，简体中文。以这一份为准：别的语言的键和它一样，用到的变量不能比它多（`cargo test -p i3t-desktop` 检查）。
# 代码里用 `t!("键", 变量 = 值)` 取一句话，键和变量对不上这一份时编译不过。
#
# 加一种语言：照着这个文件写 `<BCP 47 标记>.ftl`（比如 `ko.ftl`），放在同一个目录里，重新构建。
# 一条消息写在一行里：Fluent 会保留多行消息里的换行。

# 语言菜单里显示的名字，用这种语言自己的文字写。
language-name = 简体中文

## 语言菜单

language-menu = 语言
language-system = 跟随系统

## Core 和节点在哪个阶段，一个短语：窗口顶上、菜单栏菜单的第一行。

status-connecting = 正在连接…
status-not-installed = 服务未安装
status-stopped = 服务已停止
status-unreachable = 连不上服务
status-not-allowed = 没有权限
status-running = 已连接
status-down = 已断开
status-unjoined = 未加入网络
status-revoked = 已被吊销
status-rejected = 网络不认识这个节点
status-joining = 正在加入…
status-starting = 正在启动…
status-restarting = 正在重启…
status-stopping = 正在停止…
status-config-error = 配置有误
status-backoff = 没能启动，稍后重试
status-unknown = 未知状态

## 窗口里节点不在运行时的那一页。

page-connecting = 正在连接 ice3tier 服务…
page-install-title = 安装 ice3tier 服务
page-install-body = 节点作为系统服务在后台运行，开机自动启动。安装要管理员授权一次，之后这个账户不用再提权就能管理它。
page-install = 安装服务
page-start-title = ice3tier 服务已停止
page-start-body = 启动它要管理员授权。
page-start = 启动服务
page-unreachable-title = 连不上 ice3tier 服务
# 服务在运行，端点却没有人在听。$logs 是看日志的命令。
page-no-endpoint = 服务在运行，可是本机接口没有打开。用管理员终端执行 { $logs } 看看原因。
# 不是系统服务的状态目录（`--state-dir`），那里没有节点在运行。
page-not-found = 没有节点在 { $endpoint } 上运行。
page-retry = 重试
page-allow-title = 这个账户还不能使用 ice3tier
page-allow-me = 用管理员权限把我加进来
page-join-title = 加入网络
page-join-body = 粘贴网络管理员在 WebUI 里生成的注册令牌。
page-token = 注册令牌
page-join = 加入
page-revoked-body = 这个节点被网络管理员吊销了。可以用新的令牌重新加入，或者离开网络。
page-rejected-body = 网络不认识这个节点，它可能被管理员删掉了。可以用新的令牌重新加入，或者离开网络。
page-config-error-title = 配置文件有误
page-config-path = 配置文件：{ $path }
page-reload = 重新读取配置
page-backoff-title = 节点没能启动
page-retry-in = { $seconds } 秒后自动重试。
page-retry-now = 立即重试
page-down-body = 节点停下了，网络里的设备连不到这台电脑。
page-read-only = 这个账户只能查看，不能更改。

## 经浏览器登录加入网络：在自托管 controller 的身份源登录，批准这台设备。

page-login-or = 或者经浏览器登录加入
page-login-address = 入网地址，例如 https://join.example.com
page-login = 浏览器登录
page-login-starting = 正在联系 { $url }…
page-login-title = 在浏览器里批准这台设备
page-login-body = 在打开的网页上登录，核对短码、设备名和公钥指纹和这里的一样，再批准。
page-login-code = 短码
page-login-device = 设备
page-login-fingerprint = 公钥指纹
page-login-elsewhere = 浏览器没有打开？在任意设备上打开 { $uri }，输入短码。
page-login-open = 打开浏览器
page-login-cancel = 取消
page-login-joining = 已获准加入 { $network }，正在加入…
login-denied = 授权被拒绝：浏览器里拒绝了这台设备，或者批准之后权限被收回了。
login-expired = 审批或注册超时，请重新申请。
login-wait-timeout = 等待 controller 返回入网结果超时。
login-cancelled = 申请在 controller 上被取消了。
login-registration-finished = controller 已完成注册，无法取消申请。请检查设备的入网状态。
login-join-unconfirmed = 入网结果尚未确认。请等待本机服务恢复并检查设备状态。
login-cancel-unconfirmed = 本机已停止等待，尚未收到 controller 的取消确认。请检查申请状态。
login-core-offline = 本机服务已断开，恢复后继续本次申请。
page-login-wait-core = 已获准加入 { $network }。正在等待本机服务恢复，授权有效时将自动继续。
login-key-changed = 等待批准时本机公钥发生变化，请重新申请。
login-already-joined = 这台设备已经加入了网络 { $network }。请先离开原网络。在同一 controller 内换网还需管理员删除原节点。
login-busy = 节点正在忙，稍后再试。
login-bad-key = ice3tier 服务给的公钥读不懂。
login-address-empty = 请填写入网地址。
login-address-invalid = 入网地址不是一个网址。
login-address-not-https = 入网地址要用 https://（只有本机的回环地址可以用 http://）。
login-address-credentials = 入网地址里不能带用户名和密码。
login-address-query = 入网地址里不能带查询参数和 #。
login-unreachable = 连不上 { $url }：{ $error }
login-certificate = { $url } 的证书不受这台电脑信任（{ $error }）。确认地址写对了；用自己的 CA 时先把它装进系统的信任列表。
login-not-enabled = { $url } 没有启用浏览器登录：地址写错了，或者这个 controller 没有开浏览器入网。也可以改用注册令牌。
login-refused = controller 拒绝了申请：{ $message }
login-too-many = controller 现在的申请太多，过一会儿再试。
login-bad-answer = controller 的回答读不懂：{ $error }

## 节点在运行时：本机和网络里的设备。

device-this-device = 本机
device-devices = 设备 · { $count }
device-no-devices = 网络里还没有别的设备。
device-direct = 直连
device-relay = 中继
device-unreachable = 不通
device-copied = 已复制 { $address }

## 菜单、按钮和确认框。

menu-connect = 连接
menu-leave = 离开网络…
menu-leave-question = 离开这个网络？
menu-leave-detail = 节点会断开，删掉加入网络的记录，密钥留着。重新加入要新的注册令牌。
menu-leave-confirm = 离开
menu-uninstall = 卸载服务…
menu-uninstall-question = 卸载 ice3tier 服务？
menu-uninstall-detail = 节点会停下，程序和服务的定义从这台电脑上删掉。身份和设置留在状态目录里，重新安装之后还在。
menu-uninstall-confirm = 卸载
menu-cancel = 取消
# 提权时系统的对话框上写的为什么（macOS）。
menu-why-install = ice3tier 要安装系统服务。
menu-why-start = ice3tier 要启动系统服务。
menu-why-allow = ice3tier 要允许这个账户使用本机的节点。
menu-why-uninstall = ice3tier 要卸载系统服务。
# 窗口底下的版本：还没连上 Core 时只有桌面程序的，连上了还有 Core 的。
menu-version = 桌面程序 { $desktop }
menu-version-with-core = 桌面程序 { $desktop } · 节点 { $core }

## 菜单栏菜单里才有的（Linux 上没有菜单栏图标）。

tray-disconnect = 断开
tray-this-device = 本机：{ $name }（{ $address }）
tray-network-devices = 网络设备
tray-open = 打开 ice3tier…
tray-quit = 退出 ice3tier

## 做不成的时候。

error-not-connected = 还没有连上 ice3tier 服务。
error-closed = 和 ice3tier 服务的连接断开了。
error-timeout = ice3tier 服务没有回答。
error-restarting = ice3tier 服务正在重启，稍后再试。
error-stopping = ice3tier 服务正在停止。
error-unreadable = ice3tier 服务返回的内容读不懂。
error-unreachable = 连不上本机接口 { $endpoint }：{ $error }
error-impostor = 本机接口 { $endpoint } 的另一端不是 ice3tier 服务（属于 { $who }），没有和它说话。
error-core-older = ice3tier 服务比桌面程序旧，重新安装服务就会更新它。
error-core-newer = ice3tier 服务比桌面程序新，请更新桌面程序。
error-refused = ice3tier 服务拒绝了连接：{ $message }
error-internal = ice3tier 服务出错（{ $code }）：{ $message }
# 找不到随附的 `i3t`。
error-no-seed = 找不到随桌面程序附带的 i3t：{ $path }
# Windows 上种子旁边没有虚拟网卡的驱动（`wintun.dll`）。
error-no-driver = 找不到虚拟网卡的驱动：{ $path }。没有它，装好的节点建不起虚拟网卡。请把发布包里的 wintun.dll 放到桌面程序和 i3t.exe 旁边，再安装。
# 提权执行的命令失败了。有退出码时写上退出码，命令说了什么时写上它说的。
error-elevated-failed = 没有做成。
error-elevated-failed-said = 没有做成：{ $said }
error-elevated-failed-code = 没有做成（退出码 { $code }）。
error-elevated-failed-code-said = 没有做成（退出码 { $code }）：{ $said }
# Linux 上没有 pkexec：把命令给人去终端执行。
error-no-pkexec = 这台电脑上没有 pkexec。请在终端里执行：{ $command }
error-no-account = 不知道当前是哪个账户：{ $error }
# 选的语言记不进 `desktop.json`：这次照样换，下次启动时还是原来的。
error-settings = 语言的选择没能记下来（{ $path }）：{ $error }

status-exit-warning = 直连保护待检查
status-exit-waiting = 等待公司出口
exit-title = 公司出口
exit-local = 本地直连
exit-locked = 公司网络
exit-choose = 选择出口
exit-offline = 离线
exit-hint = 手动选择一台网关。断线时只重连所选网关。
exit-routed = 已连接网关。
exit-waiting = 等待网关和本机路由就绪，保护范围内禁止直出。
exit-blocked = 公司转发已拒绝，保护范围内仍禁止直出。
exit-guard-unknown = 无法确认直连保护，暂停敏感操作并检查本机防火墙。
exit-unsupported = 当前 Core 不支持公司出口。请更新 Linux、macOS 或 Windows 客户端。
exit-needs-network = 请在客户端启用虚拟网卡和防火墙，并关闭网关服务。
exit-off = 关闭公司出口
exit-question = 恢复本地直连？
exit-detail = 关闭后，本机应用将使用当前网络的公网 IP。公司出口断开时的直连保护也会解除。
exit-confirm = 恢复本地直连
exit-phase-off = 已关闭
exit-phase-arming = 建立保护
exit-phase-protected = 保护中
exit-phase-preparing = 准备切换
exit-phase-finishing = 切换收尾
exit-phase-releasing = 解除中
exit-phase-review = 待核查
exit-guard-partial = 保护不完整，部分流量可能直出。
exit-releasing = 部分流量可能已恢复直出。清理未完成时可重试。
exit-full = 全局公司出口
exit-subnets = 仅公司内网
exit-lan-on = 允许局域网
exit-lan-off = 禁止局域网
exit-granted = 已授权
exit-revoked = 已撤权
exit-unverified = 授权未核实
exit-cached = 控制器离线，使用缓存
exit-all-domains = 所有域名
exit-apply-hint = 点网关应用设置。公司网段优先于局域网。
exit-change-question = 切换公司出口设置？
exit-change-detail = 仅公司内网模式会恢复公网和非公司域名的本地访问。允许局域网或更换网关后，新保护范围外的地址也可直出。
exit-change-confirm = 应用更改
exit-settings = 网络设置
exit-troubleshoot = 网络故障排查
exit-recover-hint = 仅在 Core 已停止且正常关闭失败时使用。需要管理员权限。
exit-recover = 紧急恢复
exit-recover-question = 解除保护并恢复本地直出？
exit-recover-detail = 将清除公司出口选择、DNS、专用路由和防火墙保护。Core 仍在运行时不会执行。
exit-recover-why = 解除公司出口保护并恢复本地直出
exit-recovered = 已关闭公司模式。DNS、路由、防火墙和恢复记录已清理。
exit-last = 当前保护未核实。上次检查 { $at } · { $state }
exit-unchecked = 上游未核实
exit-denied = 拒绝
exit-wait = 等待
exit-paused = 暂停
exit-ipv6-block = 阻断
exit-dns-failed = 本机解析器故障，暂停解析
exit-ready = 可转发
exit-partial = 部分可用
exit-cleaning = 清理中
exit-gateway = 本机作为公司网关

# 桌面程序独立更新，不动节点服务。
update-check = 检查桌面程序更新
update-checking = 正在检查桌面程序更新…
update-downloading = 正在更新桌面程序到 { $version }…
update-fetch-failed = 暂时无法下载桌面更新，请稍后重试。
update-invalid = 桌面更新未通过验证，已保留原版本。
update-install-failed = 无法安装桌面更新，请检查安装目录的写入权限和可用空间。
update-ready = 桌面程序 { $version } 已下载，重启桌面程序即可安装。
update-restart = 立即重启
update-startup-failed = 新版启动失败，已保留原版本。可手动重试。
update-restart-version = 重启桌面程序以使用 { $version }
update-retry = 重试桌面程序更新
