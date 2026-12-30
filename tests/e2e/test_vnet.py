#!/usr/bin/env python3
"""虚拟网卡：每个节点一块，本机的程序用虚拟 IP 访问别的节点，IP 包作为连接上的数据报在节点之间走。

    python3 tests/e2e/test_vnet.py [场景名...]

实验环境的命名空间里没有特权，但在自己的用户和网络命名空间里 TUN 网卡、地址、路由和防火墙规则都建得了，节点就在这里装上、拆掉。
客户端都是不改的程序（ping、curl、dig、Python 的套接字），不经任何代理。

- basics：ping（第一个不丢）、TCP 的客户端和服务按虚拟 IP 和按名字、服务看到的来源是对端的虚拟 IP、50MB 完整、UDP、
  不是节点的地址当场"主机不可达"、没开的端口当场"连接被拒绝"、大的 ping 照通、不许分片的大包得到正确的"太大"、
  状态命令、节点停下之后系统和装之前一样。
- rules：访问规则只允许 a 访问 b：a 发起的照常（TCP、ping、UDP 的问答，比 MTU 大、切成了片的也通），b 发起的连不上；
  对端发来的新会话在本节点被丢掉。
- relay：两个节点之间不通，经 relay：ping 和 20MB。
- tcp_relay：一端用不了 UDP，连接经 relay 的 TCP 中转：ping 和 20MB。
- tcp_relay_flood：同上，那一端的线路只有 2 Mbit/s：两个方向各灌 20 Mbit/s 的 UDP 时，到 relay 的那条 TCP 不被当作断了，
  灌完之后两秒之内 ping 又通。
- nat：两端都在 NAT 后面：ping 和 20MB。
- bundling：直连的两个节点之间一串很密的小包合起来发，线上的包数只有几分之一，一个不丢；网络的开关关着时一个包一个包地发。
- offload：网卡和内核之间一大块一大块地交接（Linux 的分段卸载）：一条 TCP 流在两头的虚拟网卡上只有几分之一的包数，内容一个字节不差；
  内核切的、程序一个个发的 UDP 包都按原样到；一头 `i3t set offload off` 之后那一头一个包一个包地交接，两头照样通。
- firewall：开关开着时，默认拒绝入站的防火墙（iptables 的 INPUT 策略是 DROP）也让别的节点进来；从真网卡来、冒充虚拟 IP 的包被丢掉。
  开关关着时 `nft list ruleset` 和 `iptables-save` 装之前、装着、拆之后都一样，冒充的包照样进来（防火墙由这台机器自己管）。
- privilege：没有 CAP_NET_ADMIN、没有 /dev/net/tun：不装，状态说为什么，代理照常。
- overlap：本机在一个和地址段重叠的网络里：不装，说出和谁重叠，那个网络照常。appears：装着的时候才重叠：拆掉；重叠没了再装上。
  overlap_lan：两个节点在同一个和地址段重叠的局域网里：都不装，照样靠局域网信标找到对方，经局域网里的地址直连。
  renumbered：装着网卡、经局域网直连的两个节点，局域网换成了一个和地址段重叠的网段：拆掉网卡，经新的地址直连；
  地址段不重叠了再装上，那个地址不再当直连地址。
- own_port：节点自己的 UDP 端口的包不进覆盖网：从虚拟网卡上读到的、源是这个端口的不发，对端经覆盖网发往这个端口的不收。
- leftover：kill -9 之后网卡没了、规则留着；再启动换掉而不是多一份；节点没运行时 `i3t set network off` 拆掉；关着启动什么都不装。
- restart：经虚拟网卡的 TCP 会话开着时重启节点程序，会话不断。
- forward：监听在本节点虚拟 IP 上的端口转发（目标是本节点的回环服务、目标是另一个节点）经网卡可达；经流照旧可达。
- lan：Linux 的弱主机模型。局域网里的机器用它自己的地址、把虚拟 IP 指到 a（`rp_filter` 开着）：连不上 a 虚拟 IP 上的服务和端口转发，
  UDP 也进不来；像 Docker 那样接在 a 后面、经 a 伪装出去的"容器"访问别的节点照常，连不了 a 自己的虚拟 IP。防火墙开关关着时，
  虚拟 IP 上的服务由这台机器自己管（进得来），端口转发自己不收从别的网卡来的连接。lan_iptables：同 lan，a 找不到 nft，
  防冒充是 raw 表里的两条 iptables 规则（读回来的写法和程序认的一样，停下之后拆干净）。lan_old_nft：同 lan_iptables，
  a 的 nft 在，却装不上防冒充的表（像 nftables 0.9.0 那样不认 `priority raw`）：照样改用 raw 表里的两条。
- accept_rule：a 找不到 iptables（像精简的容器）。内核里确实没有 iptables 的 filter 表时放行规则不需要；用的宿主机网络里
  ufw 那样的规则经 iptables-nft 或 iptables-legacy 填了 INPUT 链时，别的节点进不来，状态照实说放行添加失败（未找到 iptables）；
  连 nft 也没有、看不了时也这么说。
- legacy_raw：a 的 iptables 是旧的 xtables 后端，nft 在：装上、读状态、拆掉都不去列 raw 表，内核里不会因此多出一张 raw 表。
- hostile：b 不能访问 a，它在自己的机器上用原始套接字经虚拟网卡往 a 发拼不齐的 IP 分片（还有切开的 TCP、凑得齐但后一片带着
  内核会先扔掉的坏选项的）和伪造的 ICMP"需要分片"
  （说的是 a 发往别处的包）：a 的内核拼片缓存不被占用，a 到别处的路径 MTU 不被改成 552；b 的内核回给 a 的真的"端口不可达"照常。
- managed：由 controller 管理：状态在节点详情里；一个节点关着网卡，别的节点发给它的包当场"不可达"；`i3t hosts`；
  管理员改网络给虚拟网卡定的默认 MTU 和分段卸载的开关，节点不重启、自己把网卡重装成新的样子，本机另设了 MTU 的不跟着变。
- legacy：配置文件里的 `[intercept]` 不让节点起不来；以前的透明访问留下的规则和网卡被拆掉，网卡照常装上。
"""

from __future__ import annotations

import contextlib
import json
import os
import re
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Iterator

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lab as lablib  # noqa: E402
from harness import (  # noqa: E402
    TICKER_DIRECT, Checks, Controller, Node, add_node_config, binary, current_route, dial, eventually_value, firewall_rules,
    private_hosts_file, send_checked, settled_snapshot, snapshot_difference, start_digest_server, start_ticker, start_udp_echo,
    start_whoami, system_snapshot, tail, udp_dial, use_nameserver, vnet_dropped, vnet_ready, without_empty_filter,
)
from lab import Lab, NatKind, Shape, isolate, private_link, wait_until  # noqa: E402

# 当场失败的（ICMP 不可达、RST）不到一秒。
FAST = 1.0
MB = 1_000_000


def i3t(node: Node, *args: str) -> subprocess.CompletedProcess:
    return node.i3t(*args)


def wait_status(node: Node, needle: str, timeout: float = 10) -> str:
    """等 `i3t status` 输出里出现 `needle`，返回最后一次的输出。日志先写、Core 的状态稍后才从 Starting 变成 Running。"""
    return eventually_value(lambda: i3t(node, "status").stdout, lambda out: needle in out, timeout=timeout, interval=0.2)


def ping(node: Node, address: str, *args: str, count: int = 3) -> subprocess.CompletedProcess:
    return node.host.run("ping", "-c", str(count), "-W", "2", "-i", "0.2", *args, address, check=False)


def received(done: subprocess.CompletedProcess) -> int:
    found = re.search(r"(\d+) received", done.stdout)
    return int(found.group(1)) if found else 0


def installed(t: Checks, *nodes: Node) -> bool:
    ok = True
    for node in nodes:
        ok &= t.check(f"{node.name} 的虚拟网卡装好了", vnet_ready(node) == "installed", tail(node.read_log()))
    return ok


def comparable(snapshot: dict[str, str]) -> dict[str, str]:
    """系统快照里去掉 iptables 插第一条规则时建的、删掉规则之后空着留下的 `ip filter` 表（见 `without_empty_filter`）。"""
    return {**snapshot, "nft": without_empty_filter(snapshot["nft"])}


def pair(lab: Lab, work: Path) -> tuple[Node, Node]:
    a, b = Node(lab.host("a"), work, 1), Node(lab.host("b"), work, 2)
    return a, b


def start_pair(a: Node, b: Node, **peer_options) -> None:
    a.start_static(a.netmap(peers=[b.as_peer(**peer_options)]))
    b.start_static(b.netmap(peers=[a.as_peer(**peer_options)]))


def basics(lab: Lab, work: Path, t: Checks) -> None:
    """两个公网节点直连。"""
    a, b = pair(lab, work)
    before = settled_snapshot(a.host)
    start_whoami(b.host, 8080)
    start_digest_server(b.host, 9000)
    start_udp_echo(b.host, 5353)
    start_pair(a, b)
    if not installed(t, a, b):
        return
    first = ping(a, b.virtual_ip, count=1)
    t.check("第一个 ping 就通（连接建起来的那一会儿它排着，没有丢）", received(first) == 1, first.stdout + first.stderr)
    pings = ping(a, b.virtual_ip, count=5)
    t.check("ping 对端的虚拟 IP：对端的内核回答", received(pings) == 5, pings.stdout)
    back = ping(b, a.virtual_ip, count=2)
    t.check("反方向也通", received(back) == 2, back.stdout)
    own = ping(a, a.virtual_ip, count=1)
    t.check("ping 自己的虚拟 IP：本机回答", received(own) == 1, own.stdout)

    seen = a.host.run("curl", "-sS", "--max-time", "10", f"http://{b.virtual_ip}:8080/", check=False)
    t.check("按虚拟 IP：curl 不配代理连到 b 上的服务", seen.returncode == 0, seen.stderr.strip())
    t.check("b 上的服务看到的来源是 a 的虚拟 IP", seen.stdout == a.virtual_ip, f"看到 {seen.stdout!r}")
    use_nameserver(a.virtual_ip)
    answer = a.host.run("dig", "+short", "+time=2", "+tries=1", f"@{a.virtual_ip}", "b.lab.i3t", check=False).stdout.strip()
    t.check("名字服务：b.lab.i3t 是 b 的虚拟 IP", answer == b.virtual_ip, answer)
    refused = a.host.run("dig", "+time=2", "+tries=1", f"@{a.virtual_ip}", "example.com", check=False).stdout
    t.check("名字服务只答网络自己的域名，别的名字回 REFUSED", "status: REFUSED" in refused, refused[-300:])
    from_peer = b.host.run("dig", "+time=2", "+tries=1", f"@{a.virtual_ip}", "b.lab.i3t", check=False)
    t.check("名字服务不回答别的节点来的查询", "status: NOERROR" not in from_peer.stdout, from_peer.stdout[-300:])
    by_name = a.host.run("curl", "-sS", "--max-time", "10", "http://b.lab.i3t:8080/", check=False)
    t.check("按名字：curl http://b.lab.i3t:8080/ 不配代理也能用", by_name.stdout == a.virtual_ip, f"{by_name.stdout!r} {by_name.stderr.strip()}")

    big = send_checked(a.host, b.virtual_ip, 9000, 50 * MB)
    t.check("TCP 发 50MB：一个字节不差", big.get("ok") is True, str(big))
    t.check("TCP 的分段长度按网卡的 MTU（1280）定，应用不用管", 0 < big.get("mss", 0) <= 1240, str(big))
    echoed = udp_dial(a.host, b.virtual_ip, 5353, b"ping")
    t.check("UDP：报文到了 b 上的服务，它看到的来源是 a 的虚拟 IP",
            bytes.fromhex(echoed.get("data", "")).startswith(a.virtual_ip.encode()), str(echoed))
    t.check("UDP：回答的来源是 b 的虚拟 IP 和那个端口", echoed.get("source") == f"{b.virtual_ip}:5353", str(echoed))

    nobody = dial(a.host, "10.66.0.9", 8080, limit=5)
    t.check("不是节点的地址：当场\"主机不可达\"，不是等超时", nobody.get("error") == "OSError" and nobody["seconds"] < FAST, str(nobody))
    unreachable = ping(a, "10.66.0.9", count=1)
    t.check("ping 不是节点的地址：当场说不可达", "Unreachable" in unreachable.stdout, unreachable.stdout)
    closed = dial(a.host, b.virtual_ip, 8999, limit=5)
    t.check("对端没开的端口：对端的内核当场拒绝", closed.get("error") == "ConnectionRefusedError" and closed["seconds"] < FAST, str(closed))
    large = ping(a, b.virtual_ip, "-s", "4000", count=2)
    t.check("比 MTU 大的 ping（4000 字节）照通：本机的内核切开，对端拼回去", received(large) == 2, large.stdout + large.stderr)
    dont = a.host.run("ping", "-c", "1", "-W", "2", "-M", "do", "-s", "1300", b.virtual_ip, check=False)
    said = dont.stdout + dont.stderr
    t.check("不许分片的大包：本机的内核当场说太大（MTU 1280），不是没有回音", "mtu=1280" in said or "Message too long" in said, said)
    t.check("i3t ping 照常", i3t(a, "ping", "b", "--count", "2").returncode == 0)

    status = i3t(a, "network", "status").stdout
    t.check("i3t network status 列出装了什么",
            all(part in status for part in ("已启用", "i3t0 10.66.0.1/16", "table ip i3t0", "-i i3t0，INPUT 的第 1 条", "放行已启用")), status)
    overall = i3t(a, "status").stdout
    t.check("i3t status 里有虚拟网卡的状态和计数", "虚拟网卡" in overall and "已启用" in overall and "发 " in overall, overall[-600:])

    a.stop()
    after = system_snapshot(a.host)
    t.check("节点停下之后，网卡、地址、路由和规则和装之前一样", comparable(after) == comparable(before), snapshot_difference(before, after))
    gone = ping(b, a.virtual_ip, count=1)
    t.check("拆掉之后不再通", received(gone) == 0)
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log()), sep="\n  ---\n")


def rules(lab: Lab, work: Path, t: Checks) -> None:
    """访问规则只允许 a 访问 b（a -> b）。c 自以为可以访问 a（它的 netmap 和 a 的对不上），a 照样只放回包。"""
    a, b, c = Node(lab.host("a"), work, 1), Node(lab.host("b"), work, 2), Node(lab.host("c"), work, 3)
    for host in (a.host, b.host):
        start_whoami(host, 8080)
        start_udp_echo(host, 5353)
    a.start_static(a.netmap(peers=[b.as_peer(inbound=False), c.as_peer(inbound=False)]))
    b.start_static(b.netmap(peers=[a.as_peer(outbound=False)]))
    c.start_static(c.netmap(peers=[a.as_peer()]))
    if not installed(t, a, b, c):
        return
    t.check("a 发起的 ping 通", received(ping(a, b.virtual_ip)) == 3)
    seen = a.host.run("curl", "-sS", "--max-time", "10", f"http://{b.virtual_ip}:8080/", check=False)
    t.check("a 发起的 TCP 通", seen.stdout == a.virtual_ip, f"{seen.stdout!r} {seen.stderr.strip()}")
    echoed = udp_dial(a.host, b.virtual_ip, 5353, b"query")
    t.check("a 发起的 UDP 问答通（回答靠本节点记下的会话进来）", echoed.get("source") == f"{b.virtual_ip}:5353", str(echoed))
    # 比 MTU 大的：两个方向都被内核切成片，b 那边攒齐了才交给内核，a 这边按第一片认出是回答。
    large = udp_dial(a.host, b.virtual_ip, 5353, b"q" * 4000)
    answer = bytes.fromhex(large.get("data", ""))
    t.check("a 发起的 UDP 问答，比 MTU 大（切成了片）也通", answer == a.virtual_ip.encode() + b"|" + b"q" * 4000, str(large)[:300])
    t.check("a 发起的大 ping（切成了片）通", received(ping(a, b.virtual_ip, "-s", "3000", count=2)) == 2)

    syn = dial(b.host, a.virtual_ip, 8080, limit=5)
    t.check("b 发起的 TCP：b 自己当场拒绝（被管理员禁止）", syn.get("error") == "OSError" and syn["seconds"] < FAST, str(syn))
    t.check("b 发起的 ping 不通", received(ping(b, a.virtual_ip, count=1)) == 0)
    dropped = vnet_dropped(a, "not_allowed")
    unasked = udp_dial(b.host, a.virtual_ip, 5353, b"unasked", tries=2)
    t.check("b 发起的 UDP 不通", "data" not in unasked, str(unasked))
    sneaky = dial(c.host, a.virtual_ip, 8080, limit=3)
    t.check("c 以为可以访问 a：它的 TCP 握手在 a 那里被丢掉，连不上", "connected" not in sneaky, str(sneaky))
    t.check("a 数到了被丢掉的新会话", vnet_dropped(a, "not_allowed") >= dropped + 2, str(vnet_dropped(a, "not_allowed")))
    t.check("a 发起的照常，不受影响", received(ping(a, c.virtual_ip, count=1)) == 1)
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log()), sep="\n  ---\n")


def carried(t: Checks, a: Node, b: Node, what: str, size: int = 20 * MB) -> None:
    """a 和 b 之间：ping 和一次核对过的传输。"""
    start_digest_server(b.host, 9000)
    pings = ping(a, b.virtual_ip, count=3)
    t.check(f"{what}：ping 通", received(pings) >= 2, pings.stdout + pings.stderr)
    sent = send_checked(a.host, b.virtual_ip, 9000, size, timeout=240)
    t.check(f"{what}：TCP 发 {size // MB}MB 一个字节不差", sent.get("ok") is True, str(sent))
    print(f"  {what}：{size // MB}MB 用了 {sent.get('seconds')} 秒，路是 {current_route(a, b)}")


