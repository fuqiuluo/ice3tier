#!/usr/bin/env python3
"""选路的端到端测试：自动选路、延迟优先和多级中转、局域网发现、relay 下线通知。节点用静态的 netmap 运行，不需要 controller。

    python3 tests/e2e/test_routing.py [场景名...]
"""

from __future__ import annotations

import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lab as lablib  # noqa: E402
from harness import Checks, Node, current_route, flow_routes, route_changes, shape_between, start_whoami, tail  # noqa: E402
from lab import Lab, NatKind, Shape, wait_until  # noqa: E402


def reaches(node: Node, url: str, via: Node, expect: str, timeout: float = 30) -> bool:
    """反复尝试，直到经 `via` 访问 `url` 得到 `expect`，或者超时。建连和找路都要一点时间。"""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if node.curl(url, via=via, timeout=6).stdout == expect:
            return True
        time.sleep(0.5)
    return False


def start_download(node: Node, url: str, via: Node, megabytes: float, rate: str, output: Path | None = None):
    """在后台开始一次限速下载，返回进程和应有的字节数。限速是为了让它持续一两分钟，中间好换路。"""
    size = int(megabytes * 1_000_000)
    cmd = node.host.cmd("curl", "-sS", "--max-time", "400", "--limit-rate", rate, "-o", str(output or "/dev/null"), "-w", "%{size_download}",
                        "-x", node.entry(via).url("socks5h"), f"{url}bytes/{size}")
    return subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True), size


def finished_intact(download, size: int, timeout: float = 400) -> tuple[bool, str]:
    out, err = download.communicate(timeout=timeout)
    return download.returncode == 0 and out == str(size), f"下载了 {out!r}，应该是 {size}；{err.strip()}"


def waited(condition, timeout: float, what: str) -> bool:
    try:
        wait_until(condition, timeout=timeout, interval=0.5, what=what)
        return True
    except TimeoutError:
        return False


def auto_faster_relay(lab: Lab, work: Path, t: Checks) -> None:
    """自动选路：零丢包直连也能换到明显更快的中继，优势消失后稳定回切，全程下载同一文件。"""
    web = lab.host("web")
    start_whoami(web)
    relay = Node(lab.host("r"), work, 8, declare=("relay",))
    a = Node(lab.host("a"), work, 1)
    d = Node(lab.host("d"), work, 2, declare=("exit",))

    # 中继上联双向各加 15 ms，a—r 和 d—r 两段的 RTT 都是 30 ms。静态挂靠里的末段 RTT 不会跟着 tc 变，
    # 所以实验中只调整直连。两端均省略 routing，验证默认行为。没有控制器下发单向丢包探测能力。
    relay.host.shape(Shape(rtt_ms=30))
    shape_between(a.host, d.host, Shape(rtt_ms=140))
    relays = [relay.as_relay()]
    attached = [(relay, 30)]
    relay.start_static(relay.netmap(me={"relay": {}}, relays=relays, relay_clients=[a, d]))
    a.start_static(a.netmap(peers=[d.as_peer(attached=attached, exit=True)], relays=relays, proxies=[a.proxy_to(d)]))
    d.start_static(d.netmap(peers=[a.as_peer(attached=attached)], relays=relays, me={"exit": {}}))
    url = f"http://{web.ip}/"
    if not t.check("a 经 d 出去访问得到", reaches(a, url, d, d.host.ip), tail(a.read_log(), 10)):
        return

    # 下载数据由 d 发出，a 负责发请求和确认。两端独立切换，两边的日志都要检查。
    directions = [(a, d), (d, a)]

    def both_direct() -> bool:
        return all(current_route(src, dst).startswith("直连 ") for src, dst in directions)

    if not t.check("两端先走健康直连", waited(both_direct, 15, "直连验证"), str([route_changes(*pair) for pair in directions])):
        return
    initial = [len(route_changes(*pair)) for pair in directions]
    via = f"经 relay {relay.id}"
    # 在 HTTP 服务端限速，40 MB 足够维持 320 秒。回切后解除限速，无须等满整个时间。
    web.shape(Shape(rate_mbit=1))
    output = work / "download.bin"
    download, size = start_download(a, url, d, 40, rate="10M", output=output)
    try:
        wait_until(lambda: output.exists() and output.stat().st_size > 0 and both_direct(), timeout=10, what="直连下载开始")
        wait_until(lambda: all(current_route(*pair) == via for pair in directions), timeout=90, what="双方主动改走中继")
        relayed = output.stat().st_size
        # 直连一直可用。跨过回切观察期，中继优势仍在就不能换回去。
        time.sleep(35)
        t.check("保持中继期间仍在下载", relayed < output.stat().st_size < size and download.poll() is None)
        t.check("中继明显更快时保持中继", all(current_route(*pair) == via for pair in directions))
        shape_between(a.host, d.host, Shape(rtt_ms=35))
        changed = time.monotonic()
        wait_until(both_direct, timeout=150, interval=0.5, what="中继优势消失后两端回切直连")
        elapsed = time.monotonic() - changed
        t.check("直连恢复后先观察再回切", elapsed >= 29, f"{elapsed:.1f} 秒")
        t.check("两端都回切时同一次下载仍在进行", download.poll() is None and output.stat().st_size < size)
        web.shape(None)
        ok, detail = finished_intact(download, size, timeout=60)
        with output.open("rb") as data:
            intact = all(chunk == b"x" * len(chunk) for chunk in iter(lambda: data.read(1 << 20), b""))
        t.check("两次切换期间下载不断，字节数和内容均正确", ok and output.stat().st_size == size and intact, detail)
    except TimeoutError:
        # 没等到换路时，只有节点自己的日志说得清它看到了什么、在等什么。
        for node in (a, d):
            print(f"{node.name} 的日志：\n{tail(node.read_log(), 200)}", flush=True)
        raise
    finally:
        if download.poll() is None:
            download.kill()
            download.communicate()
        for (src, dst), offset in zip(directions, initial):
            changes = route_changes(src, dst)[offset:]
            expected = (len(changes) == 2 and changes[0][0] == via and "持续更快" in changes[0][1]
                        and changes[1][0].startswith("直连 ") and "回到直连" in changes[1][1])
            t.check(f"{src.name} 到 {dst.name} 仅因提速和恢复各换路一次", expected, str(changes))