# 往一个地址按固定的速率发 UDP，不管对面收不收。参数：目的地址、Mbit/s、秒。
UDP_FLOOD = r'''
import socket, sys, time
target, mbit, seconds = sys.argv[1], float(sys.argv[2]), float(sys.argv[3])
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
payload = bytes(1200)
gap = len(payload) * 8 / (mbit * 1e6)
start, sent = time.monotonic(), 0
while (now := time.monotonic() - start) < seconds:
    while sent < now / gap:
        try:
            sock.sendto(payload, (target, 9))
        except OSError:
            pass
        sent += 1
    time.sleep(0.001)
'''


def survives_flood(t: Checks, sender: Node, target: Node, leg: Node, what: str) -> None:
    """`sender` 经虚拟网卡往 `target` 灌一条比线路宽十倍的 UDP 流：`leg` 到 relay 的那条 TCP 不能因此被当作断了。

    经 relay 的路上网络包是连接的数据报，量有连接的拥塞控制管着。要是不进连接、单独封好了就发（直连时是这样），
    没有人管量的包会把这条 TCP 灌满：到 relay 的保活等不到回答，连续三次那条 TCP 就被拆掉重连，每六七秒一次；
    不拆的话里面的东西也要晚几秒才到。"""
    mark = len(leg.read_log())
    sender.host.run(sys.executable, "-c", UDP_FLOOD, target.virtual_ip, "20", "20")
    during = leg.read_log()[mark:]
    t.check(f"{what}：到 relay 的 TCP 没有被当作断了", "TCP 中转不可用" not in during,
            tail("\n".join(line for line in during.splitlines() if " INFO " in line), 6))


def relayed_pair(lab: Lab, work: Path, *, a_host, b_host) -> tuple[Node, Node, Node]:
    r = Node(lab.host("r"), work, 9, declare=("relay",))
    a, b = Node(a_host, work, 1), Node(b_host, work, 2)
    r.start_static(r.netmap(me={"relay": {}}, relays=[r.as_relay()], relay_clients=[a, b, r]))
    a.start_static(a.netmap(peers=[b.as_peer(attached=[(r, 5)])], relays=[r.as_relay()]))
    b.start_static(b.netmap(peers=[a.as_peer(attached=[(r, 5)])], relays=[r.as_relay()]))
    return a, b, r


def relay(lab: Lab, work: Path, t: Checks) -> None:
    """a 和 b 之间什么都不通，经 relay。"""
    a_host, b_host = lab.host("a"), lab.host("b")
    isolate(a_host, b_host)
    isolate(b_host, a_host)
    a, b, _ = relayed_pair(lab, work, a_host=a_host, b_host=b_host)
    if installed(t, a, b):
        carried(t, a, b, "经 relay")
        t.check("走的确实是 relay", current_route(a, b).startswith("经 relay"), current_route(a, b))
    if t.failures:
        print(tail(a.read_log(), 20), tail(b.read_log()), sep="\n  ---\n")


def tcp_relay(lab: Lab, work: Path, t: Checks) -> None:
    """b 用不了 UDP：它到 relay 的那一段是 TCP，连接在那一段装进 TCP，包照样是连接上的数据报。"""
    a_host, b_host = lab.host("a"), lab.host("b")
    b_host.block_udp()
    a, b, _ = relayed_pair(lab, work, a_host=a_host, b_host=b_host)
    if installed(t, a, b):
        wait_until(lambda: "经 TCP" in b.read_log() or "TCP" in b.read_log(), timeout=20, what="b 经 TCP 挂上 relay")
        carried(t, a, b, "经 TCP 中转")
    if t.failures:
        print(tail(a.read_log(), 20), tail(b.read_log()), sep="\n  ---\n")


def tcp_relay_flood(lab: Lab, work: Path, t: Checks) -> None:
    """b 用不了 UDP，线路只有 2 Mbit/s：经虚拟网卡灌一条宽十倍的 UDP 流，它到 relay 的那条 TCP 不被当作断了。"""
    a_host, b_host = lab.host("a"), lab.host("b")
    b_host.block_udp()
    # 从一开始就限着。先跑满再限的话，连接的拥塞控制还记着原来的带宽，限下来的头几秒照那个数发，那是另一回事。
    b_host.shape(Shape(rtt_ms=20, rate_mbit=2))
    a, b, _ = relayed_pair(lab, work, a_host=a_host, b_host=b_host)
    if installed(t, a, b):
        wait_until(lambda: "中转会话建立（TCP）" in b.read_log(), timeout=20, what="b 经 TCP 挂上 relay")
        t.check("灌之前 ping 通", received(ping(b, a.virtual_ip, count=3)) >= 2)
        survives_flood(t, b, a, b, "b 往外灌（它自己到 relay 的那条 TCP）")
        survives_flood(t, a, b, b, "a 往 b 灌（relay 发给 b 的那条 TCP）")
        b_host.shape(None)
        # 线路上排着的东西要一点时间走完。没有人管量的包灌过的话要好几秒，这里只给两秒。
        deadline = time.monotonic() + 2
        while not (back := received(ping(b, a.virtual_ip, "-W", "1", count=1)) == 1) and time.monotonic() < deadline:
            pass
        t.check("灌完之后两秒之内 ping 又通", back)
    if t.failures:
        print(tail(a.read_log(), 20), tail(b.read_log()), sep="\n  ---\n")


# 一个接一个地发小的 UDP 包（IP 包 48 字节）。参数：目的地址、个数、每秒几个。
SMALL_PACKETS = r'''
import socket, sys, time
target, count, rate = sys.argv[1], int(sys.argv[2]), float(sys.argv[3])
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
start, sent = time.monotonic(), 0
while sent < count:
    due = min(count, int((time.monotonic() - start) * rate) + 1)
    while sent < due:
        sock.sendto(bytes(20), (target, 9))
        sent += 1
    time.sleep(0.0002)
'''


def device_counter(node: Node, device: str, name: str) -> int:
    return int(node.host.run("sh", "-c", f"cat /sys/class/net/{device}/statistics/{name}").stdout.split()[0])


def small_packets(a: Node, b: Node, count: int, work: Path) -> tuple[int, int]:
    """a 往 b 的虚拟 IP 发 `count` 个小 UDP 包，每秒四千个。返回（a 的真网卡因此发出去多少个包，b 上的程序收到多少个）。

    数的是 b 上的程序收到的，不是 b 的虚拟网卡被写了几次：节点把一批里同一对端口的包合成一个大的写进网卡时，
    一次写里有好几个包。"""
    ping(a, b.virtual_ip, count=2)
    time.sleep(0.5)
    out = work / "small-packets.json"
    out.unlink(missing_ok=True)
    sink = b.host.spawn(sys.executable, "-c", UDP_SERIES_SINK, "9", str(count), str(out))
    wait_until(lambda: ":9 " in b.host.run("ss", "-lnu").stdout, what="b 上收小包的程序启动")
    before = device_counter(a, "up0", "tx_packets")
    a.host.run(sys.executable, "-c", SMALL_PACKETS, b.virtual_ip, str(count), "4000")
    sink.wait(timeout=45)
    return device_counter(a, "up0", "tx_packets") - before, len(json.loads(out.read_text()))


def bundling(lab: Lab, work: Path, t: Checks) -> None:
    """直连的两个节点之间一串很密的小包：合起来发，线上的包数少得多；网络的开关关着时一个包一个包地发。"""
    a, b = pair(lab, work)
    # 真网卡上关掉分段卸载：不关的话内核把一次交下去的几个包记成一个，数不出线上到底走了几个。
    offload = a.host.run("ethtool", "-K", "up0", "tx-udp-segmentation", "off", "gso", "off", check=False)
    if offload.returncode != 0:
        print(f"  跳过：这台机器上关不掉分段卸载，数不了线上的包（{offload.stderr.strip() or '没有 ethtool'}）")
        return
    count = 2000
    start_pair(a, b)
    if installed(t, a, b):
        wait_until(lambda: current_route(a, b).startswith("直连"), timeout=20, what="a 到 b 直连")
        on_wire, delivered = small_packets(a, b, count, work)
        print(f"  开关开着：{count} 个小包，线上 {on_wire} 个包，对面收到 {delivered} 个")
        t.check("合起来发：一个不丢", delivered >= count, f"对面的程序收到 {delivered} 个")
        t.check("合起来发：线上的包不到小包数的一半", on_wire < count // 2, f"线上 {on_wire} 个")
        idle = ping(a, b.virtual_ip, count=5)
        t.check("稀的包照旧：ping 不丢", received(idle) == 5, idle.stdout)

    # 同一对节点换一份开关关着的 netmap 重新起来。
    for node in (a, b):
        node.stop()
    off = lambda netmap: {**netmap, "network": {**netmap["network"], "bundle_small_packets": False}}  # noqa: E731
    a.start_static(off(a.netmap(peers=[b.as_peer()])))
    b.start_static(off(b.netmap(peers=[a.as_peer()])))
    if installed(t, a, b):
        wait_until(lambda: current_route(a, b).startswith("直连"), timeout=20, what="a 到 b 直连")
        on_wire, delivered = small_packets(a, b, count, work)
        print(f"  开关关着：{count} 个小包，线上 {on_wire} 个包，对面收到 {delivered} 个")
        t.check("开关关着：一个包一个包地发", on_wire >= count, f"线上 {on_wire} 个")
        t.check("开关关着：一个不丢", delivered >= count, f"对面的程序收到 {delivered} 个")
    if t.failures:
        print(tail(a.read_log(), 20), tail(b.read_log()), sep="\n  ---\n")


# 往一个地址发一串 1000 字节的 UDP 包，每个包里全是它的序号。前 `blocks` 个一次交给内核、让它切（UDP_SEGMENT）：
# 内核给虚拟网卡 UDP 的大块时，到网卡上的是没切的一大块。内核不肯这样发时一个一个地发，结果里说明。后 `singles` 个一个一个地发。
UDP_BLOCKS = r'''
import json, socket, sys
target, port, blocks, singles = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
UDP_SEGMENT, SIZE = 103, 1000
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.connect((target, port))
packets = [bytes([index]) * SIZE for index in range(blocks + singles)]
refused = None
try:
    # 很老的内核不认这个选项：那样连设都设不上，也就不用设回去。
    sock.setsockopt(socket.IPPROTO_UDP, UDP_SEGMENT, SIZE)
    try:
        sock.send(b"".join(packets[:blocks]))
    finally:
        sock.setsockopt(socket.IPPROTO_UDP, UDP_SEGMENT, 0)
except OSError as error:
    refused = str(error)
for packet in packets[0 if refused else blocks:]:
    sock.send(packet)
print(json.dumps({"refused": refused}))
'''

# 收上面那一串：每个包的序号、长度、内容是不是全是序号，写进一个文件。收够了，或者三秒没有新的，就结束。
UDP_SERIES_SINK = r'''
import json, socket, sys
port, expected, out = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.bind(("0.0.0.0", port))
sock.settimeout(30)
seen = []
try:
    while len(seen) < expected:
        data = sock.recv(65535)
        sock.settimeout(3)
        seen.append([data[0], len(data), data == bytes([data[0]]) * len(data)])
except socket.timeout:
    pass
with open(out, "w") as result:
    json.dump(seen, result)
'''


def offload_of(node: Node) -> str:
    """节点的日志里，它的虚拟网卡（最近建的那一次）和内核之间谈下来的交接办法：off、tcp 或者 tcp+udp。"""
    found = re.findall(r"虚拟网卡建好了.*?offload=(\S+)", re.sub(r"\x1b\[[0-9;]*m", "", node.read_log()))
    return found[-1] if found else "?"


def stream_counted(t: Checks, sender: Node, receiver: Node, what: str, size: int = 20 * MB) -> tuple[int, int]:
    """`sender` 经虚拟网卡给 `receiver` 发一条核对过的 TCP 流。返回（`sender` 的内核交给它的网卡几次，`receiver` 的节点往网卡里写了几次）。"""
    before = device_counter(sender, "i3t*", "tx_packets"), device_counter(receiver, "i3t*", "rx_packets")
    sent = send_checked(sender.host, receiver.virtual_ip, 9000, size, timeout=240)
    t.check(f"{what}：TCP 发 {size // MB}MB 一个字节不差", sent.get("ok") is True, str(sent))
    counted = device_counter(sender, "i3t*", "tx_packets") - before[0], device_counter(receiver, "i3t*", "rx_packets") - before[1]
    print(f"  {what}：{size // MB}MB 用了 {sent.get('seconds')} 秒，{sender.name} 的网卡读了 {counted[0]} 次，{receiver.name} 的网卡写了 {counted[1]} 次")
    return counted


def udp_series(t: Checks, sender: Node, receiver: Node, work: Path, what: str, *, port: int, blocks: int = 20, singles: int = 60) -> None:
    """`sender` 给 `receiver` 发一串 UDP 包（见 `UDP_BLOCKS`）：个数、顺序、每个包的内容都不变。"""
    out = work / f"udp-{port}.json"
    sink = receiver.host.spawn(sys.executable, "-c", UDP_SERIES_SINK, str(port), str(blocks + singles), str(out))
    wait_until(lambda: f":{port} " in receiver.host.run("ss", "-lnu").stdout, what=f"{receiver.name} 上收 UDP 的程序启动")
    done = sender.host.run(sys.executable, "-c", UDP_BLOCKS, receiver.virtual_ip, str(port), str(blocks), str(singles), check=False)
    said = json.loads(done.stdout) if done.stdout.strip() else {"refused": done.stderr.strip()[-200:]}
    sink.wait(timeout=45)
    seen = json.loads(out.read_text())
    intact = all(length == 1000 and whole for _, length, whole in seen)
    t.check(f"{what}：{blocks + singles} 个 UDP 包一个不少、顺序不变、内容不变",
            [index for index, _, _ in seen] == list(range(blocks + singles)) and intact, f"收到 {len(seen)} 个：{[index for index, _, _ in seen][:40]}")
    if offload_of(sender) != "off":
        t.check(f"{what}：程序一次交给内核、让它切的一大块 UDP 也发得出去", said.get("refused") is None, str(said))


def offload(lab: Lab, work: Path, t: Checks) -> None:
    """直连的两个节点：先都照默认的一大块一大块地交接，再让 a 关掉。"""
    a, b = pair(lab, work)
    for node in (a, b):
        start_digest_server(node.host, 9000)
    start_pair(a, b)
    if not installed(t, a, b):
        return
    wait_until(lambda: current_route(a, b).startswith("直连"), timeout=20, what="a 到 b 直连")
    kinds = offload_of(a), offload_of(b)
    t.check("默认开着：两头的内核都给大块", all(kind in ("tcp", "tcp+udp") for kind in kinds), str(kinds))
    print(f"  交接办法：a {kinds[0]}，b {kinds[1]}")
    # 一个包一个包地交接的话，20MB 至少是这么多个满长的包。
    one_by_one = 20 * MB // 1240
    for sender, receiver in ((a, b), (b, a)):
        read, written = stream_counted(t, sender, receiver, f"{sender.name} → {receiver.name}")
        t.check(f"{sender.name} → {receiver.name}：内核交给 {sender.name} 的网卡的次数不到包数的四分之一", read < one_by_one // 4, f"{read} 次")
        t.check(f"{sender.name} → {receiver.name}：{receiver.name} 往网卡里写的次数不到包数的一半", written < one_by_one // 2, f"{written} 次")
    udp_series(t, a, b, work, "a → b", port=5400)
    idle = ping(a, b.virtual_ip, count=5)
    t.check("稀的包照旧：ping 不丢", received(idle) == 5, idle.stdout)
    unreachable = ping(a, "10.66.0.9", count=1)
    t.check("回给本机程序的\"不可达\"照样写得进网卡", "Unreachable" in unreachable.stdout, unreachable.stdout)

    # a 关掉，b 不动：两头不一样也通。
    a.stop()
    done = i3t(a, "set", "offload", "off")
    t.check("i3t set offload off：写下了", done.returncode == 0 and "offload" in done.stdout, done.stdout + done.stderr)
    a.start_static(a.netmap(peers=[b.as_peer()]))
    if not installed(t, a):
        return
    t.check("a 关掉之后一个包一个包地交接，b 照旧", (offload_of(a), offload_of(b)) == ("off", kinds[1]), f"{offload_of(a)} {offload_of(b)}")
    read, _ = stream_counted(t, a, b, "a（关着）→ b")
    t.check("a（关着）→ b：内核一个包一个包地交给 a 的网卡", read >= one_by_one, f"{read} 次")
    _, written = stream_counted(t, b, a, "b → a（关着）")
    t.check("b → a（关着）：a 一个包一个包地往网卡里写", written >= one_by_one, f"{written} 次")
    udp_series(t, a, b, work, "a（关着）→ b", port=5401)
    udp_series(t, b, a, work, "b → a（关着）", port=5402)
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log()), sep="\n  ---\n")


def nat(lab: Lab, work: Path, t: Checks) -> None:
    """两端都在 NAT 后面，另有一个公网上的 relay。"""
    a_host, b_host = lab.nat("nat-a", NatKind.CONE).host("a"), lab.nat("nat-b", NatKind.CONE).host("b")
    a, b, _ = relayed_pair(lab, work, a_host=a_host, b_host=b_host)
    if installed(t, a, b):
        carried(t, a, b, "两端都在 NAT 后面")
    if t.failures:
        print(tail(a.read_log(), 20), tail(b.read_log()), sep="\n  ---\n")


# 收到一个 UDP 报文就把来源写一行进文件。参数：端口、文件。
UDP_SINK = r"""
import socket, sys
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.bind(("0.0.0.0", int(sys.argv[1])))
while True:
    data, peer = s.recvfrom(2048)
    with open(sys.argv[2], "a") as out:
        out.write(peer[0] + "\n")
"""

# 从一个指定的来源地址发一个 UDP 报文。参数：来源、目的、端口。
UDP_FROM = r"""
import socket, sys
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.bind((sys.argv[1], 0))
s.sendto(b"hello", (sys.argv[2], int(sys.argv[3])))
"""


def spoof_reaches(a: Node, lan, sink: Path, source: str) -> bool:
    """局域网里的那台机器以 `source` 为来源发一个 UDP 报文给 a 在那个局域网里的地址，a 上的服务收到了没有。"""
    before = sink.read_text() if sink.exists() else ""
    lan.run(sys.executable, "-c", UDP_FROM, source, "192.168.77.1", "7777")
    time.sleep(0.5)
    after = sink.read_text() if sink.exists() else ""
    return after.count(source) > before.count(source)


def firewall(lab: Lab, work: Path, t: Checks) -> None:
    """开关开着：默认拒绝入站的 INPUT 也让别的节点进来，冒充虚拟 IP 的包被丢掉。开关关着：规则一条也不碰。"""
    a, b = pair(lab, work)
    lan = private_link(lab, a.host, "lan", "192.168.77.0/24")
    # 冒充的包要真的走到 a：a 不按来源查回去的路（很多发行版的默认是宽松的），局域网那台机器另有一个地址段里的地址。
    for key in ("all", "default", "p-lan"):
        a.host.run("sysctl", "-qw", f"net.ipv4.conf.{key}.rp_filter=0")
    lan.run("ip", "addr", "add", "10.66.0.2/32", "dev", "up0")
    sink = work / "sink"
    a.host.spawn(sys.executable, "-c", UDP_SINK, "7777", str(sink))
    start_whoami(a.host, 8080)
    # 像 ufw 那样的默认拒绝：只放行回包、回环、节点自己的 UDP 端口和那个局域网（冒充的包就从那里来）。
    for rule in (["-P", "INPUT", "DROP"], ["-A", "INPUT", "-i", "lo", "-j", "ACCEPT"],
                 ["-A", "INPUT", "-m", "conntrack", "--ctstate", "ESTABLISHED,RELATED", "-j", "ACCEPT"],
                 ["-A", "INPUT", "-p", "udp", "--dport", "20330", "-j", "ACCEPT"], ["-A", "INPUT", "-i", "p-lan", "-j", "ACCEPT"]):
        a.host.run("iptables", *rule)
    start_pair(a, b)
    if installed(t, a, b):
        seen = b.host.run("curl", "-sS", "--max-time", "10", f"http://{a.virtual_ip}:8080/", check=False)
        t.check("INPUT 默认拒绝，别的节点经虚拟网卡照样进得来", seen.stdout == b.virtual_ip, f"{seen.stdout!r} {seen.stderr.strip()}")
        t.check("局域网里来的正常的包照样进来（对照）", spoof_reaches(a, lan, sink, "192.168.77.2"))
        t.check("从真网卡来、冒充虚拟 IP 的包被丢掉", not spoof_reaches(a, lan, sink, "10.66.0.2"), sink.read_text() if sink.exists() else "")
    a.stop()
    b.stop()

    add_node_config(a, "[network]\nfirewall = false\n")
    before = firewall_rules(a.host)
    a.log.write_text("")
    b.log.write_text("")
    start_pair(a, b)
    if installed(t, a):
        t.check("开关关着：装着的时候规则和装之前一样", firewall_rules(a.host) == before, json.dumps(firewall_rules(a.host))[-500:])
        t.check("开关关着：冒充的包不归程序管，照样进来", spoof_reaches(a, lan, sink, "10.66.0.2"))
        own = ping(b, a.virtual_ip, count=1)
        t.check("开关关着：INPUT 的默认拒绝挡住了别的节点（由这台机器自己的防火墙管）", received(own) == 0, own.stdout)
        status = i3t(a, "network", "status").stdout
        t.check("i3t network status 不列规则", "table ip" not in status and "INPUT" not in status, status)
    a.stop()
    t.check("开关关着：拆之后规则和装之前一样", firewall_rules(a.host) == before)
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log()), sep="\n  ---\n")


def privilege(lab: Lab, work: Path, t: Checks) -> None:
    """没有 CAP_NET_ADMIN 的节点、看不到 /dev/net/tun 的节点：不装，说为什么，经本机入口访问照常。"""
    a, b = pair(lab, work)
    start_whoami(b.host, 8080)
    b.start_static(b.netmap(peers=[a.as_peer()]))
    before = settled_snapshot(a.host)
    path = a.state / "static-netmap.json"
    path.write_text(json.dumps(a.netmap(peers=[b.as_peer()])))
    a.proc = a.host.spawn("setpriv", "--bounding-set=-net_admin", "--inh-caps=-net_admin", binary("i3t"), "--state-dir", str(a.state),
                          "run", "--static", str(path), log=a.log)
    t.check("没有 CAP_NET_ADMIN：不装", vnet_ready(a) == "failed", tail(a.read_log()))
    status = wait_status(a, "缺少 CAP_NET_ADMIN")
    t.check("状态说缺 CAP_NET_ADMIN", "缺少 CAP_NET_ADMIN" in status, status[-500:])
    proxied = a.curl(f"http://{b.virtual_ip}:8080/")
    t.check("经本机入口访问 b 照常", proxied.stdout == b.host.ip, f"{proxied.stdout!r} {proxied.stderr.strip()}")
    t.check("系统里什么都没动", comparable(system_snapshot(a.host)) == comparable(before), snapshot_difference(before, system_snapshot(a.host)))
    a.stop()

    a.log.write_text("")
    a.proc = a.host.spawn("unshare", "-m", "sh", "-c", f"mount -t tmpfs tmpfs /dev/net && exec {binary('i3t')} --state-dir {a.state} "
                          f"run --static {path}", log=a.log)
    t.check("没有 /dev/net/tun：不装", vnet_ready(a) == "failed", tail(a.read_log()))
    status = wait_status(a, "无法打开虚拟网卡设备")
    t.check("状态说打不开建网卡用的设备", "无法打开虚拟网卡设备" in status, status[-500:])
    proxied = a.curl(f"http://{b.virtual_ip}:8080/")
    t.check("经本机入口访问 b 照常", proxied.stdout == b.host.ip, f"{proxied.stdout!r} {proxied.stderr.strip()}")
    if t.failures:
        print(tail(a.read_log(), 30))


def overlap(lab: Lab, work: Path, t: Checks) -> None:
    """a 自己就在一个和地址段重叠的内网里（10.66.200.0/24）：什么都不装，说清楚为什么，别的照常。"""
    a, b = pair(lab, work)
    lan = private_link(lab, a.host, "lan", "10.66.200.0/24")
    start_whoami(lan, 8080)
    start_whoami(b.host, 8080)
    before = settled_snapshot(a.host)
    start_pair(a, b)
    t.check("地址段和本机的一个真实网络重叠：不装", vnet_ready(a) == "failed", tail(a.read_log()))
    after = system_snapshot(a.host)
    t.check("网卡、路由和规则一样也没动", comparable(after) == comparable(before), snapshot_difference(before, after))
    expected = "网络的地址段和本机的 10.66.200.1/24 dev p-lan 重叠"
    status = wait_status(a, expected)
    t.check("i3t status 说出和谁重叠", expected in status, status[-500:])
    real = a.host.run("curl", "-sS", "--max-time", "10", "http://10.66.200.2:8080/", check=False)
    t.check("发往那个真实网络的流量照常", real.stdout == "10.66.200.1", f"{real.stdout!r} {real.stderr.strip()}")
    proxied = a.curl(f"http://{b.virtual_ip}:8080/")
    t.check("节点别的功能照常：经本机入口访问 b", proxied.stdout == b.host.ip, f"{proxied.stdout!r} {proxied.stderr.strip()}")
    if t.failures:
        print(tail(a.read_log(), 30))


def overlap_lan(lab: Lab, work: Path, t: Checks) -> None:
    """a 和 b 在同一个和地址段重叠的局域网里（10.66.200.0/24），互相不知道地址，没有 relay 也没有 controller：两边都不装虚拟网卡，
    落在地址段里的就是局域网里的地址，靠局域网信标找到对方、经它直连（#117）。a 另有一块不重叠的网卡，像装了 Docker 的机器：
    有了它，a 的本机地址里就不只有地址段里的那一个，对端在 PONG 里报的"看到的本机地址"要真的对得上才算。"""
    web = lab.host("web")
    start_whoami(web)
    nat = lab.nat("nat-x", NatKind.SYMMETRIC, network="10.66.200.0/24")
    a = Node(nat.host("a"), work, 1)
    b = Node(nat.host("b"), work, 2, declare=("exit",))
    private_link(lab, a.host, "side", "192.168.77.0/24")
    a.start_static(a.netmap(peers=[b.as_peer(endpoints=False, exit=True)], proxies=[a.proxy_to(b)]))
    b.start_static(b.netmap(peers=[a.as_peer(endpoints=False)], me={"exit": {}}))
    t.check("两边的局域网都和地址段重叠：都不装", vnet_ready(a) == "failed" and vnet_ready(b) == "failed", tail(a.read_log()))
    expected = f"网络的地址段和本机的 {a.host.ip}/24 dev up0 重叠"
    status = wait_status(a, expected)
    t.check("i3t status 说出和谁重叠", expected in status, status[-500:])

    # 唯一的路是局域网里的直连：经 b 出得去，就是两边互相找到了。
    seen = eventually_value(lambda: a.curl(f"http://{web.ip}/", via=b, timeout=6).stdout, lambda out: out == nat.ip, timeout=40)
    t.check("a 经 b 出去，目标看到的是 NAT 的公网地址", seen == nat.ip, f"{seen!r}\n{tail(a.read_log(), 10)}")
    lan_direct = f"直连 {b.host.ip}:20330"
    t.check("a 到 b 走的是局域网里的直连地址（在地址段里）", current_route(a, b) == lan_direct, f"现在是 {current_route(a, b)}")
    t.check("a 的日志里记着是从信标里看到 b 的", "在局域网里看到了对端" in a.read_log())
    big = a.curl(f"http://{web.ip}/bytes/5000000", via=b, extra=("-o", "/dev/null", "-w", "%{size_download}"))
    t.check("这条直连上下载 5MB", big.stdout == "5000000", f"下载了 {big.stdout!r} {big.stderr.strip()}")
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log(), 30), sep="\n  ---\n")


def renumbered(lab: Lab, work: Path, t: Checks) -> None:
    """a 和 b 装着虚拟网卡、经局域网直连；局域网换成了一个和地址段重叠的网段（路由器换了网段，两台机器重新拿了地址）：
    两边拆掉网卡，经新的局域网地址直连。网卡一没，路径层就被告知它没装了，地址段里的地址是局域网里的普通地址；
    防冒充的规则紧跟着拆，不再丢它们的包。拆的时候不调用 `resolvectl revert`：网卡没了 systemd-resolved 自己清，
    这一步夹在中间只会让规则拆得晚。之后 a 这一头换回不重叠的地址、网卡装回来：地址段又归网卡，到 b 的那个地址当场不再是直连地址。"""
    web = lab.host("web")
    start_whoami(web)
    nat = lab.nat("nat-x", NatKind.SYMMETRIC)
    a = Node(nat.host("a"), work, 1)
    b = Node(nat.host("b"), work, 2, declare=("exit",))
    # 节点先在 PATH 里找程序。每个节点一个假的 resolvectl：什么子命令都当场成功，每次被调用记一行，
    # 被叫去 revert 时另外留一个记号。各记各的。
    calls: dict[str, Path] = {}
    reverted: dict[str, Path] = {}
    for node in (a, b):
        tools = work / f"tools-{node.name}"
        tools.mkdir()
        calls[node.name] = work / f"resolvectl-calls-{node.name}"
        reverted[node.name] = work / f"resolvectl-reverted-{node.name}"
        fake = tools / "resolvectl"
        fake.write_text(f"""#!/bin/sh
echo "$*" >> {calls[node.name]}
if [ "$1" = revert ]; then
    touch {reverted[node.name]}
fi
exit 0
""")
        fake.chmod(0o755)
        node.env["PATH"] = f"{tools}:{os.environ['PATH']}"
    url = f"http://{web.ip}/"

    def out_through_b(timeout: float = 40) -> str:
        return eventually_value(lambda: a.curl(url, via=b, timeout=6).stdout, lambda out: out == nat.ip, timeout=timeout)

    def device(node: Node) -> bool:
        return " i3t0:" in node.host.run("ip", "-o", "link", "show").stdout

    def guarded(node: Node) -> bool:
        return "table ip i3t0" in node.host.run("nft", "list", "ruleset").stdout

    a.start_static(a.netmap(peers=[b.as_peer(endpoints=False, exit=True)], proxies=[a.proxy_to(b)]))
    b.start_static(b.netmap(peers=[a.as_peer(endpoints=False)], me={"exit": {}}))
    if not installed(t, a, b):
        return
    t.check("局域网不重叠时：a 经 b 出去", out_through_b() == nat.ip, tail(a.read_log(), 10))
    t.check("走的是局域网里的直连地址", current_route(a, b) == f"直连 {b.host.ip}:20330", f"现在是 {current_route(a, b)}")
    for node in (a, b):
        # 不然后面"没有调用 revert"什么都说明不了。
        seen = calls[node.name].read_text() if calls[node.name].exists() else ""
        t.check(f"{node.name} 装的时候配解析器用的是这个假的 resolvectl", f"dns i3t0 {node.virtual_ip}" in seen, seen)

    # 路由器的内网换成 10.66.200.0/24，两台机器换了地址。
    old = {node.name: node.host.ip for node in (a, b)}
    nat.run("ip", "addr", "add", "10.66.200.1/24", "dev", "lan0")
    for node, address in ((a, "10.66.200.10"), (b, "10.66.200.11")):
        node.host.run("ip", "addr", "flush", "dev", "up0")
        node.host.run("ip", "addr", "add", f"{address}/24", "dev", "up0")
        node.host.run("ip", "route", "add", "default", "via", "10.66.200.1")
        node.host.ip = address
    started = time.monotonic()
    wait_until(lambda: not device(a) and not device(b), timeout=20, what="两边拆掉虚拟网卡")
    t.check("局域网和地址段重叠了：几秒之内拆掉", time.monotonic() - started < 10)
    # 防冒充的规则丢掉从真实网卡来、来源在地址段里的包：现在局域网里的机器正是这样的来源。网卡释放之后紧接着拆。
    for node in (a, b):
        wait_until(lambda node=node: not guarded(node), timeout=10, what=f"{node.name} 拆掉防冒充的规则")
        t.check(f"{node.name} 防冒充的规则拆了", not guarded(node))
    seen = out_through_b()
    t.check("a 又经 b 出去了", seen == nat.ip, f"{seen!r}\n{tail(a.read_log(), 20)}")
    lan_direct = f"直连 {b.host.ip}:20330"
    t.check("走的是新的局域网地址（在地址段里）", current_route(a, b) == lan_direct, f"现在是 {current_route(a, b)}")
    # 日志里的这一句是拆的最后一步：它出来了，拆的时候要调用的都调用过了。
    for node in (a, b):
        wait_until(lambda node=node: "虚拟网卡已清理" in node.read_log(), timeout=10, what=f"{node.name} 拆完虚拟网卡")
        seen = calls[node.name].read_text()
        t.check(f"{node.name} 拆的时候没有去撤销解析器配置", not reverted[node.name].exists(), seen)

    # a 这一头换回原来的地址：不重叠了，网卡装回来，地址段又归它。到 b 的那个地址（还在地址段里）当场不再是直连地址，
    # 而不是等保活的探测超时。b 还在那个重叠的网段里，没有网卡，也到不了 a 了：这里只看 a 自己。
    #
    # 先把不重叠的地址加上，等节点的本机地址表里有了它（5 秒采一次），再拿掉重叠的那个。一下子换掉的话，之后几秒里 a 的
    # 地址表还是旧的：b 回的 PONG 里看到的是 a 的新地址，a 不认。这期间 a 正好发了探测的话，直连会在网卡装回来之前
    # 因为探测超时没掉，下面要看的"当场撤掉"就看不到了。换网之后及时重新采地址是第 3 期的事，不在这个场景里看。
    a.host.run("ip", "addr", "add", f"{old[a.name]}/24", "dev", "up0")
    time.sleep(6)
    a.host.run("ip", "addr", "del", f"{a.host.ip}/24", "dev", "up0")
    a.host.run("ip", "route", "replace", "default", "via", str(nat.lan.network_address + 1))
    a.host.ip = old[a.name]
    started = time.monotonic()
    wait_until(lambda: device(a), timeout=20, what="a 再装上虚拟网卡")
    wait_until(lambda: current_route(a, b) != lan_direct, timeout=5, what="a 撤掉到 b 的直连")
    t.check("网卡装回来：地址段里的那个地址不再是直连地址", current_route(a, b) != lan_direct, f"现在是 {current_route(a, b)}")
    t.check("从装上网卡算起，一两秒之内就撤了", time.monotonic() - started < 8, f"{time.monotonic() - started:.1f} 秒")
    t.check("a 的日志说是因为地址在虚拟网卡的网段里", "在本节点虚拟网卡的网段里" in a.read_log(), tail(a.read_log(), 20))
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log(), 30), sep="\n  ---\n")


# 发一个 UDP 包，源端口由参数定（那个端口被别的程序绑着也行：用原始套接字自己写 UDP 头，校验和留空）。参数：目的地址、源端口、目的端口。
RAW_UDP = r"""
import socket, struct, sys
target, sport, dport = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
payload = b"not a path probe"
s = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_UDP)
s.sendto(struct.pack("!HHHH", sport, dport, 8 + len(payload), 0) + payload, (target, 0))
"""