def auto_directional_loss(lab: Lab, work: Path, t: Checks) -> None:
    """只有下载方向的直连丢探测包。发送端切到更可靠但略慢的中继，反向保持直连。"""
    web = lab.host("web")
    start_whoami(web)
    relay = Node(lab.host("r"), work, 8, declare=("relay",))
    a = Node(lab.host("a"), work, 1)
    d = Node(lab.host("d"), work, 2, declare=("exit",))
    relay.host.shape(Shape(rtt_ms=22))
    shape_between(a.host, d.host, Shape(rtt_ms=30))
    relays = [relay.as_relay()]
    attached = [(relay, 22)]
    relay.start_static(relay.netmap(me={"relay": {}}, relays=relays, relay_clients=[a, d]))
    download_peer = {**d.as_peer(attached=attached, exit=True), "quality_probes": True}
    request_peer = {**a.as_peer(attached=attached), "quality_probes": True}
    a.start_static(a.netmap(peers=[download_peer], relays=relays, proxies=[a.proxy_to(d)]))
    d.start_static(d.netmap(peers=[request_peer], relays=relays, me={"exit": {}}))
    url = f"http://{web.ip}/"
    if not t.check("先连通下载出口", reaches(a, url, d, d.host.ip), tail(a.read_log(), 10)):
        return
    wait_until(lambda: all(current_route(x, y).startswith("直连 ") for x, y in [(a, d), (d, a)]), timeout=15, what="双向直连")
    before = len(route_changes(d, a)), len(route_changes(a, d))
    # 只影响 d → a 的 UDP 直连。每七个普通 PING 丢一个以触发复测，保活重试仍能收到回答。
    # 成对复测的请求里，UDP 头之后第 17 字节（从 0 数）是步骤，1 是样本；第 18 字节是序号，经中继的那份最高位是 1。
    # 固定丢九个直连样本，跨六组，保留开始和查询。
    # 在接收侧模拟线路丢包。发送侧 OUTPUT 丢弃会返回 EPERM，那是已知的本地拒发，整轮必须作废。
    a.host.run("nft", "-f", "-", input=f"""
table ip quality {{
    chain input {{
        type filter hook input priority 0; policy accept;
        ip saddr {d.host.ip} udp dport 20330 @th,64,8 0x08 numgen inc mod 7 0 drop
        ip saddr {d.host.ip} udp dport 20330 @th,64,8 0x12 @th,200,8 0x01 @th,208,8 {{ 0, 4, 11, 15, 20, 27, 30, 43, 59 }} drop
    }}
}}
""")
    web.shape(Shape(rate_mbit=1))
    download, size = start_download(a, url, d, 15, rate="10M")
    try:
        via = f"经 relay {relay.id}"
        changed = waited(lambda: current_route(d, a) == via, 90, "下载发送端因丢包切往中继")
        forward = route_changes(d, a)[before[0]:]
        t.check("只有一次换路，原因是 60 个去程样本里直连丢 9 个，中继一个不丢",
                changed and len(forward) == 1 and "直连丢失 9 个，中继丢失 0 个" in forward[0][1], str(forward))
        t.check("换路时下载仍在继续", download.poll() is None)
        if changed:
            # 恢复直连。中继自己的保活始终正常，只停止转发这个方向的单跳数据和端到端探测。
            a.host.run("nft", "delete", "table", "ip", "quality")
            relay.host.run("nft", "-f", "-", input=f"""
table ip forwarding {{
    chain input {{
        type filter hook input priority 0; policy accept;
        ip saddr {d.host.ip} udp dport 20330 @th,64,8 0x01 drop
    }}
}}
""")
            back = waited(lambda: current_route(d, a).startswith("直连 "), 20, "单跳转发失效后回到直连")
            changes = route_changes(d, a)[before[0]:]
            t.check("端到端探测超时后绕过停留期回切直连", back and len(changes) == 2
                    and "端到端探测持续无响应" in changes[-1][1], str(changes))
        web.shape(None)
        ok, detail = finished_intact(download, size, timeout=60)
        t.check("丢包换路期间下载完整", ok, detail)
        reverse = route_changes(a, d)[before[1]:]
        t.check("整个下载期间反向保持直连", not reverse and current_route(a, d).startswith("直连 "), str(reverse))
    finally:
        if download.poll() is None:
            download.kill()
            download.communicate()