def own_port(lab: Lab, work: Path, t: Checks) -> None:
    """节点自己的 UDP 端口（20330）的包不进覆盖网。节点的端口绑在全部地址上，它发往地址段里的包会被内核送进自己的虚拟网卡，
    源是虚拟 IP 和这个端口：照常转发的话，路径层的探测就经覆盖网绕到了对端，成了一条"直连"。所以两头各有一条规则。"""
    a, b = pair(lab, work)
    start_udp_echo(b.host, 5353)
    start_pair(a, b)
    if not installed(t, a, b):
        return
    wait_until(lambda: received(ping(a, b.virtual_ip, count=1)) == 1, timeout=15, what="a ping 通 b")
    before = (vnet_dropped(a, "not_allowed"), vnet_dropped(b, "not_allowed"))

    # 出站：a 的虚拟网卡上读到一个源端口是节点端口的 UDP 包（像被路由进来的探测）。a 不发。
    for _ in range(3):
        a.host.run(sys.executable, "-c", RAW_UDP, b.virtual_ip, "20330", "20330")
    wait_until(lambda: vnet_dropped(a, "not_allowed") >= before[0] + 3, timeout=10, what="a 数到被挡下的包")
    t.check("源是节点端口的 UDP：a 没有发进覆盖网", vnet_dropped(a, "not_allowed") == before[0] + 3, str(vnet_dropped(a, "not_allowed")))
    t.check("b 什么都没收到", vnet_dropped(b, "not_allowed") == before[1], str(vnet_dropped(b, "not_allowed")))

    # 入站：别的源端口、发往 b 的节点端口的 UDP（像一个还没有上面那条规则的旧版本对端转发过来的探测）。a 照常发，b 不收。
    for _ in range(3):
        a.host.run(sys.executable, "-c", RAW_UDP, b.virtual_ip, "20331", "20330")
    wait_until(lambda: vnet_dropped(b, "not_allowed") >= before[1] + 3, timeout=10, what="b 数到被挡下的包")
    t.check("发往节点端口的 UDP：b 没有交给内核", vnet_dropped(b, "not_allowed") == before[1] + 3, str(vnet_dropped(b, "not_allowed")))
    t.check("a 没有多挡", vnet_dropped(a, "not_allowed") == before[0] + 3, str(vnet_dropped(a, "not_allowed")))

    # 别的照常：别的端口的 UDP，和两个节点之间本来的直连。
    echoed = udp_dial(a.host, b.virtual_ip, 5353, b"hello")
    t.check("别的端口的 UDP 照常来回", bytes.fromhex(echoed.get("data", "")) == a.virtual_ip.encode() + b"|hello", str(echoed))
    t.check("两个节点之间还是原来的直连", current_route(a, b) == f"直连 {b.host.ip}:20330", f"现在是 {current_route(a, b)}")
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log(), 30), sep="\n  ---\n")


def appears(lab: Lab, work: Path, t: Checks) -> None:
    """装着的时候，另一块网卡上多了一个地址段里的地址（DHCP 换了地址、VPN 连上）：当场拆掉；地址去掉之后再装上。"""
    a, b = pair(lab, work)
    lan = private_link(lab, a.host, "lan", "192.168.77.0/24")
    start_whoami(lan, 8080)
    start_pair(a, b)
    if not installed(t, a, b):
        return

    def device() -> bool:
        return " i3t0:" in a.host.run("ip", "-o", "link", "show").stdout

    def guarded() -> bool:
        return "table ip i3t0" in a.host.run("nft", "list", "ruleset").stdout

    a.host.run("ip", "addr", "add", "10.66.200.1/24", "dev", "p-lan")
    lan.run("ip", "addr", "add", "10.66.200.2/24", "dev", "up0")
    started = time.monotonic()
    wait_until(lambda: not device(), timeout=20, what="a 拆掉虚拟网卡")
    t.check("多了一个地址段里的地址：几秒之内拆掉", time.monotonic() - started < 10)
    t.check("日志说出为什么拆", "重叠，立即停用并清理虚拟网卡" in a.read_log(), tail(a.read_log()))
    # 节点先释放网卡，再拆规则：网卡刚没的那一刻表可能还在，等它没。
    wait_until(lambda: not guarded(), timeout=10, what="a 拆掉防冒充的规则")
    t.check("规则也拆了", not guarded())
    real = a.host.run("curl", "-sS", "--max-time", "10", "http://10.66.200.2:8080/", check=False)
    t.check("那个网络照常通", real.stdout == "10.66.200.1", f"{real.stdout!r} {real.stderr.strip()}")

    a.host.run("ip", "addr", "del", "10.66.200.1/24", "dev", "p-lan")
    started = time.monotonic()
    wait_until(device, timeout=20, what="a 再装上虚拟网卡")
    t.check("地址去掉之后几秒之内再装上", time.monotonic() - started < 10)
    wait_until(lambda: received(ping(a, b.virtual_ip, count=1)) == 1, timeout=10, what="再装上之后 ping 通")
    if t.failures:
        print(tail(a.read_log(), 30))


def leftover(lab: Lab, work: Path, t: Checks) -> None:
    """节点被杀掉：网卡随进程没了，规则留着；下次启动换掉；节点没运行时关掉就拆掉；关着启动什么都不装。"""
    a, b = pair(lab, work)
    before = settled_snapshot(a.host)
    netmap = a.netmap(peers=[b.as_peer()])
    b.start_static(b.netmap(peers=[a.as_peer()]))
    a.start_static(netmap)
    installed(t, a)

    # b 在自己的网络命名空间里照常运行。a 这边即使换了目录、端口、关掉网卡也只能起一个 Core。
    other = work / "second-core"
    other.mkdir()
    other.chmod(0o755)
    (other / "config.toml").write_text("port = 20341\n[network]\nenabled = false\n")
    second = a.host.run(binary("i3t"), "--state-dir", str(other), "run", check=False, timeout=5)
    t.check("第二个 Core 在生成密钥前退出", second.returncode != 0 and "已经有一个 i3t 节点" in second.stderr
            and not (other / "node.key").exists(), second.stderr)
    t.check("被拒绝的启动不更改状态目录权限", other.stat().st_mode & 0o777 == 0o755)
    missing = work / "missing-state"
    second = a.host.run(binary("i3t"), "--state-dir", str(missing), "run", check=False, timeout=5)
    t.check("被拒绝的启动不创建状态目录", second.returncode != 0 and not missing.exists(), second.stderr)
    t.check("原节点仍能响应命令", i3t(a, "key").stdout.strip() == a.key)

    a.host.stop(a.proc, signal.SIGKILL)
    a.proc = None
    left = system_snapshot(a.host)
    t.check("被杀掉：网卡和它的地址、路由跟着没了", " i3t0:" not in left["links"] and "10.66.0.0/16" not in left["routes"], left["links"])
    t.check("被杀掉：规则留着", "table ip i3t0" in left["nft"] and "ice3tier" in firewall_rules(a.host)["iptables"], left["nft"])
    t.check("i3t network status 说这些是上次留下的", "上次遗留的" in i3t(a, "network", "status").stdout)

    a.log.write_text("")
    a.start_static(netmap)
    installed(t, a)
    rules_now = firewall_rules(a.host)
    counts = (rules_now["nft"].count("table ip i3t0"), rules_now["iptables"].count("--comment ice3tier"))
    t.check("再启动：换掉而不是多一份（一张表、一条规则）", counts == (1, 1), str(counts))
    t.check("换掉之后照常可用", received(ping(a, b.virtual_ip, count=1)) == 1)

    a.host.stop(a.proc, signal.SIGKILL)
    a.proc = None
    switched = i3t(a, "set", "network", "off")
    t.check("i3t set network off：写下了", switched.returncode == 0 and "network" in switched.stdout, switched.stdout + switched.stderr)
    a.log.write_text("")
    a.start_static(netmap)
    time.sleep(1.5)
    after = system_snapshot(a.host)
    t.check("关着启动：拆掉上次留下的，什么都不装，和装之前一样", comparable(after) == comparable(before), snapshot_difference(before, after))
    t.check("关着：状态说关着", "已关闭" in i3t(a, "status").stdout)
    if t.failures:
        print(tail(a.read_log(), 30))


def restart(lab: Lab, work: Path, t: Checks) -> None:
    """a 经虚拟网卡连着 b 上一个一直在发消息的服务；中途重启 a 的节点程序：TCP 的状态在两端的操作系统里，会话不断。"""
    a, b = pair(lab, work)
    start_ticker(b.host, 9000)
    start_pair(a, b)
    if not installed(t, a, b):
        return
    seconds = 25
    client = subprocess.Popen(a.host.cmd(sys.executable, "-c", TICKER_DIRECT, b.virtual_ip, "9000", str(seconds)),
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    time.sleep(5)
    a.stop()
    a.log.write_text("")
    a.start_static(a.netmap(peers=[b.as_peer()]))
    installed(t, a)
    out, err = client.communicate(timeout=seconds + 30)
    result = json.loads(out) if out.strip() else {"ended": err.strip()[-300:], "gaps": [], "bytes": 0}
    t.check("重启之后会话没有断，消息接着来", result["ended"] is None and result["bytes"] > 64 * 100 * (seconds - 15), str(result))
    t.check("中间的停顿不长", max(result["gaps"] or [0]) < 8, str(result["gaps"]))
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log()), sep="\n  ---\n")


def mtu(lab: Lab, work: Path, t: Checks) -> None:
    """a 把网卡的 MTU 设成允许的最大值 1500（`i3t set mtu`），b 用默认的 1280：两头设得不一样也通，满长的包也送得到。"""
    a, b = pair(lab, work)
    start_pair(a, b)
    for bad in ("575", "1501", "big"):
        refused = i3t(a, "set", "mtu", bad)
        t.check(f"i3t set mtu {bad}：不收，说得出范围", refused.returncode != 0 and "576" in refused.stderr and "1500" in refused.stderr,
                refused.stdout + refused.stderr)
    # 节点在运行：它自己重启使新的 MTU 生效，命令等它回来才返回。日志先清掉：下面等的是重启之后的"装好了"，
    # 不是第一次启动时的那一行。
    a.log.write_text("")
    done = i3t(a, "set", "mtu", "1500")
    t.check("i3t set mtu 1500：写下了，节点自己重启", done.returncode == 0 and "1500" in done.stdout and "已重启" in done.stdout,
            done.stdout + done.stderr)
    if not installed(t, a, b):
        return

    def link_mtu(node: Node) -> int | None:
        found = re.search(r"mtu (\d+)", node.host.run("ip", "-o", "link", "show", "i3t0", check=False).stdout)
        return int(found.group(1)) if found else None

    t.check("a 的网卡是 1500，b 的是默认的 1280", (link_mtu(a), link_mtu(b)) == (1500, 1280), f"{link_mtu(a)} {link_mtu(b)}")
    status = i3t(a, "network", "status").stdout
    t.check("a 的状态里写着 MTU 1500", "MTU 1500" in status, status)
    # 1472 字节的数据加 28 字节的头正好 1500：a 这边不许分片地发出去，连接上一个数据报装不下，切成两片；
    # b 的网卡只有 1280，照样收得下，回答由 b 的内核切开发回来。
    full = ping(a, b.virtual_ip, "-M", "do", "-s", "1472")
    t.check("a 发满 1500 字节、不许分片的 ping：b 收得到，回得来", received(full) == 3, full.stdout + full.stderr)
    over = ping(a, b.virtual_ip, "-M", "do", "-s", "1473", count=1)
    t.check("再大一个字节：a 自己的内核就说太大，不发", received(over) == 0, over.stdout + over.stderr)
    back = ping(b, a.virtual_ip, "-M", "do", "-s", "1252")
    t.check("b 发满 1280 字节的 ping：通", received(back) == 3, back.stdout + back.stderr)
    carried(t, a, b, "两头 MTU 不一样（1500 → 1280）")
    carried(t, b, a, "两头 MTU 不一样（1280 → 1500）")
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log()), sep="\n  ---\n")


def forward(lab: Lab, work: Path, t: Checks) -> None:
    """a 的虚拟 IP 上两条端口转发：8080 转给 a 自己回环上的服务，8082 转给 b 回环上的服务。b 经虚拟网卡连它们。"""
    a, b = pair(lab, work)
    start_whoami(a.host, 18080, bind="127.0.0.1")
    start_whoami(b.host, 18082, bind="127.0.0.1")
    to_self = {"id": 7, "protocol": "tcp", "bind": f"{a.virtual_ip}:8080", "target": a.id}
    to_b = {"id": 8, "protocol": "tcp", "bind": f"{a.virtual_ip}:8082", "target": b.id}
    a.start_static(a.netmap(peers=[b.as_peer()], me={
        "forwards": [to_self, to_b],
        "forward_targets": [{"id": 7, "protocol": "tcp", "addr": "127.0.0.1:18080", "listener": a.id}],
    }))
    b.start_static(b.netmap(peers=[a.as_peer()], me={
        "forward_targets": [{"id": 8, "protocol": "tcp", "addr": "127.0.0.1:18082", "listener": a.id}],
    }))
    if not installed(t, a, b):
        return
    here = b.host.run("curl", "-sS", "--max-time", "10", f"http://{a.virtual_ip}:8080/", check=False)
    t.check("经虚拟网卡连 a 的虚拟 IP 上的转发，到 a 回环上的服务", here.stdout == "127.0.0.1", f"{here.stdout!r} {here.stderr.strip()}")
    there = b.host.run("curl", "-sS", "--max-time", "10", f"http://{a.virtual_ip}:8082/", check=False)
    t.check("目标是另一个节点的转发：经虚拟网卡进来，经流到目标", there.stdout == "127.0.0.1", f"{there.stdout!r} {there.stderr.strip()}")
    streamed = b.curl(f"http://{a.virtual_ip}:8080/")
    t.check("经流（本机入口）照旧到得了", streamed.stdout == "127.0.0.1", f"{streamed.stdout!r} {streamed.stderr.strip()}")
    listed = a.host.run("ss", "-lnt").stdout
    t.check("转发在虚拟 IP 上真的监听着", f"{a.virtual_ip}:8080" in listed, listed)
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log()), sep="\n  ---\n")


def lan_reaches(a: Node, lan, sink: Path, destination: str) -> bool:
    """局域网里的那台机器用它自己的地址（192.168.77.2）发一个 UDP 报文给 `destination` 的 7777 端口，a 上监听 0.0.0.0 的服务收到了没有。"""
    before = sink.read_text().count("192.168.77.2") if sink.exists() else 0
    lan.run(sys.executable, "-c", UDP_FROM, "192.168.77.2", destination, "7777")
    time.sleep(0.5)
    return (sink.read_text().count("192.168.77.2") if sink.exists() else 0) > before


def fetch(host, url: str, *extra: str) -> subprocess.CompletedProcess:
    return host.run("curl", "-sS", "--max-time", "3", *extra, url, check=False)


def found_programs(program: str) -> list[str]:
    """节点找得到的每个 `program` 的真实路径（它在 PATH 和几个系统目录里找）。"""
    places = os.environ["PATH"].split(":") + ["/usr/sbin", "/sbin", "/usr/bin", "/bin"]
    return sorted({os.path.realpath(Path(place) / program) for place in places if (Path(place) / program).exists()})


@contextlib.contextmanager
def covered(work: Path, program: str, by: Path | None = None) -> Iterator[None]:
    """这一段时间里每个找得到的 `program` 上盖一个文件：`by`，没给时是不能执行的空文件（谁都找不到这个程序）。
    盖在实验环境自己的挂载命名空间里，不碰真的系统。盖的是真实路径：`iptables` 盖住的是 xtables-nft-multi。"""
    if by is None:
        by = work / f"not-{program}"
        by.write_text("")
    paths = found_programs(program)
    for path in paths:
        lablib.sh("mount", "--bind", str(by), path)
    try:
        yield
    finally:
        for path in paths:
            lablib.sh("umount", path, check=False)


def nft_hidden(work: Path) -> contextlib.AbstractContextManager[None]:
    """这一段时间里谁都找不到 nft。"""
    return covered(work, "nft")


# 像 nftables 0.9.0（Debian 10）那样的 nft：只认数字的优先级，装防冒充的表时报语法错误；读表、删表照常。
OLD_NFT = """#!/bin/sh
if [ "$1" = "-f" ]; then
    script=$(cat)
    case "$script" in
        *"priority raw"*) echo "Error: syntax error, unexpected string, expecting number or -" >&2; exit 1 ;;
    esac
    printf '%s\n' "$script" | exec {real} "$@"
fi
exec {real} "$@"
"""


@contextlib.contextmanager
def nft_too_old(work: Path) -> Iterator[None]:
    """这一段时间里找得到的 nft 是 [`OLD_NFT`]。"""
    real = work / "real-nft"
    real.write_bytes(Path(found_programs("nft")[0]).read_bytes())
    real.chmod(0o755)
    old = work / "old-nft"
    old.write_text(OLD_NFT.format(real=real))
    old.chmod(0o755)
    with covered(work, "nft", old):
        yield


def lan(lab: Lab, work: Path, t: Checks, *, nft: bool = True, old_nft: bool = False) -> None:
    """局域网里的机器和接在 a 后面的"容器"都把虚拟 IP 指到 a：连不上 a 的虚拟 IP；容器经 a 访问别的节点照常。"""
    a, b = pair(lab, work)
    lan = private_link(lab, a.host, "lan", "192.168.77.0/24")
    lan.run("ip", "route", "add", "10.66.0.0/16", "via", "192.168.77.1", "src", "192.168.77.2")
    # 按来源查回去的路开着：局域网那台机器的地址本来就从那块网卡回得去，挡不住它。
    for key in ("all", "default", "p-lan"):
        a.host.run("sysctl", "-qw", f"net.ipv4.conf.{key}.rp_filter=1")
    # 像 Docker 的 docker0：a 转发、出虚拟网卡时伪装成 a 的虚拟 IP。
    box = private_link(lab, a.host, "box", "172.30.0.0/24")
    box.run("ip", "route", "add", "10.66.0.0/16", "via", "172.30.0.1")
    a.host.run("sysctl", "-qw", "net.ipv4.ip_forward=1")
    a.host.run("nft", "-f", "-", input="table ip box {\n chain post {\n type nat hook postrouting priority srcnat;\n"
                                       ' oifname "i3t0" ip saddr 172.30.0.0/24 masquerade\n }\n}\n')
    sink = work / "sink"
    a.host.spawn(sys.executable, "-c", UDP_SINK, "7777", str(sink))
    start_whoami(a.host, 18080, bind="127.0.0.1")
    start_whoami(b.host, 8080)
    to_self = {"id": 7, "protocol": "tcp", "bind": f"{a.virtual_ip}:8080", "target": a.id}
    hiding = nft_too_old(work) if old_nft else contextlib.nullcontext() if nft else nft_hidden(work)
    with hiding:
        lan_checks(a, b, lan, box, sink, to_self, t, nft=nft)
    if old_nft:
        tables = a.host.run("nft", "list", "tables").stdout
        t.check("  ……nft 装不上的那张表一点也没留下", "table ip i3t0" not in tables, tables)


def lan_checks(a: Node, b: Node, lan, box, sink: Path, to_self: dict, t: Checks, *, nft: bool) -> None:
    """[`lan`] 的节点部分：启动、核对；开关关上再来一遍。"""
    def start() -> bool:
        a.start_static(a.netmap(peers=[b.as_peer()], me={
            "forwards": [to_self], "forward_targets": [{"id": 7, "protocol": "tcp", "addr": "127.0.0.1:18080", "listener": a.id}],
        }))
        b.start_static(b.netmap(peers=[a.as_peer()]))
        if not installed(t, a, b):
            return False
        if f"{a.virtual_ip}:8081 " not in a.host.run("ss", "-lnt").stdout:
            start_whoami(a.host, 8081, bind=a.virtual_ip)
        return True

    if start():
        seen = fetch(b.host, f"http://{a.virtual_ip}:8081/")
        t.check("别的节点经虚拟网卡连 a 的虚拟 IP 上的服务（对照）", seen.stdout == b.virtual_ip, f"{seen.stdout!r} {seen.stderr.strip()}")
        seen = fetch(b.host, f"http://{a.virtual_ip}:8080/")
        t.check("别的节点经虚拟网卡连 a 的虚拟 IP 上的端口转发（对照）", seen.stdout == "127.0.0.1", f"{seen.stdout!r} {seen.stderr.strip()}")
        t.check("局域网里的机器发给 a 在局域网里的地址的 UDP 照常（对照）", lan_reaches(a, lan, sink, "192.168.77.1"))
        seen = fetch(lan, f"http://{a.virtual_ip}:8081/", "--interface", "192.168.77.2")
        t.check("局域网里的机器用自己的地址连不上 a 的虚拟 IP 上的服务", seen.returncode != 0, f"{seen.stdout!r}")
        seen = fetch(lan, f"http://{a.virtual_ip}:8080/", "--interface", "192.168.77.2")
        t.check("  ……也连不上 a 的虚拟 IP 上的端口转发", seen.returncode != 0, f"{seen.stdout!r}")
        t.check("  ……UDP 也进不来", not lan_reaches(a, lan, sink, a.virtual_ip))
        seen = fetch(box, f"http://{b.virtual_ip}:8080/")
        t.check("接在 a 后面的容器经 a 访问别的节点照常（伪装成 a 的虚拟 IP）", seen.stdout == a.virtual_ip, f"{seen.stdout!r} {seen.stderr.strip()}")
        seen = fetch(box, f"http://{a.virtual_ip}:8081/")
        t.check("接在 a 后面的容器连不了 a 自己的虚拟 IP（和局域网里的机器分不开）", seen.returncode != 0, f"{seen.stdout!r}")
        if nft:
            dropped = a.host.run("nft", "list", "table", "ip", "i3t0").stdout
            t.check("丢掉它们的是防冒充的表里按目的的那条", re.search(rf"ip daddr {re.escape(a.virtual_ip)} drop$", dropped, re.M) is not None,
                    dropped)
        else:
            raw = a.host.run("iptables", "-t", "raw", "-S", "PREROUTING").stdout
            ours = [line for line in raw.splitlines() if "ice3tier" in line]
            t.check("没有 nft：丢掉它们的是 raw 表 PREROUTING 的前两条，按来源的在前、按目的的在后", ours == raw.splitlines()[1:3] == [
                "-A PREROUTING -s 10.66.0.0/16 ! -i i3t0 -m addrtype ! --src-type LOCAL -m comment --comment ice3tier -j DROP",
                "-A PREROUTING -d 10.66.0.1/32 ! -i i3t0 -m addrtype ! --src-type LOCAL -m comment --comment ice3tier -j DROP",
            ], raw)
            status = i3t(a, "network", "status").stdout
            t.check("  ……i3t network status 列出这两条", "-s 10.66.0.0/16" in status and "-d 10.66.0.1/32" in status, status)
            t.check("  ……节点报防冒充开着", "guard: On" in a.read_log(), tail(a.read_log()))
    a.stop()
    b.stop()
    if not nft:
        raw = a.host.run("iptables", "-t", "raw", "-S", "PREROUTING").stdout
        t.check("  ……停下之后拆干净了", "ice3tier" not in raw, raw)

    add_node_config(a, "[network]\nfirewall = false\n")
    if start():
        seen = fetch(lan, f"http://{a.virtual_ip}:8081/", "--interface", "192.168.77.2")
        t.check("开关关着：虚拟 IP 上别的服务由这台机器自己管，内核照样收", seen.stdout == "192.168.77.2", f"{seen.stdout!r} {seen.stderr.strip()}")
        seen = fetch(lan, f"http://{a.virtual_ip}:8080/", "--interface", "192.168.77.2")
        t.check("  ……虚拟 IP 上的端口转发自己不收从别的网卡来的连接", seen.stdout != "127.0.0.1", f"{seen.stdout!r} {seen.stderr.strip()}")
        t.check("  ……节点记下了为什么", "来源既非本机，也非有权访问本节点的对端节点" in a.read_log(), tail(a.read_log()))
        seen = fetch(b.host, f"http://{a.virtual_ip}:8080/")
        t.check("  ……别的节点照常", seen.stdout == "127.0.0.1", f"{seen.stdout!r} {seen.stderr.strip()}")
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log()), sep="\n  ---\n")


def lan_iptables(lab: Lab, work: Path, t: Checks) -> None:
    """同 lan，节点 a 找不到 nft：防冒充是 raw 表里的两条 iptables 规则。"""
    lan(lab, work, t, nft=False)


def lan_old_nft(lab: Lab, work: Path, t: Checks) -> None:
    """同 lan，节点 a 的 nft 在，却装不上防冒充的表：照样改用 raw 表里的两条 iptables 规则。"""
    lan(lab, work, t, nft=False, old_nft=True)


# 像 ufw 的默认拒绝：只放行回环、回包和节点自己的 UDP 端口。
UFW_LIKE = (["-P", "INPUT", "DROP"], ["-A", "INPUT", "-i", "lo", "-j", "ACCEPT"],
            ["-A", "INPUT", "-m", "conntrack", "--ctstate", "ESTABLISHED,RELATED", "-j", "ACCEPT"],
            ["-A", "INPUT", "-p", "udp", "--dport", "20330", "-j", "ACCEPT"])


def accept_rule(lab: Lab, work: Path, t: Checks) -> None:
    """a 找不到 iptables：放行规则只在内核里确实没有 iptables 的 filter 表时才不需要，否则照实说缺 iptables。"""
    a, b = pair(lab, work)
    start_whoami(a.host, 8080)
    missing = "accept: Failed { cause: ProgramMissing { program: \"iptables\" } }"

    def case(what: str, accept: str, *, reachable: bool, nft: bool = True) -> None:
        with covered(work, "iptables"), contextlib.nullcontext() if nft else nft_hidden(work):
            start_pair(a, b)
            if installed(t, a, b):
                log = a.read_log()
                t.check(f"{what}：节点的状态是 {accept}", accept in log, tail(log))
                status = i3t(a, "network", "status").stdout
                wanted = "无需安装" if accept == "accept: NotNeeded" else "未找到 iptables"
                t.check(f"  ……i3t network status 的放行那一行说“{wanted}”", re.search(rf"放行的规则\s+{wanted}", status) is not None, status)
                seen = b.host.run("curl", "-sS", "--max-time", "5", f"http://{a.virtual_ip}:8080/", check=False)
                t.check(f"  ……别的节点经虚拟网卡{'进得来' if reachable else '进不来（INPUT 的默认拒绝挡住了）'}",
                        (seen.stdout == b.virtual_ip) == reachable, f"{seen.stdout!r} {seen.stderr.strip()}")
            a.stop()
            b.stop()

    case("没有 iptables，内核里也没有 filter 表", "accept: NotNeeded", reachable=True)
    # 节点在没有 iptables 的容器里、用宿主机的网络，宿主机的 ufw 经 iptables-nft 填了 INPUT 链。
    for rule in UFW_LIKE:
        a.host.run("iptables", *rule)
    case("宿主机经 iptables-nft 填了 INPUT 链", missing, reachable=False)
    a.host.run("nft", "delete", "table", "ip", "filter")
    # 同上，宿主机用的是 iptables-legacy：nft 看不到，/proc/net/ip_tables_names 里有 filter。
    for rule in UFW_LIKE:
        a.host.run("iptables-legacy", *rule)
    case("宿主机经 iptables-legacy 填了 INPUT 链", missing, reachable=False)
    case("精简的容器里两个程序都没有、看不了", missing, reachable=False, nft=False)
    if t.failures:
        print(tail(a.read_log(), 30))


def legacy_raw(lab: Lab, work: Path, t: Checks) -> None:
    """a 的 iptables 是旧的 xtables 后端，nft 在：装上、读状态、拆掉、清理都不去列 raw 表，内核里不会因此多出一张 raw 表。"""
    a, b = pair(lab, work)
    legacy = Path(found_programs("iptables-legacy")[0])

    def tables() -> list[str]:
        return a.host.run("cat", "/proc/net/ip_tables_names").stdout.split()

    t.check("开始时旧后端一张表都没有", tables() == [], str(tables()))
    with covered(work, "iptables", legacy):
        t.check("节点用的 iptables 是旧后端", "legacy" in a.host.run("iptables", "-V").stdout)
        start_pair(a, b)
        if installed(t, a, b):
            t.check("放行规则在旧后端的 INPUT 链里", "ice3tier" in a.host.run("iptables", "-S", "INPUT").stdout)
            t.check("防冒充用的是 nftables 的表", "table ip i3t0" in a.host.run("nft", "list", "tables").stdout)
            status = i3t(a, "network", "status")
            t.check("i3t network status 照常", "INPUT 的第 1 条" in status.stdout, status.stdout + status.stderr)
        a.stop()
        b.stop()
        i3t(a, "network", "cleanup")
        t.check("拆干净了", "ice3tier" not in a.host.run("iptables", "-S", "INPUT").stdout)
    t.check("旧后端里只有放行规则用的 filter 表，没有 raw 表", tables() == ["filter"], str(tables()))
    if t.failures:
        print(tail(a.read_log(), 30))


# 从标准输入读一行一个十六进制的 IPv4 包（头自己写好），用原始套接字原样发出去。打印发了几个。
INJECT = r"""
import socket, sys
s = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_RAW)
sent = 0
for line in sys.stdin:
    packet = bytes.fromhex(line.strip())
    try:
        s.sendto(packet, (socket.inet_ntoa(packet[16:20]), 0))
        sent += 1
    except OSError:
        pass
print(sent)
"""

# 连上一个 UDP 端口发一个报文，打印收到了什么：对端回了"端口不可达"时是 ConnectionRefusedError。参数：地址、端口。
UDP_REFUSED = r"""
import socket, sys
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.settimeout(3)
s.connect((sys.argv[1], int(sys.argv[2])))
for _ in range(3):
    s.send(b"anyone?")
    try:
        s.recv(100)
        print("answered")
        break
    except socket.timeout:
        continue
    except OSError as error:
        print(type(error).__name__)
        break
"""


def internet_checksum(data: bytes) -> int:
    data += b"\0" * (len(data) % 2)
    total = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return ~total & 0xFFFF


def ipv4_packet(source: str, destination: str, protocol: int, payload: bytes, *, ident: int = 0x4242, offset: int = 0,
                more: bool = False, options: bytes = b"") -> bytes:
    """一个 IPv4 包，头 20 字节加上 `options`（4 的倍数）。`offset` 是片在原包里的字节偏移（8 的倍数），`more` 是 MF。"""
    flags = (0x2000 if more else 0) | (offset // 8)
    header = struct.pack("!BBHHHBBH4s4s", 0x45 + len(options) // 4, 0, 20 + len(options) + len(payload), ident, flags, 64,
                         protocol, 0, socket.inet_aton(source), socket.inet_aton(destination)) + options
    return header[:10] + struct.pack("!H", internet_checksum(header)) + header[12:] + payload


def icmp_message(kind: int, code: int, rest: bytes, data: bytes) -> bytes:
    body = struct.pack("!BBH", kind, code, 0) + rest + data
    return body[:2] + struct.pack("!H", internet_checksum(body)) + body[4:]


def inject(host, packets: list[bytes]) -> int:
    done = host.run(sys.executable, "-c", INJECT, input="".join(packet.hex() + "\n" for packet in packets))
    return int(done.stdout.strip() or 0)


def reassembly_cache(host) -> tuple[int, int]:
    """内核拼片缓存（这个网络命名空间的）：正在拼的包有几个，占多少字节。"""
    found = re.search(r"FRAG: inuse (\d+) memory (\d+)", host.run("cat", "/proc/net/sockstat").stdout)
    return (int(found.group(1)), int(found.group(2))) if found else (-1, -1)


def hostile(lab: Lab, work: Path, t: Checks) -> None:
    """b 不能访问 a，往 a 发拼不齐的片和伪造的 ICMP 差错报文：a 的内核不受影响，真的差错报文照常。"""
    a, b = pair(lab, work)
    a.start_static(a.netmap(peers=[b.as_peer(inbound=False)]))
    b.start_static(b.netmap(peers=[a.as_peer(outbound=False)]))
    if not installed(t, a, b):
        return
    t.check("a 发起的 ping 通（连接建好了）", received(ping(a, b.virtual_ip, count=2)) == 2)
    refused = a.host.run(sys.executable, "-c", UDP_REFUSED, b.virtual_ip, "9", check=False)
    t.check("a 连 b 上没开的 UDP 端口：b 的内核回的“端口不可达”照常进来", refused.stdout.strip() == "ConnectionRefusedError",
            refused.stdout + refused.stderr)

    before = reassembly_cache(a.host)
    packets = []
    for ident in range(1, 1201):
        # 后面的片，第一片永远不来；任何协议都行（GRE）。
        packets.append(ipv4_packet(b.virtual_ip, a.virtual_ip, 47, b"g" * 64, ident=ident, offset=1480, more=True))
        # 第一片（ping 的回答，"回包"），后面的永远不来。
        echo_reply = icmp_message(0, 0, struct.pack("!HH", 7, ident), b"r" * 48)
        packets.append(ipv4_packet(b.virtual_ip, a.virtual_ip, 1, echo_reply, ident=ident, more=True))
        # RFC 1858：16 个字节的 TCP 第一片，标志是 ACK。
        segment = struct.pack("!HHIIBB", 40000, 22, 1, 1, 0x50, 0x10) + b"\0\0"
        packets.append(ipv4_packet(b.virtual_ip, a.virtual_ip, 6, segment, ident=ident, more=True))
    sent = inject(b.host, packets)
    time.sleep(1.5)
    after = reassembly_cache(a.host)
    t.check(f"b 发了 {sent} 个拼不齐的片：a 的内核拼片缓存里一个也没有", sent > 0 and after == before == (0, 0), f"之前 {before}，之后 {after}")

    # 两片凑得齐，可后一片带着不合规矩的选项（记录路由，长度写 0）：内核在拼片之前就扔掉它，前一片要是交给了内核就留在缓存里。
    pairs = []
    for ident in range(2001, 3201):
        echo_reply = icmp_message(0, 0, struct.pack("!HH", 7, ident), b"")
        pairs.append(ipv4_packet(b.virtual_ip, a.virtual_ip, 1, echo_reply, ident=ident, more=True))
        pairs.append(ipv4_packet(b.virtual_ip, a.virtual_ip, 1, b"p" * 8, ident=ident, offset=8, options=bytes([7, 0, 0, 0])))
    sent = inject(b.host, pairs)
    time.sleep(1.5)
    after = reassembly_cache(a.host)
    t.check(f"b 发了 {sent // 2} 对后一片带坏选项的片：a 的内核拼片缓存里也一个都没有", sent > 0 and after == (0, 0), f"之后 {after}")

    # 伪造的"需要分片，下一跳 MTU 552"，说的是 a 从它 53 端口（名字服务）发往别处的一个 UDP 包。
    targets = ("203.0.113.5", "10.66.0.9")
    forged = []
    for target in targets:
        quoted = ipv4_packet(a.virtual_ip, target, 17, struct.pack("!HHHH", 53, 5353, 16, 0) + b"q" * 8)
        forged.append(ipv4_packet(b.virtual_ip, a.virtual_ip, 1, icmp_message(3, 4, struct.pack("!HH", 0, 552), quoted[:28])))
    inject(b.host, forged)
    time.sleep(1)
    for target in targets:
        route = a.host.run("ip", "route", "get", target, check=False).stdout
        t.check(f"伪造的“需要分片”没有把 a 到 {target} 的路径 MTU 改成 552", "mtu 552" not in route, route.strip())
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log()), sep="\n  ---\n")