def lowest_cost_two_relays(lab: Lab, work: Path, t: Checks) -> None:
    """延迟优先：直连又慢又丢包时走两个 relay；条件对调之后换回直连。正在进行的下载不断。"""
    web = lab.host("web")
    start_whoami(web)
    r1 = Node(lab.host("r1"), work, 8, declare=("relay",))
    r2 = Node(lab.host("r2"), work, 9, declare=("relay",))
    a = Node(lab.host("a"), work, 1)
    d = Node(lab.host("d"), work, 2, declare=("exit",))

    # a—d 直连往返 120ms、每个方向丢 2%；a—r1、r2—d 各 10ms，骨干 r1—r2 是 20ms；a 自己到 r2 很慢（150ms）。
    # 所以 a 到 d：直连约 127，只经 r2 约 161，经 r1、r2 两级约 42。
    shape_between(a.host, d.host, Shape(rtt_ms=120, loss_pct=2))
    shape_between(a.host, r1.host, Shape(rtt_ms=10))
    shape_between(r1.host, r2.host, Shape(rtt_ms=20))
    shape_between(r2.host, d.host, Shape(rtt_ms=10))
    shape_between(a.host, r2.host, Shape(rtt_ms=150))

    relays = [r1.as_relay(), r2.as_relay()]
    lowest_cost = {"routing": "lowest_cost"}
    for relay in (r1, r2):
        relay.start_static(relay.netmap(me={"relay": {}}, relays=relays, relay_clients=[a, d, r1, r2]))
    a.start_static(a.netmap(peers=[d.as_peer(attached=[(r2, 10)], exit=True)], relays=relays, me=lowest_cost, proxies=[a.proxy_to(d)]))
    d.start_static(d.netmap(peers=[a.as_peer(attached=[(r1, 10)])], relays=relays, me={"exit": {}, **lowest_cost}))

    url = f"http://{web.ip}/"
    t.check("a 经 d 出去访问得到", reaches(a, url, d, d.host.ip), tail(a.read_log(), 8))
    two_relays = f"经 relay {r1.id} → {r2.id}"
    converged = waited(lambda: current_route(a, d) == two_relays, 90, "a 到 d 改走两个 relay")
    t.check("直连又慢又丢包时，延迟优先选了经两个 relay 的路径", converged, f"现在是 {current_route(a, d)}；经过 {route_changes(a, d)}")
    reasons = [reason for route, reason in route_changes(a, d) if route == two_relays]
    t.check("换路的原因里写着代价", bool(reasons) and "延迟优先" in reasons[-1] and "ms" in reasons[-1], str(reasons))
    fast = a.host.run("curl", "-sS", "--max-time", "10", "-o", "/dev/null", "-w", "%{time_total}", "-x",
                      a.entry(d).url("socks5h"), url, check=False)
    t.check("经两个 relay 的请求确实比直连的往返快", fast.returncode == 0 and float(fast.stdout or 9) < 0.110, f"用了 {fast.stdout!r} 秒")

    download, size = start_download(a, url, d, 30, rate="200k")
    time.sleep(3)
    # 对调：直连变好（不加任何限制），骨干变差（往返 200ms）。
    shape_between(a.host, d.host, None)
    shape_between(r1.host, r2.host, Shape(rtt_ms=200))
    swapped = time.monotonic()
    back = waited(lambda: current_route(a, d).startswith("直连 "), 120, "a 到 d 换回直连")
    took = time.monotonic() - swapped
    t.check("条件对调之后换回了直连", back, f"现在是 {current_route(a, d)}；经过 {route_changes(a, d)[-3:]}")
    # 估计值要先跟上新的条件，然后连续 3 个评估窗口（15 秒）都更优才换；不会一看到变化就跳。
    t.check("换回去之前经过了迟滞", took >= 12, f"只用了 {took:.1f} 秒")
    last_reason = route_changes(a, d)[-1][1] if route_changes(a, d) else ""
    t.check("这一次的原因是连续几个评估窗口代价更低", "连续 3 个评估窗口" in last_reason, last_reason)
    ok, detail = finished_intact(download, size)
    t.check("两次换路期间下载没有断，字节数对得上", ok, detail)
    print("  a 到 d 的每一次换路：", *[f"    {route}：{reason}" for route, reason in route_changes(a, d)], sep="\n")
    if t.failures:
        print(tail(a.read_log(), 30), tail(r1.read_log(), 15), sep="\n  ---\n")