def managed(lab: Lab, work: Path, t: Checks) -> None:
    """由 controller 管理：状态在节点详情里；c 关着网卡，别的节点知道，发给它的包当场"不可达"；i3t hosts 写出名字。"""
    controller = Controller(lab.host("ctl"), work)
    controller.ctl("network", "create", "lab", "--cidr", "10.66.0.0/16")
    a, b, c = Node(lab.host("a"), work), Node(lab.host("b"), work), Node(lab.host("c"), work)
    add_node_config(c, "[network]\nenabled = false\n")
    # b 本机另外设了 MTU：后面网络的默认值变了，它不跟着变。
    i3t(b, "set", "mtu", "1200")
    for node in (a, b, c):
        node.join(controller)
    installed(t, a, b)

    def detail(node: Node) -> dict:
        return controller.ctl("node", "show", str(node.id))

    wait_until(lambda: (detail(a).get("vnet") or {}).get("state") == "installed", timeout=30, what="a 把虚拟网卡的状态报给 controller")
    reported = detail(a)["vnet"]
    t.check("节点详情：a 的网卡装着，防火墙两条都开着",
            reported.get("device") == "i3t0" and reported.get("firewall") == {"accept": {"state": "on"}, "guard": {"state": "on"}}, str(reported))
    wait_until(lambda: (detail(c).get("vnet") or {}).get("state") == "off", timeout=30, what="c 报虚拟网卡关着")
    shown = controller.host.run(binary("i3tctl"), "--token", controller.token, "node", "show", str(a.id), check=False).stdout
    t.check("i3tctl node show 写出虚拟网卡的状态", "虚拟网卡" in shown and "已启用" in shown, shown[-500:])

    wait_until(lambda: received(ping(a, b.virtual_ip, count=1)) == 1, timeout=20, what="a ping 通 b")
    wait_until(lambda: "Unreachable" in ping(a, c.virtual_ip, count=1).stdout, timeout=30, what="a 知道 c 没有网卡")
    started = time.monotonic()
    to_c = dial(a.host, c.virtual_ip, 22, limit=5)
    t.check("发给没有网卡的节点：当场\"主机不可达\"", to_c.get("error") == "OSError" and time.monotonic() - started < FAST, str(to_c))

    printed = i3t(a, "hosts").stdout
    t.check("i3t hosts 写出网络里的名字", f"{b.virtual_ip}\tb.lab.i3t" in printed and f"{a.virtual_ip}\ta.lab.i3t" in printed, printed)
    hosts = private_hosts_file()
    original = hosts.read_text()
    written = i3t(a, "hosts", "--apply")
    t.check("i3t hosts --apply 写进 /etc/hosts，原来的行留着",
            written.returncode == 0 and hosts.read_text().startswith(original) and "b.lab.i3t" in hosts.read_text(), written.stderr)
    resolved = a.host.run("getent", "hosts", "b.lab.i3t", check=False).stdout
    t.check("靠 hosts 文件按名字找到 b", resolved.startswith(b.virtual_ip), resolved)
    removed = i3t(a, "hosts", "--remove")
    t.check("i3t hosts --remove 只去掉那一段", removed.returncode == 0 and hosts.read_text() == original, removed.stdout + removed.stderr)

    # 网络给虚拟网卡定的两项：管理员改了，节点收到新的 netmap 就自己把网卡重装一遍。
    def link_mtu(node: Node) -> int | None:
        found = re.search(r"mtu (\d+)", node.host.run("ip", "-o", "link", "show", "i3t0", check=False).stdout)
        return int(found.group(1)) if found else None

    t.check("a 用网络的默认 MTU 1280，b 用它本机设的 1200", (link_mtu(a), link_mtu(b)) == (1280, 1200), f"{link_mtu(a)} {link_mtu(b)}")
    before = offload_of(a)
    t.check("分段卸载默认开着", before in ("tcp", "tcp+udp"), before)
    changed = controller.ctl("network", "set", "--vnet-mtu", "1400", "--vnet-offload", "off")
    t.check("i3tctl network set --vnet-mtu / --vnet-offload：写下了", (changed.get("vnet_mtu"), changed.get("vnet_offload")) == (1400, False), str(changed))
    wait_until(lambda: link_mtu(a) == 1400 and offload_of(a) == "off", timeout=30, what="a 的网卡变成 MTU 1400、不用分段卸载")
    wait_until(lambda: offload_of(b) == "off", timeout=30, what="b 的网卡也不用分段卸载了")
    t.check("b 本机另设了 MTU：还是 1200", link_mtu(b) == 1200, str(link_mtu(b)))
    t.check("节点没有重启：还是原来的进程", a.proc.poll() is None and b.proc.poll() is None)
    wait_until(lambda: (detail(a).get("vnet") or {}).get("mtu") == 1400, timeout=30, what="a 把新的 MTU 报给 controller")
    wait_until(lambda: received(ping(a, b.virtual_ip, count=1)) == 1, timeout=20, what="网卡重装之后 a 又 ping 通 b")
    carried(t, a, b, "网卡重装之后")
    refused = controller.ctl("network", "set", "--vnet-mtu", "1501", check=False)
    t.check("范围外的 MTU：controller 不收，说得出范围", refused.returncode != 0 and "576" in refused.stderr and "1500" in refused.stderr,
            refused.stdout + refused.stderr)
    controller.ctl("network", "set", "--vnet-mtu", "1280", "--vnet-offload", "on")
    wait_until(lambda: link_mtu(a) == 1280 and offload_of(a) == before, timeout=30, what="改回去之后 a 的网卡回到原来的样子")
    wait_until(lambda: received(ping(a, b.virtual_ip, count=1)) == 1, timeout=20, what="改回去之后 a 又 ping 通 b")
    if t.failures:
        print(tail(a.read_log(), 30), tail(controller.log.read_text(errors="replace")), sep="\n  ---\n")


# 以前的透明访问装好之后、进程被杀掉时留在系统里的东西（它的表的样子、策略路由、dummy 网卡），用来确认新版本会拆掉它们。
OLD_TABLE = """
table ip i3t {
    chain refuse {
        type filter hook output priority filter; policy accept;
        ip daddr 10.66.0.0/16 ip daddr != 10.66.0.1 reject with icmp type admin-prohibited
    }
}
"""


def legacy(lab: Lab, work: Path, t: Checks) -> None:
    """配置文件里写着 [intercept]，系统里留着以前的透明访问的表、规则、路由和 dummy 网卡 i3t0。"""
    a, b = pair(lab, work)
    add_node_config(a, "[intercept]\nenabled = true\n")
    a.host.run("nft", "-f", "-", input=OLD_TABLE)
    a.host.run("ip", "rule", "add", "priority", "2033", "fwmark", "0x20000000/0x20000000", "lookup", "2033", "proto", "203")
    a.host.run("ip", "route", "add", "local", "0.0.0.0/0", "dev", "lo", "table", "2033", "proto", "203")
    a.host.run("ip", "link", "add", "i3t0", "type", "dummy")
    a.host.run("ip", "link", "set", "i3t0", "alias", "ice3tier", "up")
    start_pair(a, b)
    t.check("[intercept] 不让节点起不来，记一行", "该节已废弃" in a.read_log(), tail(a.read_log()))
    if installed(t, a, b):
        left = system_snapshot(a.host)
        t.check("以前的表、规则、路由都拆掉了", "table ip i3t {" not in left["nft"] and "2033" not in left["rules"] + left["routes"],
                snapshot_difference(left, left))
        t.check("以前的 dummy 网卡拆掉了，虚拟网卡用上了 i3t0", "dummy" not in a.host.run("ip", "-d", "link", "show", "i3t0").stdout)
        t.check("ping 通", received(ping(a, b.virtual_ip, count=2)) == 2)
    if t.failures:
        print(tail(a.read_log(), 30))


def internet_grant(lab: Lab, work: Path, t: Checks) -> None:
    """真实 controller 和动态 netmap。选出口要有授权，删组即时断流，down 时也可以退出公司模式。"""
    from harness import create_groups, metric, node_metrics, start_dns
    controller = Controller(lab.host("ctl"), work)
    controller.ctl("network", "create", "lab", "--cidr", "10.66.0.0/16")
    create_groups(controller, "travel")
    a = Node(lab.host("traveler"), work)
    b = Node(lab.host("office"), work, declare=("exit",))
    web = lab.host("saas")
    start_whoami(web)
    b.host.run("sysctl", "-qw", "net.ipv4.ip_forward=1")
    add_node_config(b, '[gateway]\ninterface = "up0"\n')
    b.join(controller)
    a.join(controller, "travel")
    if not installed(t, a, b):
        return

    def seen() -> str:
        return a.host.run("curl", "-sS", "--max-time", "1", f"http://{web.ip}/", check=False).stdout

    refused = a.i3t("set", "exit-node", str(b.id))
    t.check("没有出口授权时拒绝切换，保持原网络", refused.returncode != 0 and seen() == a.host.ip)
    start_dns(web, web.ip, 53, "travel.example", web.ip)
    controller.ctl("exit", "enable", str(b.id), "--internet-group", "travel", "--internet-dns", web.ip)
    wait_until(lambda: a.i3t("set", "exit-node", str(b.id)).returncode == 0, timeout=15, what="收到公司出口授权")
    t.check("命令确认时已阻断直出", "i3t_internet" in a.host.run("nft", "list", "tables").stdout)
    after = eventually_value(seen, lambda value: value == b.host.ip, timeout=25)
    if not t.check("重启后经公司出口访问 SaaS", after == b.host.ip, after):
        for n in (a, b):
            print(tail(n.read_log(), 18))
        return
    summary = a.i3t("status", check=True).stdout
    t.check("本机接口报告已确认的直出保护", any("exit-guard" in line and "on" in line for line in summary.splitlines()), summary[:450])
    answer = a.host.run("dig", "@192.168.8.1", "+short", "+time=2", "+tries=1", "travel.example", check=False)
    t.check("仅选择出口即可使用控制台指定 DNS", answer.stdout.strip() == web.ip and web.ip in summary, answer.stdout)
    # 用量：两端每 10 秒上报一次。controller 里网关自己报的和客户端看到的都要算上透明上网的这一份。
    size = 300_000
    a.host.run("curl", "-sS", "--max-time", "10", "-o", "/dev/null", f"http://{web.ip}/bytes/{size}", check=True)

    def exit_view() -> dict:
        return next(view for view in controller.ctl("exit", "list") if view["node"]["id"] == b.id)

    def counted(view: dict) -> bool:
        own = view["usage"] or {}
        observed = [seen for seen in view["observed"] if seen["by"]["id"] == a.id]
        return (own.get("bytes_from_target", 0) >= size and own.get("bytes_to_target", 0) > 0
                and any(seen["bytes_down"] >= size and seen["bytes_up"] > 0 for seen in observed))

    view = eventually_value(exit_view, counted, timeout=30)
    t.check("controller 看得到经公司出口的流量：网关报的和客户端看到的", counted(view),
            json.dumps({"usage": view["usage"], "observed": view["observed"]}))
    def traffic() -> dict:
        return {node.name: {key: controller.ctl("node", "show", str(node.id))[key] for key in ("tx_bytes", "rx_bytes")} for node in (a, b)}

    nodes = eventually_value(traffic, lambda seen: all(each["rx_bytes"] >= size and each["tx_bytes"] > 0 for each in seen.values()))
    t.check("两端节点的流量也算上了经公司出口的这一份",
            all(each["rx_bytes"] >= size and each["tx_bytes"] > 0 for each in nodes.values()), json.dumps(nodes))
    seen_by_a, seen_by_b = node_metrics(a), node_metrics(b)
    t.check("两端的 /metrics 里也有这份流量",
            metric(seen_by_a, "i3t_exit_observed_bytes_total", direction="down") >= size
            and metric(seen_by_b, "i3t_exit_bytes_total", direction="from_target") >= size,
            "\n".join(line for line in (seen_by_a + seen_by_b).splitlines() if "exit_observed_bytes" in line or "exit_bytes" in line))
    b.stop()
    t.check("公司网关下线不恢复本地网络", not seen())
    saved = a.i3t("status", check=True).stdout
    t.check("网关下线后仍保留本机选择", any("exit-node" in line and "exit-nodes" not in line and
            str(b.id) in line for line in saved.splitlines()), saved[:450])
    b.log.write_text("")
    b.start()
    recovered = eventually_value(seen, lambda value: value == b.host.ip, timeout=30)
    t.check("公司网关重新上线后只经原网关恢复", recovered == b.host.ip, recovered)
    controller.ctl("group", "delete", "travel")
    wait_until(lambda: not seen(), timeout=15, what="客户端收到撤权")
    t.check("撤权后不能继续上网或直出", not seen())
    a.i3t("down", check=True)
    t.check("down 仍阻断直出", not seen())
    a.stop()
    a.host.run("nft", "delete", "table", "inet", "i3t_internet")
    a.proc = a.host.spawn(binary("i3t"), "--state-dir", str(a.state), "run", log=a.log, env=a.env)
    wait_until(lambda: "i3t_internet" in a.host.run("nft", "list", "tables").stdout, timeout=15, what="服务恢复保护规则")
    t.check("保持 down 的服务重启后仍阻断直出", not seen())
    a.host.run("nft", "delete", "table", "inet", "i3t_internet")
    t.check("down 期间防火墙重载仍阻断", not seen())
    wait_until(lambda: "i3t_internet" in a.host.run("nft", "list", "tables").stdout, timeout=15, what="down 期间自动恢复规则")
    t.check("down 期间恢复了阻断链", not seen())
    a.i3t("set", "exit-node", "off", check=True)
    t.check("停机时明确退出公司模式可恢复网络", seen() == a.host.ip)


def internet_managed(lab: Lab, work: Path, t: Checks) -> None:
    """控制台指定网卡和网段。两端独立缓存授权，撤权经双方重启仍然有效。"""
    from harness import create_groups, start_controller
    controller = Controller(lab.host("ctl"), work)
    controller.ctl("network", "create", "lab", "--cidr", "10.66.0.0/16")
    create_groups(controller, "travel")
    a = Node(lab.host("traveler"), work)
    b = Node(lab.host("office"), work, declare=("exit",))
    subnet = "192.168.47.0/24"
    nas = private_link(lab, b.host, "company", subnet)
    start_whoami(nas)
    b.host.run("sysctl", "-qw", "net.ipv4.ip_forward=1")
    b.join(controller)
    a.join(controller, "travel")
    if not installed(t, a, b):
        return

    def connected() -> bool:
        return a.host.run("curl", "-sS", "--max-time", "2", f"http://{nas.ip}/", check=False).stdout == "192.168.47.1"

    def restart_offline() -> None:
        controller.host.stop(controller.proc)
        a.stop()
        b.stop()
        for node in (b, a):
            node.log.write_text("")
            node.start()
            # 日志中的“节点启动”早于 Core 接受写请求。确认已进入运行态才检查离线转发和解除。
            wait_until(lambda: node.i3t("status").returncode == 0, timeout=20, what=f"{node.name} 离线启动完成")

    t.check("仅声明能力不占用网关角色", not (b.state / "internet.active").exists())
    controller.ctl("exit", "enable", str(b.id), "--internet-group", "travel", "--internet-interface", "up0",
                   "--internet-subnet", subnet, "--internet-domain", "corp.example")
    # 模拟控制器最后一次看到的是客户端正在重装网卡。网关缓存里同时有授权和“对端没有网卡”的临时提示。
    a.i3t("set", "network", "off", check=True)

    def stale_adapter() -> bool:
        cached = json.loads((b.state / "netmap.json").read_text())
        return a.id in cached.get("no_vnet", []) and a.id in cached.get("internet", {}).get("clients", [])

    wait_until(stale_adapter, timeout=30, what="网关收到授权及网卡临时下线的报告")

    def gateway_ready() -> bool:
        cached = json.loads((a.state / "netmap.json").read_text())
        return b.id in cached.get("internet", {}).get("gateways", []) and b.id not in cached.get("no_vnet", [])

    # 成为网关时要重装网卡，这期间控制器记着它没有网卡。等它报完装好了再断开：断开时还有没确认的数据的话，
    # 之后的报告都发不出去，客户端一直选不了它。
    wait_until(gateway_ready, timeout=30, what="客户端看到网关的网卡装好了")
    hold = ("INPUT", "-s", controller.host.ip, "-p", "tcp", "--sport", "20331", "-j", "DROP")
    b.host.run("iptables", "-I", *hold)
    a.i3t("set", "network", "on", check=True)
    wait_until(lambda: a.i3t("status").returncode == 0, timeout=20, what="客户端重新启动")
    a.i3t("set", "exit-mode", "subnets", check=True)

    def select() -> bool:
        return a.i3t("set", "exit-node", str(b.id)).returncode == 0

    wait_until(select, timeout=25, what="取得托管网关授权")
    summary = wait_status(a, "protected")
    t.check("仅内网模式按控制台下发的网段和域名接管", subnet in summary and "corp.example" in summary and "granted" in summary,
            summary[:900])
    restart_offline()
    b.host.run("iptables", "-D", *hold)
    t.check("离线启动时不把旧网卡状态当成撤权", stale_adapter() and eventually_value(connected, bool, timeout=20))
    controller.proc = start_controller(controller.host, work / "controller", controller.database, controller.address, controller.out, controller.log)
    controller.ctl("group", "delete", "travel")
    def revoked() -> bool:
        cached = json.loads((b.state / "netmap.json").read_text())
        return a.id not in cached.get("internet", {}).get("clients", []) and "revoked" in a.i3t("status").stdout

    wait_until(revoked, timeout=30, what="两端分别确认撤权")
    t.check("撤权停止转发，保留原范围", not connected() and subnet in a.i3t("status", check=True).stdout)
    restart_offline()
    summary = wait_status(a, "revoked")
    t.check("离线再启动不复活旧授权", "revoked" in summary and not connected(), summary[:900])
    closed = a.i3t("set", "exit-node", "off")
    t.check("控制器离线且已撤权仍能关闭", closed.returncode == 0 and not (a.state / "internet.active").exists(),
            closed.stderr + tail(a.read_log(), 6))


def internet_restore(lab: Lab, work: Path, t: Checks) -> None:
    """保留磁盘状态，换全新网络命名空间，模拟内核重启后路由或防火墙安装失败。"""
    a = Node(lab.host("traveler"), work, 1)
    b = Node(lab.host("office"), work, 2, declare=("exit",))
    web = lab.host("saas")
    start_whoami(web)
    client = a.netmap(peers=[b.as_peer(inbound=False, outbound=False)])
    client["internet"] = {"gateways": [b.id]}
    add_node_config(a, '[network]\nexit_node = 2\n')
    a.start_static(client)
    if not installed(t, a):
        return
    a.i3t("down", check=True)
    a.stop()

    def seen() -> str:
        return a.host.run("curl", "-s", "--max-time", "1", f"http://{web.ip}/", check=False).stdout

    def firewall() -> bool:
        return "policy drop" in a.host.run("nft", "list", "table", "inet", "i3t_internet", check=False).stdout

    def routed() -> bool:
        return all("52913" in a.host.run("ip", family, "rule").stdout for family in ("-4", "-6"))

    def boot() -> None:
        a.log.write_text("")
        a.proc = a.host.spawn(binary("i3t"), "--state-dir", str(a.state), "run", "--static",
                              str(a.state / "static-netmap.json"), log=a.log, env=a.env)

    a.host = lab.host("preboot")
    a.host.run(binary("i3t"), "--state-dir", str(a.state), "network", "protect")
    t.check("网络启动前任务在 Core 尚未运行时已阻断直出", firewall() and routed() and not seen())

    a.host = lab.host("routeconflict")
    t.check("冷启动测试的物理网络可直连", seen() == a.host.ip)
    a.host.run("ip", "rule", "add", "pref", "15913", "to", "192.0.2.0/24", "lookup", "main")
    boot()
    wait_until(firewall, timeout=12, what="路由冲突时先装防火墙")
    t.check("冷启动路由冲突时仍无法直出", not seen() and "192.0.2.0/24" in a.host.run("ip", "rule").stdout)
    wait_until(lambda: "prohibit" in a.host.run("ip", "rule").stdout, timeout=10, what="路由冲突时的紧急阻断")
    a.host.run("nft", "delete", "table", "inet", "i3t_internet")
    t.check("策略路由冲突且防火墙重载时紧急阻断仍有效", not seen())
    a.host.run("ip", "rule", "del", "pref", "15913", "to", "192.0.2.0/24", "lookup", "main")
    wait_until(routed, timeout=15, what="down 期间补齐策略路由")
    wait_until(lambda: "prohibit" not in a.host.run("ip", "rule").stdout, timeout=10, what="常规保护恢复后撤下紧急规则")
    t.check("解除路由冲突没有放行", firewall() and not seen())
    a.stop()

    a.host = lab.host("nftconflict")
    a.host.run("nft", "add", "table", "inet", "i3t_internet")
    boot()
    wait_until(routed, timeout=12, what="防火墙冲突时保留策略路由")
    t.check("防火墙被占用时保留双栈禁止路由且不覆盖他人的表", not seen() and not firewall())
    a.host.run("nft", "delete", "table", "inet", "i3t_internet")
    wait_until(firewall, timeout=15, what="down 期间防火墙恢复")
    t.check("解除防火墙冲突没有放行", not seen())
    a.i3t("set", "exit-node", "off", check=True)
    t.check("仅明确关闭后恢复本地网络", seen() == a.host.ip)

    # 首次启用必须先预检。表或优先级冲突时不应改动当前网络，也不能留下未提交的选择。
    a.host.run("ip", "rule", "add", "pref", "15913", "to", "192.0.2.0/24", "lookup", "main")
    a.host.run("nft", "add", "table", "inet", "i3t_internet")
    failed = a.i3t("set", "exit-node", "2")
    t.check("首次选择预检冲突不写保护或选择", failed.returncode != 0 and seen() == a.host.ip and
            not (a.state / "internet.active").exists() and "exit_node =" not in (a.state / "config.toml").read_text(), failed.stderr)
    a.i3t("set", "exit-node", "off", check=True)
    t.check("冲突未解除时也能明确关闭，保留其他程序的规则", seen() == a.host.ip and
            "192.0.2.0/24" in a.host.run("ip", "rule").stdout and
            "i3t_internet" in a.host.run("nft", "list", "tables").stdout)

    a.host.run("ip", "rule", "del", "pref", "15913", "to", "192.0.2.0/24", "lookup", "main")
    a.host.run("nft", "delete", "table", "inet", "i3t_internet")
    a.i3t("set", "exit-node", "2", check=True)
    a.stop()
    marker = a.state / "internet.active"
    marker.write_bytes(b'{"target":')
    # 断电重启：换一个全新的命名空间，内核里一条规则也没有。记录坏了不等于同意直出，核实不了范围就按全局阻断。
    a.host = lab.host("corrupt")
    t.check("损坏记录冷启动前，新命名空间里没有规则、可直连", not firewall() and seen() == a.host.ip)
    guard = a.host.run(binary("i3t"), "--state-dir", str(a.state), "network", "protect", check=False)
    t.check("记录损坏时启动前任务报错，但已经装上阻断", guard.returncode != 0 and firewall() and routed() and not seen(), guard.stderr)
    a.host = lab.host("corruptcore")
    boot()
    wait_until(lambda: "review" in a.i3t("status").stdout, timeout=15, what="损坏记录进入待核查")
    t.check("记录损坏、冷启动后 Core 自己装上阻断", firewall() and routed() and not seen())
    a.host.run("nft", "delete", "table", "inet", "i3t_internet")
    wait_until(firewall, timeout=15, what="待核查期间巡检补回防火墙")
    t.check("待核查期间规则被删后巡检补回，仍不能直出", routed() and not seen())
    refused = a.i3t("set", "exit-node", "off")
    t.check("记录损坏时保留阻断，普通关闭不能猜测恢复方向",
            refused.returncode != 0 and marker.read_bytes() == b'{"target":' and firewall() and routed() and not seen(), refused.stderr)
    a.stop()
    cmd = (binary("i3t"), "--state-dir", str(a.state), "network", "recover")
    declined = a.host.run(*cmd, check=False)
    t.check("没有明确确认的紧急恢复不改动网络", declined.returncode != 0 and marker.exists() and not seen())
    for _ in range(2):
        a.host.run(*cmd, "--yes")
    boot()
    wait_until(lambda: "本机接口已启动" in a.read_log(), timeout=15, what="恢复后重启 Core")
    t.check("管理员恢复可重复，重启后保持关闭", not marker.exists() and not firewall() and not routed() and seen() == a.host.ip)

    # 记录完好，配置却指向别的网关（被手工改过、被旧副本覆盖）：同样核实不了，冷启动后同样阻断。
    a.i3t("set", "exit-node", "2", check=True)
    a.stop()
    config = a.state / "config.toml"
    config.write_text(config.read_text().replace("exit_node = 2", "exit_node = 9"))
    a.host = lab.host("mismatch")
    t.check("不一致记录冷启动前，新命名空间可直连", seen() == a.host.ip)
    boot()
    wait_until(lambda: "review" in a.i3t("status").stdout, timeout=15, what="记录与配置不一致进入待核查")
    t.check("记录与配置不一致、冷启动后仍然阻断直出", firewall() and routed() and not seen())
    a.stop()
    a.host.run(*cmd, "--yes")
    t.check("不一致的记录也只由管理员恢复放开", not marker.exists() and not firewall() and seen() == a.host.ip)