def same_lan(lab: Lab, work: Path, t: Checks) -> None:
    """两个节点在同一个 NAT 后面，谁也不知道谁的地址，也没有 relay 和 controller：靠局域网信标找到对方，直连。"""
    web = lab.host("web")
    start_whoami(web)
    nat = lab.nat("nat-x", NatKind.SYMMETRIC)
    a = Node(nat.host("a"), work, 1)
    b = Node(nat.host("b"), work, 2, declare=("exit",))
    a.start_static(a.netmap(peers=[b.as_peer(endpoints=False, exit=True)], proxies=[a.proxy_to(b)]))
    b.start_static(b.netmap(peers=[a.as_peer(endpoints=False)], me={"exit": {}}))

    url = f"http://{web.ip}/"
    t.check("同一个局域网里的两个节点互相找到了：a 经 b 出去，目标看到的是 NAT 的公网地址", reaches(a, url, b, nat.ip, timeout=40),
            tail(a.read_log(), 10))
    lan_direct = f"直连 {b.host.ip}:20330"
    t.check("a 到 b 走的是局域网里的直连地址", current_route(a, b) == lan_direct, f"现在是 {current_route(a, b)}")
    t.check("a 的日志里记着是从信标里看到 b 的", "在局域网里看到了对端" in a.read_log())
    big = a.curl(f"{url}bytes/5000000", via=b, extra=("-o", "/dev/null", "-w", "%{size_download}"))
    t.check("局域网直连上下载 5MB", big.stdout == "5000000", f"下载了 {big.stdout!r} {big.stderr.strip()}")
    if t.failures:
        print(tail(a.read_log(), 30), tail(b.read_log(), 30), sep="\n  ---\n")