def internet(lab: Lab, work: Path, t: Checks) -> None:
    """出差办公。只有网关授权的客户端，真实 TCP、UDP、ICMP、DNS 与故障阻断。"""
    from harness import start_dns
    a = Node(lab.host("traveler"), work, 1)
    b = Node(lab.host("office"), work, 2, declare=("exit",))
    r = Node(lab.host("r"), work, 9, declare=("relay",))
    r.start_static(r.netmap(me={"relay": {}}, relays=[r.as_relay()], relay_clients=[a, b, r]))
    web = lab.host("saas")
    # 底层网络本身可走 IPv6，确保后面是保护规则在阻断。
    # lab 的公网核心只路由 IPv4。另接一条可以直达 SaaS 的 IPv6 链路。
    lablib.sh("ip", "link", "add", "leak6", "netns", a.host.name, "type", "veth",
              "peer", "name", "leak6", "netns", web.name)
    for host, last in ((a.host, 1), (web, 2)):
        host.run("sysctl", "-qw", "net.ipv6.conf.leak6.disable_ipv6=0")
        host.run("ip", "link", "set", "leak6", "up")
        host.run("ip", "-6", "addr", "add", f"2001:db8:113::{last}/64", "dev", "leak6", "nodad")

    def ipv6_ok() -> bool:
        return a.host.run("ping", "-6", "-c1", "-W1", "2001:db8:113::2", check=False).returncode == 0

    t.check("出差网络有可用的 IPv6", ipv6_ok())
    start_ticker(web, 9001)
    start_whoami(web)
    start_whoami(b.host, 8080)
    start_udp_echo(web, 5353)
    start_digest_server(web, 9000)
    start_dns(web, web.ip, 53, "service.example", web.ip)
    b.host.run("sysctl", "-qw", "net.ipv4.ip_forward=1")
    add_node_config(b, '[gateway]\ninterface = "up0"\n')
    add_node_config(a, f'[network]\nexit_node = 2\nexit_dns = "{web.ip}"\n')
    gateway = b.netmap(peers=[a.as_peer(inbound=False, outbound=False, attached=[(r, 5)])], me={"exit": {}}, relays=[r.as_relay()])
    gateway["internet"] = {"clients": [a.id]}
    client = a.netmap(peers=[b.as_peer(inbound=False, outbound=False, attached=[(r, 5)])], relays=[r.as_relay()])
    client["internet"] = {"gateways": [b.id]}
    b.start_static(gateway)
    a.start_static(client)
    if not installed(t, b, a):
        return

    def seen(ip: str, port: int = 80, timeout: int = 3) -> str:
        return a.host.run("curl", "-sS", "--max-time", str(timeout), f"http://{ip}:{port}/", check=False).stdout

    ip = seen(web.ip, timeout=10)
    if not t.check("SaaS 看到公司网关的公网 IP", ip == b.host.ip, ip):
        for n in (a, b):
            print(n.host.run("ip", "rule").stdout, n.host.run("nft", "list", "ruleset").stdout, tail(n.read_log(), 16))
        return
    t.check("公司模式阻断 IPv6 直出", not ipv6_ok())
    bypass = a.host.run("curl", "--interface", "up0", "-sS", "--max-time", "1", f"http://{web.ip}/", check=False)
    t.check("应用指定物理接口也不能绕过公司出口", bypass.returncode != 0)
    t.check("不能访问网关自己的虚拟和物理地址", not seen(b.virtual_ip, 8080, 1) and not seen(b.host.ip, 8080, 1))
    b.host.run("nft", "delete", "table", "inet", "i3t_internet")
    t.check("网关规则消失后仍不能访问网关本机", not seen(b.host.ip, 8080, 1))
    wait_until(lambda: "i3t_internet" in b.host.run("nft", "list", "tables").stdout, timeout=15, what="网关重新安装转发规则")
    recovered = eventually_value(lambda: seen(web.ip, timeout=1), lambda value: value == b.host.ip, timeout=20)
    t.check("恢复网关规则后仍只经指定出口上网", recovered == b.host.ip and not seen(b.host.ip, 8080, 1))
    # 网关出口网卡的默认路由消失超过一个巡检周期：暂停转发，虚拟网卡不拆；路由回来以后自己恢复，不用重启节点。
    default = b.host.run("ip", "-4", "route", "show", "default").stdout.split()
    via = default[default.index("via") + 1]
    b.host.run("ip", "route", "del", "default")
    time.sleep(7)  # 过了一次 5 秒的巡检
    t.check("网关上游断开后不转发，虚拟网卡还在", not seen(web.ip, timeout=1) and
            b.host.run("ip", "link", "show", "i3t0", check=False).returncode == 0)
    b.host.run("ip", "route", "replace", "default", "via", via, "dev", "up0")
    back = eventually_value(lambda: seen(web.ip, timeout=1), lambda value: value == b.host.ip, timeout=20)
    t.check("网关上游恢复后自动接着转发", back == b.host.ip, back + tail(b.read_log(), 8))
    # 防火墙重载清掉了防伪造规则：两种角色的巡检都把它装回去，经网卡的业务接着通。
    for node, role in ((b, "网关"), (a, "客户端")):
        node.host.run("nft", "delete", "table", "ip", "i3t0")
        wait_until(lambda: "table ip i3t0" in node.host.run("nft", "list", "tables").stdout,  # noqa: B023 - 当场等完
                   timeout=15, what=f"{role}装回防伪造规则")
    again = eventually_value(lambda: seen(web.ip, timeout=1), lambda value: value == b.host.ip, timeout=20)
    t.check("防伪造规则装回之后接着经公司出口上网", again == b.host.ip, again)
    # 客户端的基础阻断有一层没能确认（IPv6 的优先级被别人占了）：经网卡的放行收回，状态是 pending；冲突解除后自己恢复。
    foreign = ("pref", "15913", "to", "2001:db8:ffff::/48", "lookup", "main")
    a.host.run("ip", "-6", "rule", "add", *foreign)
    wait_until(lambda: not seen(web.ip, timeout=1), timeout=15, what="基础阻断没确认时收回经网卡的放行")
    status = a.i3t("status", check=True).stdout
    t.check("基础阻断没确认时报告 pending，也不能直出",
            any("exit-route" in line and "pending" in line for line in status.splitlines()) and not ipv6_ok(), status[:600])
    # 防伪造规则跟着网卡，各项各自维护：基础阻断没确认时也照样装回。
    a.host.run("nft", "delete", "table", "ip", "i3t0")
    wait_until(lambda: "table ip i3t0" in a.host.run("nft", "list", "tables").stdout, timeout=15,
               what="基础阻断没确认时客户端照样装回防伪造规则")
    a.host.run("ip", "-6", "rule", "del", *foreign)
    resumed = eventually_value(lambda: seen(web.ip, timeout=1), lambda value: value == b.host.ip, timeout=20)
    status = a.i3t("status", check=True).stdout
    t.check("冲突解除后自己恢复经公司出口上网", resumed == b.host.ip and
            any("exit-route" in line and "on" in line.split() for line in status.splitlines()), resumed + status[:600])
    echo = udp_dial(a.host, web.ip, 5353, b"hello")
    t.check("UDP 从同一公司出口出去", bytes.fromhex(echo.get("data", "")).startswith(b.host.ip.encode()), str(echo))
    t.check("ICMP Echo 经网关往返", received(ping(a, web.ip, count=2)) == 2)
    answer = a.host.run("dig", "@192.168.8.1", "+short", "+time=2", "+tries=1", "service.example", check=False)
    t.check("发给酒店解析器的 DNS 改走指定解析器", answer.stdout.strip() == web.ip, answer.stdout)
    digest = send_checked(a.host, web.ip, 9000, 2 * MB)
    t.check("单条 TCP 连接传输 2 MB 内容一致", digest.get("ok") is True, str(digest))
    # 前面断过网关的上游，那时退到了中继。自动选路要等直连稳定 30 秒才切回来，等它回到直连再测断开直连。
    wait_until(lambda: current_route(a, b).startswith("直连"), timeout=90, what="网关上游恢复后 a 到 b 回到直连")
    # 同一个 socket。先确认收到数据再切断直连，之后要收到远多于停顿期间缓存的数据。
    reader = """
import socket, sys
with socket.create_connection((sys.argv[1], 9001), timeout=20) as conn:
    print(len(conn.recv(64)), flush=True)
    input()
    print(len(conn.makefile('rb').read(32768)))
"""
    with subprocess.Popen(a.host.cmd(sys.executable, "-c", reader, web.ip), text=True, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as stream:
        t.check("切换前在直连上收到数据", int(stream.stdout.readline() or "0") > 0 and
                current_route(a, b).startswith("直连"), current_route(a, b))
        isolate(b.host, a.host)
        out, err = stream.communicate(input="go\n", timeout=30)
        t.check("同一 TCP 连接在中继上继续收包", out.strip() == "32768" and
                current_route(a, b).startswith("经 relay"), current_route(a, b) + err)
    b.stop()
    t.check("公司出口停止，不回落本地", not seen(web.ip, timeout=1))
    t.check("网关停下后拆掉了自己的选路", "52911" not in b.host.run("ip", "-4", "rule").stdout and
            not b.host.run("ip", "-4", "route", "show", "table", "52911", check=False).stdout.strip())
    # 断掉物理网络再恢复。此时本地已有可用默认路由，但公司出口仍然离线。
    gateway_ip = a.host.run("ip", "-4", "route", "show", "default").stdout.split()[2]
    a.host.run("ip", "link", "set", "up0", "down")
    a.host.run("ip", "link", "set", "up0", "up")
    a.host.run("ip", "route", "replace", "default", "via", gateway_ip, "dev", "up0")
    t.check("物理网络恢复也不会绕过失联的公司出口", not seen(web.ip, timeout=1) and not ipv6_ok())
    a.proc.kill()
    a.proc.wait(timeout=5)
    t.check("客户端异常退出后仍不能直出", not seen(web.ip, timeout=1))
    a.host.run("nft", "delete", "table", "inet", "i3t_internet")
    t.check("客户端和防火墙表同时消失，策略路由仍阻断双栈直出", not seen(web.ip, timeout=1) and not ipv6_ok())
    marked = a.host.run(sys.executable, "-c", """
import socket, sys
with socket.socket() as s:
    s.settimeout(1)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_MARK, 123)
    print(s.connect_ex((sys.argv[1], 80)))
""", web.ip)
    t.check("其他应用的 socket 标记不能绕过策略路由", int(marked.stdout) != 0)
    a.start_static(client)
    wait_until(lambda: a.host.run("ip", "link", "show", "i3t0", check=False).returncode == 0, timeout=15)
    a.i3t("set", "exit-node", "off", check=True)
    restored = eventually_value(lambda: seen(web.ip, timeout=1), lambda value: value == a.host.ip, timeout=12)
    t.check("关闭公司模式后恢复原公网 IP", restored == a.host.ip, restored)
    t.check("恢复本地 IPv6", ipv6_ok())
    t.check("专用规则已移除", all("52913" not in a.host.run("ip", family, "rule").stdout and
            "52913" not in a.host.run("ip", family, "route", "show", "table", "all").stdout for family in ("-4", "-6")) and
            "i3t_internet" not in a.host.run("nft", "list", "tables").stdout)


def internet_subnets(lab: Lab, work: Path, t: Checks) -> None:
    """公司和家中两台 NAS 同为 .2。通过两边不同的请求源地址区分，检查 SNAT、路由冲突和离线保护。"""
    a = Node(lab.host("traveler"), work, 1)
    b = Node(lab.host("office"), work, 2, declare=("exit",))
    r = Node(lab.host("r"), work, 9, declare=("relay",))
    r.start_static(r.netmap(me={"relay": {}}, relays=[r.as_relay()], relay_clients=[a, b, r]))
    web = lab.host("saas")
    subnet = "192.168.41.0/24"
    home = private_link(lab, a.host, "home", subnet)
    office = private_link(lab, b.host, "company", subnet)
    local_ip, company_ip = "192.168.41.99", "192.168.41.1"
    a.host.run("ip", "addr", "del", f"{company_ip}/24", "dev", "p-home")
    a.host.run("ip", "addr", "add", f"{local_ip}/24", "dev", "p-home")
    for host in (home, office, web):
        start_whoami(host)
    start_whoami(b.host, 8080)
    b.host.run("sysctl", "-qw", "net.ipv4.ip_forward=1", "net.ipv4.conf.all.rp_filter=1")

    def seen(ip: str, port: int = 80) -> str:
        return a.host.run("curl", "-sS", "--max-time", "2", f"http://{ip}:{port}/", check=False).stdout

    def reaches(ip: str, expected: str) -> bool:
        return eventually_value(lambda: seen(ip), lambda value: value == expected, timeout=20) == expected

    t.check("尚未选择公司出口时访问的是家中 NAS", home.ip == office.ip and seen(home.ip) == local_ip)
    add_node_config(a, '[network]\nexit_node = 2\nexit_mode = "subnets"\nexit_allow_lan = true\n')
    from harness import start_dns
    start_dns(office, office.ip, 53, "example", office.ip)
    start_dns(web, web.ip, 53, "example", web.ip)
    use_nameserver(web.ip)

    def lookup(name: str, tcp: bool = False) -> str:
        result = a.host.run("dig", f"@{web.ip}", "+tcp" if tcp else "+notcp", "+short", "+time=3", "+tries=1", name, check=False)
        return result.stdout.strip()

    role = {"internet_interface": "up0", "internet_subnets": [subnet], "internet_domains": ["corp.example"], "internet_dns": office.ip}
    gateway = b.netmap(peers=[a.as_peer(inbound=False, outbound=False, attached=[(r, 5)])],
                       me={"exit": role}, relays=[r.as_relay()])
    gateway["internet"] = {"clients": [a.id]}
    client = a.netmap(peers=[b.as_peer(inbound=False, outbound=False, attached=[(r, 5)])], relays=[r.as_relay()])
    client["internet"] = {"gateways": [b.id], "policies": [{"gateway": b.id, "subnets": [subnet], "domains": ["corp.example"]}]}
    b.start_static(gateway)
    a.start_static(client)
    if not installed(t, b, a):
        return

    if not t.check("仅内网访问的是公司 NAS，服务看到网关内网地址", reaches(office.ip, company_ip)):
        for node in (a, b):
            print(node.host.run("ip", "-4", "rule").stdout, node.host.run("ip", "-4", "route", "show", "table", "all").stdout,
                  tail(node.read_log(), 12))
        return
    # 目标收得到 SYN 但不回答时，应用的 connect 也必须等到超时。
    office.run("nft", "-f", "-", input="table inet syn_test { chain incoming { type filter hook input priority 0; policy accept; tcp dport 8088 counter drop; } ; }\n")
    opened = a.host.run("python3", "-c", "import socket,sys; socket.create_connection((sys.argv[1], 8088),timeout=2)", office.ip, check=False)
    observed = office.run("nft", "list", "table", "inet", "syn_test").stdout
    t.check("目标没回 SYN-ACK，网关不代答 TCP 握手", "TimeoutError" in opened.stderr and
            bool(re.search(r"counter packets [1-9]", observed)), opened.stderr + observed)
    t.check("仅内网不接管公网", seen(web.ip) == a.host.ip)
    replies = [lookup("corp.example"), lookup("nas.corp.example", tcp=True), lookup("notcorp.example")]
    t.check("网关只代查后缀本身及子域，支持本机 UDP 和 TCP，其余仍走本地 DNS",
            replies == [office.ip, office.ip, web.ip], repr(replies))
    t.check("Core 在运行时拒绝离线解除", a.i3t("network", "recover", "--yes").returncode != 0 and seen(office.ip) == company_ip)
    other = work / "other"
    other.mkdir()
    wrong = a.host.run(binary("i3t"), "--state-dir", str(other), "network", "recover", "--yes", check=False)
    t.check("换一个状态目录也不能解除本机在用的阻断", wrong.returncode != 0 and seen(office.ip) == company_ip)
    t.check("公司网段内的网关本机地址不开放", not seen(company_ip, 8080))
    a.i3t("set", "exit-mode", "full", check=True)
    t.check("切到全局后公网经公司，内网仍优先于家庭同名网段", reaches(web.ip, b.host.ip) and seen(office.ip) == company_ip)

    t.check("全局模式所有域名由网关代查", lookup("notcorp.example") == office.ip)
    # 内网路由删除后，即使节点还没巡检到，也不能命中公网出口表中的默认路由。
    b.host.run("ip", "route", "del", subnet, "dev", "p-company")
    missing = b.host.run("ip", "-4", "route", "get", office.ip, "from", a.virtual_ip, "iif", "i3t0", check=False)
    t.check("内网失去路由立即不可达，不走默认路由、不访问家中 NAS，公网照常",
            missing.returncode != 0 and "unreachable" in missing.stderr.lower() and not seen(office.ip) and seen(web.ip) == b.host.ip,
            missing.stdout + missing.stderr)
    b.host.run("ip", "route", "add", subnet, "dev", "p-company")
    t.check("内网路由恢复后重新经公司访问", reaches(office.ip, company_ip))

    # 外部规则只引用专用表，不匹配实际业务。网关必须停止公网转发，但仍能使用内网。
    foreign = ("pref", "100", "from", "192.0.2.1", "lookup", "52911")
    b.host.run("ip", "rule", "add", *foreign)
    wait_until(lambda: not b.host.run("ip", "-4", "route", "show", "table", "52911", check=False).stdout.strip(),
               timeout=15, what="发现公网表冲突并撤掉专用路由")
    t.check("公网选路冲突时不回退本机公网，内网仍可用", not seen(web.ip) and seen(office.ip) == company_ip)
    b.host.run("ip", "rule", "del", *foreign)
    t.check("公网冲突解除后恢复指定出口", reaches(web.ip, b.host.ip))
    a.i3t("set", "exit-mode", "subnets", check=True)
    # 公网解除接管时 TUN 可能还在重建。允许暂时不通，任何一次命中家中 NAS 都应立即失败。
    samples = []

    def split_ready() -> bool:
        samples.append((seen(office.ip), seen(web.ip)))
        return samples[-1][0] == local_ip or samples[-1] == (company_ip, a.host.ip)

    eventually_value(split_ready, bool, timeout=20)
    t.check("切回仅内网后恢复本机公网，重叠地址仍走公司", samples[-1] == (company_ip, a.host.ip), repr(samples))

    b.stop()
    rules = b.host.run("ip", "-4", "rule").stdout
    t.check("网关停机时清理内网和公网策略规则", all(f"{priority}:" not in rules for priority in (15909, 15910, 15911)), rules)
    t.check("仅内网时网关离线不改连家庭同地址，公网照常", not seen(home.ip) and seen(web.ip) == a.host.ip)
    web.run("nft", "-f", "-", input="table inet dns_test { chain incoming { type filter hook input priority 0; policy accept; meta l4proto { udp, tcp } th dport 53 counter; } ; }\n")
    offline = lookup("corp.example")
    count = web.run("nft", "list", "table", "inet", "dns_test").stdout
    other_reply = lookup("other.example")
    t.check("网关离线时公司查询不发给本地 DNS，其他域名仍可解析",
            "counter packets 0 " in count and other_reply == web.ip and offline != web.ip, repr((offline, count, other_reply)))
    a.i3t("set", "exit-node", "off", check=True)
    t.check("网关离线也能手动关闭，恢复家中 NAS", reaches(home.ip, local_ip) and seen(web.ip) == a.host.ip)


def internet_uplink(lab: Lab, work: Path, t: Checks) -> None:
    """公司网关有两条上游，选的出口网卡不是主路由表首选的那条：转发只走它，严格的反向路径检查下回包照样收下。
    出口网卡的 MTU 比虚拟网卡小：网关自己发的"需要分片"送到客户端，路径 MTU 探测接着工作。"""
    a = Node(lab.host("traveler"), work, 1)
    b = Node(lab.host("office"), work, 2, declare=("exit",))
    r = Node(lab.host("r"), work, 9, declare=("relay",))
    r.start_static(r.netmap(me={"relay": {}}, relays=[r.as_relay()], relay_clients=[a, b, r]))
    web = lab.host("saas")
    # 第二条上游：公司专线 up1，默认路由的 metric 比 up0 的大，主路由表首选的还是 up0。
    leased = "12.0.0.2"
    lablib.sh("ip", "link", "add", "up1", "netns", b.host.name, "type", "veth", "peer", "name", "c2-office", "netns", "core")
    lablib.sh("ip", "-n", "core", "addr", "add", "12.0.0.1/30", "dev", "c2-office")
    lablib.sh("ip", "-n", "core", "link", "set", "c2-office", "up")
    b.host.run("ip", "addr", "add", f"{leased}/30", "dev", "up1")
    b.host.run("ip", "link", "set", "up1", "up")
    b.host.run("ip", "route", "add", "default", "via", "12.0.0.1", "dev", "up1", "metric", "50")
    for conf in ("all", "up0", "up1"):
        b.host.run("sysctl", "-qw", f"net.ipv4.conf.{conf}.rp_filter=1")
    b.host.run("sysctl", "-qw", "net.ipv4.ip_forward=1")
    start_whoami(web)
    start_digest_server(web, 9000)
    add_node_config(b, '[gateway]\ninterface = "up1"\n')
    add_node_config(a, f'[network]\nexit_node = 2\nexit_dns = "{web.ip}"\n')
    gateway = b.netmap(peers=[a.as_peer(inbound=False, outbound=False, attached=[(r, 5)])], me={"exit": {}}, relays=[r.as_relay()])
    gateway["internet"] = {"clients": [a.id]}
    client = a.netmap(peers=[b.as_peer(inbound=False, outbound=False, attached=[(r, 5)])], relays=[r.as_relay()])
    client["internet"] = {"gateways": [b.id]}
    b.start_static(gateway)
    a.start_static(client)
    if not installed(t, b, a):
        return

    def seen(timeout: int = 3) -> str:
        return a.host.run("curl", "-sS", "--max-time", str(timeout), f"http://{web.ip}/", check=False).stdout

    ip = eventually_value(lambda: seen(timeout=2), lambda value: value == leased, timeout=20)
    if not t.check("SaaS 看到的是选的出口网卡 up1 的地址", ip == leased, ip):
        warnings = [line for line in b.read_log().splitlines() if " WARN " in line or " ERROR " in line]
        print(b.host.run("ip", "-4", "rule").stdout, b.host.run("ip", "-4", "route", "show", "table", "all").stdout,
              "\n".join(warnings[-12:]))
        return
    t.check("网关本机的流量仍按主路由表走 up0", "dev up0" in b.host.run("ip", "-4", "route", "get", web.ip).stdout)
    # DHCP 换了 up1 的网关：下一次对账跟着换。这里换成同一台路由器的另一个写法（onlink），看专用表跟着变。
    b.host.run("ip", "route", "replace", "default", "via", "12.0.0.1", "dev", "up1", "metric", "50", "onlink")
    wait_until(lambda: "onlink" in b.host.run("ip", "-4", "route", "show", "table", "52911").stdout, timeout=15,
               what="专用表跟上出口网卡的默认路由")
    t.check("跟上之后照样经 up1 出去", eventually_value(seen, lambda value: value == leased, timeout=10) == leased)
    # up1 的默认路由没了：不改走 up0，暂停转发；回来之后自己恢复。
    b.host.run("ip", "route", "del", "default", "dev", "up1")
    time.sleep(7)  # 过了一次 5 秒的巡检
    t.check("出口网卡没有默认路由时不改走别的网卡", not seen(timeout=1))
    b.host.run("ip", "route", "add", "default", "via", "12.0.0.1", "dev", "up1", "metric", "50")
    back = eventually_value(lambda: seen(timeout=1), lambda value: value == leased, timeout=20)
    t.check("出口网卡的默认路由回来之后接着经它转发", back == leased, back + tail(b.read_log(), 8))
    # 别的程序的规则查专用表 52911：网关撤掉表里自己的路由（不然本机流量会跟着走 up1），暂停转发；规则拿掉之后恢复。
    b.host.run("ip", "rule", "add", "pref", "100", "lookup", "52911")
    wait_until(lambda: not b.host.run("ip", "-4", "route", "show", "table", "52911", check=False).stdout.strip(),
               timeout=15, what="有冲突时撤掉专用表里自己的路由")
    t.check("专用表被别的规则引用时，网关本机流量仍走 up0，也不转发",
            "dev up0" in b.host.run("ip", "-4", "route", "get", web.ip).stdout and not seen(timeout=1))
    b.host.run("ip", "rule", "del", "pref", "100", "lookup", "52911")
    back = eventually_value(lambda: seen(timeout=1), lambda value: value == leased, timeout=20)
    t.check("冲突解除后接着经 up1 转发", back == leased, back + tail(b.read_log(), 8))
    # 出口网卡的默认路由上设了 MTU（上级链路比网卡小）：专用表照抄，网关按它发"需要分片"，源是它的虚拟 IP。
    b.host.run("ip", "route", "replace", "default", "via", "12.0.0.1", "dev", "up1", "metric", "50", "mtu", "1050")
    wait_until(lambda: "mtu 1050" in b.host.run("ip", "-4", "route", "show", "table", "52911").stdout, timeout=15,
               what="专用表抄上路由的 MTU")
    probe = a.host.run("ping", "-M", "do", "-s", "1100", "-c", "2", "-i", "0.5", "-W", "2", web.ip, check=False)
    learned = a.host.run("ip", "-4", "route", "get", web.ip).stdout
    t.check("客户端按出口路由上的 MTU 收到需要分片", "mtu 1050" in learned or "mtu = 1050" in probe.stdout,
            probe.stdout + probe.stderr + learned)
    a.host.run("ip", "route", "flush", "cache")
    b.host.run("ip", "route", "replace", "default", "via", "12.0.0.1", "dev", "up1", "metric", "50")
    # 专线的 MTU 比虚拟网卡（1280）小：网关转发时发"需要分片"，源是它的虚拟 IP。
    b.host.run("ip", "link", "set", "up1", "mtu", "1050")
    lablib.sh("ip", "-n", "core", "link", "set", "c2-office", "mtu", "1050")
    probe = a.host.run("ping", "-M", "do", "-s", "1100", "-c", "2", "-i", "0.5", "-W", "2", web.ip, check=False)
    learned = a.host.run("ip", "-4", "route", "get", web.ip).stdout
    t.check("客户端收到网关发的需要分片，记下路径 MTU", "mtu 1050" in learned or "mtu = 1050" in probe.stdout,
            probe.stdout + probe.stderr + learned)
    a.host.run("ip", "route", "flush", "cache")
    digest = send_checked(a.host, web.ip, 9000, 2 * MB)
    t.check("TCP 经小 MTU 的专线传 2 MB 内容一致（路径 MTU 探测有效）", digest.get("ok") is True, str(digest))
    b.stop()
    t.check("网关停下后拆掉了自己的选路", "52911" not in b.host.run("ip", "-4", "rule").stdout and
            not b.host.run("ip", "-4", "route", "show", "table", "52911", check=False).stdout.strip())


SCENARIOS = {
    "internet": internet, "internet_grant": internet_grant, "internet_managed": internet_managed, "internet_restore": internet_restore,
    "internet_uplink": internet_uplink, "internet_subnets": internet_subnets,
    "basics": basics, "rules": rules, "relay": relay, "tcp_relay": tcp_relay, "tcp_relay_flood": tcp_relay_flood, "nat": nat, "bundling": bundling, "firewall": firewall, "privilege": privilege,
    "overlap": overlap, "overlap_lan": overlap_lan, "renumbered": renumbered, "appears": appears, "own_port": own_port,
    "leftover": leftover, "restart": restart, "mtu": mtu, "forward": forward,
    "offload": offload,
    "lan": lan, "lan_iptables": lan_iptables, "lan_old_nft": lan_old_nft, "accept_rule": accept_rule, "legacy_raw": legacy_raw,
    "hostile": hostile, "managed": managed, "legacy": legacy,
}


def main() -> int:
    lablib.enter()
    names = sys.argv[1:] or list(SCENARIOS)
    t = Checks()
    for name in names:
        print(f"== {name}：{(SCENARIOS[name].__doc__ or '').strip()}", flush=True)
        with tempfile.TemporaryDirectory(prefix=f"i3t-e2e-{name}-") as work, Lab() as lab:
            try:
                SCENARIOS[name](lab, Path(work), t)
            except Exception as err:  # noqa: BLE001 - 一个场景出错不影响后面的场景
                t.check(f"{name} 没有跑完", False, repr(err))
        time.sleep(0.3)
    return t.summary()


if __name__ == "__main__":
    sys.exit(main())