def graceful_relay_shutdown(lab: Lab, work: Path, t: Checks) -> None:
    """正在用的 relay 正常退出：它先通知挂靠的节点，节点立刻换到另一个 relay，下载不断。

    r1 收到的是 SIGTERM，走的是节点平常的退出流程。通知由 relay 角色在进程退出、它被丢弃时发出；
    节点的装配调用了 `Relay::announce_shutdown` 之后，通知会在退出流程的一开始就发出，这个场景照样成立。
    """
    web = lab.host("web")
    start_whoami(web)
    r1 = Node(lab.host("r1"), work, 8, declare=("relay",))
    r2 = Node(lab.host("r2"), work, 9, declare=("relay",))
    a = Node(lab.nat("nat-a", NatKind.SYMMETRIC).host("a"), work, 1)
    b = Node(lab.nat("nat-b", NatKind.SYMMETRIC).host("b"), work, 2, declare=("exit",))
    relays = [r1.as_relay(), r2.as_relay()]
    for relay in (r1, r2):
        relay.start_static(relay.netmap(me={"relay": {}}, relays=relays, relay_clients=[a, b, r1, r2]))
    # 两个节点都在对称型 NAT 后面，只能经 relay。默认模式：用对端挂靠表里排第一的 r1。
    attached = [(r1, 5), (r2, 6)]
    a.start_static(a.netmap(peers=[b.as_peer(endpoints=False, attached=attached, exit=True)], relays=relays, proxies=[a.proxy_to(b)]))
    b.start_static(b.netmap(peers=[a.as_peer(endpoints=False, attached=attached)], relays=relays, me={"exit": {}}))

    url, expect = f"http://{web.ip}/", lab.hosts["nat-b"].ip
    t.check("经 relay 到达", reaches(a, url, b, expect, timeout=40), tail(a.read_log(), 8))
    t.check("开始时经 r1", current_route(a, b) == f"经 relay {r1.id}", current_route(a, b))

    download, size = start_download(a, url, b, 12, rate="1M")
    time.sleep(4)
    r1.stop()
    stopped = time.monotonic()
    moved = waited(lambda: current_route(a, b) == f"经 relay {r2.id}", 20, "a 到 b 改经 r2")
    took = time.monotonic() - stopped
    t.check("r1 退出之后 a 改经 r2", moved, f"现在是 {current_route(a, b)}")
    reason = route_changes(a, b)[-1][1] if route_changes(a, b) else ""
    t.check("换路是因为收到了 r1 的下线通知，不是等保活超时才发现", "relay 通知即将下线" in reason and took < 3, f"{took:.1f} 秒；原因：{reason}")
    t.check("b 也收到了通知", "relay 通知即将下线" in b.read_log(), tail(b.read_log(), 8))
    t.check("通知是 r1 退出时自己发的", "relay 即将下线" in r1.read_log(), tail(r1.read_log(), 8))
    ok, detail = finished_intact(download, size)
    t.check("下载途中正常停掉正在用的 relay，下载没有断", ok, detail)
    summaries = flow_routes(a)
    # relay 写名字（netmap 里的名字，和 i3t routes 一样）。
    t.check("这条流结束时的摘要写出开始时经 r1、结束时经 r2、中间换过路",
            (f"经 {r1.name}", f"经 {r2.name}", "true") in summaries, str(summaries[-3:]))
    exit_side = flow_routes(b)
    t.check("出口那一侧的摘要也写着它到 a 的路换过", any(changed == "true" for _, _, changed in exit_side), str(exit_side[-3:]))
    if t.failures:
        print(tail(a.read_log(), 40), tail(r1.read_log(), 20), sep="\n  ---\n")


SCENARIOS = {
    "auto_faster_relay": auto_faster_relay,
    "auto_directional_loss": auto_directional_loss,
    "lowest_cost_two_relays": lowest_cost_two_relays,
    "same_lan": same_lan,
    "graceful_relay_shutdown": graceful_relay_shutdown,
}


def main() -> int:
    lablib.enter()
    names = sys.argv[1:] or list(SCENARIOS)
    t = Checks()
    for name in names:
        print(f"== {name}：{(SCENARIOS[name].__doc__ or '').strip().splitlines()[0]}", flush=True)
        with tempfile.TemporaryDirectory(prefix=f"i3t-e2e-{name}-") as work, Lab() as lab:
            try:
                SCENARIOS[name](lab, Path(work), t)
            except Exception as err:  # noqa: BLE001 - 一个场景出错不影响后面的场景
                t.check(f"{name} 没有跑完", False, repr(err))
        # 每个场景用全新的命名空间；上一个场景的要等进程退干净才能重名。
        time.sleep(0.3)
    return t.summary()


if __name__ == "__main__":
    sys.exit(main())
