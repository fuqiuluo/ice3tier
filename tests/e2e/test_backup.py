#!/usr/bin/env python3
"""controller 的备份与恢复，照部署文档里写的做：运行中用 pg_dump 备份数据库、拷贝密钥，停掉，
把备份恢复进一个新的库，带着密钥启动，原来的节点自己连回来。

    python3 tests/e2e/test_backup.py [场景名...]
"""

from __future__ import annotations

import json
import shutil
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lab as lablib  # noqa: E402
from harness import (  # noqa: E402
    Checks, Controller, Node, RestoredController, binary, controller_data, create_groups, dump_database, restore_database,
    start_controller, start_whoami, tail, vnet_ready,
)
from lab import Lab, wait_until  # noqa: E402


def socks(node: Node, url: str, timeout: float = 8):
    """从 `node` 所在的机器经它的本机 SOCKS5 入口访问 `url`。"""
    return node.host.run("curl", "-sS", "--max-time", str(timeout), "-x", "socks5h://127.0.0.1:1080", url, check=False, timeout=timeout + 5)


def reaches(node: Node, peer: Node, timeout: float = 30) -> bool:
    """反复尝试，直到 `node` 经覆盖网访问到 `peer` 上的服务（它回答 `peer` 的地址），或者超时。"""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if socks(node, f"http://{peer.virtual_ip}:8080/").stdout == peer.host.ip:
            return True
        time.sleep(0.5)
    return False


def blocked(node: Node, peer: Node, timeout: float = 20) -> bool:
    """反复尝试，直到 `node` 访问不到 `peer` 上的服务，或者超时。"""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if socks(node, f"http://{peer.virtual_ip}:8080/", timeout=4).returncode != 0:
            return True
        time.sleep(0.5)
    return False


def waited(condition, timeout: float, what: str) -> bool:
    try:
        wait_until(condition, timeout=timeout, interval=0.5, what=what)
    except TimeoutError:
        return False
    return True


def backup_and_restore(lab: Lab, work: Path, t: Checks) -> None:
    """两个节点在线时备份；之后加入第三个节点、建一个分组；停掉 controller，在备份上以同一个地址启动。"""
    controller = Controller(lab.host("ctl"), work)
    controller.ctl("network", "create", "lab", "--cidr", "10.66.0.0/16")
    create_groups(controller, "laptop")
    a, b, c = Node(lab.host("a"), work), Node(lab.host("b"), work), Node(lab.host("c"), work)
    a.join(controller, "laptop")
    b.join(controller)
    for node in (a, b):
        start_whoami(node.host, 8080)
    wait_until(lambda: all(controller.node(node)["online"] for node in (a, b)), what="a 和 b 上线")
    t.check("备份之前 a 和 b 互相访问得到", reaches(a, b) and reaches(b, a))

    # 备份是两样东西：数据库的一份转储，和数据目录里的密钥。
    backup = work / "backup"
    backup.mkdir()
    done = dump_database(controller.database, backup / "controller.dump")
    t.check("controller 运行中 pg_dump 成功", done.returncode == 0, done.stderr.strip())
    t.check("转储只有属主可读", (backup / "controller.dump").stat().st_mode & 0o777 == 0o600)
    shutil.copy2(controller_data(controller) / "controller.key", backup / "controller.key")
    t.check("密钥只有属主可读，拷贝出来的也是", (backup / "controller.key").stat().st_mode & 0o777 == 0o600)

    # 备份之后的改动。
    create_groups(controller, "later")
    c.join(controller)
    wait_until(lambda: controller.node(c)["online"], what="c 上线")

    # 恢复：转储进一个新的空库，密钥放进一个新的数据目录。
    controller.host.stop(controller.proc)
    data = work / "restored"
    data.mkdir()
    shutil.copy2(backup / "controller.key", data / "controller.key")
    restored = RestoredController(controller.host, work, data, controller.token, restore_database(backup / "controller.dump"))
    t.check("备份时的管理令牌照常能用", restored.ctl("status", check=False).returncode == 0)
    t.check("a 和 b 自己连回了恢复的 controller",
            waited(lambda: all(restored.node(node)["online"] for node in (a, b)), 60, "a 和 b 重新上线"))
    t.check("a 和 b 一直在运行，没有重启", a.proc.poll() is None and b.proc.poll() is None
            and a.read_log().count("节点启动") == 1 and b.read_log().count("节点启动") == 1)
    t.check("恢复之后 a 和 b 互相访问得到", reaches(a, b) and reaches(b, a))
    for rule in restored.ctl("rule", "list"):
        restored.ctl("rule", "delete", str(rule["id"]))
    t.check("恢复的 controller 删掉 All <-> All 之后，a 访问不到 b：配置由它下发", blocked(a, b))

    names = sorted(node["name"] for node in restored.ctl("node", "list"))
    t.check("备份之后加入的 c 不在节点列表里", names == ["a", "b"], str(names))
    groups = [group["name"] for group in restored.ctl("group", "list")]
    t.check("备份之后建的分组不在，之前的在", "later" not in groups and "laptop" in groups, str(groups))
    refused = waited(lambda: "被 controller 拒绝" in c.read_log() and c.i3t("status").returncode == 3, 90, "c 被拒绝")
    status = c.i3t("status")
    t.check("c 被当成不认识的节点拒绝，不再重连；节点程序留着，状态说明要重新加入",
            refused and c.proc.poll() is None and status.returncode == 3 and "i3t join" in status.stdout,
            tail(c.read_log(), 5) + status.stdout + status.stderr)
    t.check("controller 的日志里有拒绝的原因", "这把公钥没有注册" in restored.log.read_text(errors="replace"))
    if t.failures:
        print(tail(a.read_log()), tail(c.read_log()), tail(restored.log.read_text(errors="replace")), sep="\n  ---\n")


def backup_revoked_exit(lab: Lab, work: Path, t: Checks) -> None:
    """恢复一份仍授权公司出口的备份。两端接受普通组网和 ACL 的变更。

    节点重连时报它确认过的那一版出口授权，controller 认出自己的数据库比节点旧：出口授权整个停发，
    直到管理员核对并确认。期间客户端保留直出保护。"""
    controller = Controller(lab.host("ctl"), work)
    controller.ctl("network", "create", "lab", "--cidr", "10.66.0.0/16")
    create_groups(controller, "travel", "staff", "servers")
    a = Node(lab.host("traveler"), work)
    b = Node(lab.host("office"), work, declare=("exit",))
    web = lab.host("saas")
    start_whoami(web)
    start_whoami(b.host, 8080)
    b.host.run("sysctl", "-qw", "net.ipv4.ip_forward=1")
    b.join(controller, "servers")
    a.join(controller, "travel", "staff")
    if not t.check("两端虚拟网卡就绪", all(vnet_ready(n) == "installed" for n in (a, b))):
        return

    def seen() -> str:
        return a.host.run("curl", "-sS", "--max-time", "1", f"http://{web.ip}/", check=False).stdout

    def cached(node: Node) -> dict:
        return json.loads((node.state / "netmap.json").read_text())

    def synced(ctl: Controller) -> bool:
        for node in (a, b):
            row = ctl.node(node)
            if not row["online"] or not (row["acked_version"] == row["netmap_version"] == cached(node)["version"]):
                return False
        return True

    def granted() -> bool:
        return (b.id in cached(a).get("internet", {}).get("gateways", [])
                and a.id in cached(b).get("internet", {}).get("clients", []))

    def revoked() -> bool:
        client = cached(a).get("internet", {})
        return (b.id not in client.get("gateways", []) and not client.get("policies")
                and a.id not in cached(b).get("internet", {}).get("clients", []))

    def check_protection(when: str) -> None:
        status = a.i3t("status", check=True).stdout
        t.check(f"{when}两端都没有旧授权，客户端仍保留直出保护",
                revoked() and "revoked" in status and "protected" in status and (a.state / "internet.active").exists(),
                status[:900])
        t.check(f"{when}公司出口和本地直出都走不通", not seen())

    t.check("选择网关之前可以直出", seen() == a.host.ip)
    controller.ctl("exit", "enable", str(b.id), "--internet-group", "travel", "--internet-interface", "up0")
    wait_until(lambda: a.i3t("set", "exit-node", str(b.id)).returncode == 0, timeout=25, what="收到公司出口授权")
    wait_until(lambda: synced(controller) and seen() == b.host.ip, timeout=30, what="双方确认授权，流量经过公司出口")
    t.check("备份前两端都缓存了授权", granted())
    backup = work / "backup"
    backup.mkdir()
    done = dump_database(controller.database, backup / "controller.dump")
    if not t.check("备份有公司出口授权的数据库", done.returncode == 0, done.stderr.strip()):
        return
    shutil.copy2(controller_data(controller) / "controller.key", backup / "controller.key")

    controller.ctl("group", "delete", "travel")
    wait_until(lambda: synced(controller) and revoked(), timeout=30, what="两端确认撤权")
    check_protection("撤权后")
    # 预留几个普通版本，确保恢复时即使上线报告带来新版本，首次下发的配置仍比本机的旧。
    for index in range(8):
        controller.ctl("node", "rename", str(b.id), f"prior-{index}")
    wait_until(lambda: synced(controller), timeout=30, what="两端确认备份之后的普通配置")
    prior = {n.id: cached(n)["version"] for n in (a, b)}
    controller.host.stop(controller.proc)
    data = work / "restored"
    data.mkdir()
    shutil.copy2(backup / "controller.key", data / "controller.key")
    restored = RestoredController(controller.host, work, data, controller.token, restore_database(backup / "controller.dump"))
    groups = restored.node(b)["exit"]["internet_groups"]
    t.check("旧备份确实仍允许客户端走该出口", any(g["id"] in groups for g in restored.node(a)["groups"]))
    restored.ctl("node", "rename", str(b.id), "restored-office")
    wait_until(lambda: synced(restored) and cached(b)["me"]["name"] == "restored-office",
               timeout=60, what="两端重新上线并确认较低版本的普通配置")
    t.check("两端应用了较低版本，客户端看到网关新名字，普通组网可用",
            all(cached(n)["version"] < prior[n.id] for n in (a, b))
            and any(p["id"] == b.id and p["name"] == "restored-office" for p in cached(a)["peers"]) and reaches(a, b))
    check_protection("恢复旧备份后")

    def hold() -> dict | None:
        return restored.ctl("network", "show").get("exit_hold")

    t.check("controller 认出数据库比节点旧，出口授权停发，记下是哪个节点报的", (hold() or {}).get("node") in (a.id, b.id), str(hold()))

    def permits_peer() -> bool:
        return any(p["id"] == b.id and p["outbound"] for p in cached(a)["peers"])

    for rule in restored.ctl("rule", "list"):
        restored.ctl("rule", "delete", str(rule["id"]))
    wait_until(lambda: synced(restored) and not permits_peer(), timeout=30, what="两端确认删除普通 ACL")
    t.check("恢复后删除 ACL 能阻止普通互访", blocked(a, b))
    restored.ctl("rule", "add", "staff", "servers")
    wait_until(lambda: synced(restored) and permits_peer(), timeout=30, what="两端确认新的普通 ACL")
    t.check("恢复后新建 ACL 能恢复普通互访", reaches(a, b))

    # 只改普通配置。即使越过两端各自记录的最高版本，备份里的授权也不下发。
    for index in range(16):
        if all(restored.node(n)["netmap_version"] > prior[n.id] for n in (a, b)):
            break
        restored.ctl("node", "rename", str(b.id), f"new-{index}")
    wait_until(lambda: synced(restored) and all(cached(n)["version"] > prior[n.id] for n in (a, b)),
               timeout=30, what="两端普通配置版本超过恢复前的版本")
    check_protection("普通版本追上并超过原版本后")

    restored.host.stop(restored.proc)
    a.stop()
    b.stop()
    for node in (b, a):
        node.log.write_text("")
        node.start()
    wait_until(lambda: all(n.i3t("status").returncode == 0 for n in (a, b)), timeout=20, what="两端离线启动完成")
    t.check("两端离线重启仍能按新 ACL 普通互访", reaches(a, b))
    check_protection("两端离线重启后")
    restored.proc = start_controller(restored.host, data, restored.database, restored.address, restored.out, restored.log)
    wait_until(lambda: synced(restored), timeout=60, what="两端重连并确认配置")
    check_protection("重连恢复的 controller 后")
    # 网关的能力变化、管理员改出口的配置都不算确认：停发期间改什么都不下发授权。
    for value in ("off", "on"):
        b.i3t("set", "network", value, check=True)
        wait_until(lambda: synced(restored) and bool(restored.node(b)["declared"].get("internet_managed")) == (value == "on"),
                   timeout=30, what=f"网关上报 network {value}")
    check_protection("网关关闭再开启虚拟网卡后")
    restored.ctl("exit", "enable", str(b.id), "--internet-group", "travel", "--internet-interface", "up0", "--internet-dns", web.ip)
    wait_until(lambda: synced(restored) and restored.node(b)["exit"].get("internet_dns") == web.ip, timeout=30, what="网关 DNS 更新")
    check_protection("管理员只修改网关 DNS 后")
    t.check("停发期间节点收到的是普通的撤权，不报版本冲突", all("exit-error" not in n.i3t("status").stdout for n in (a, b)))
    listing = restored.host.run(binary("i3tctl"), "--token", restored.token, "exit", "list", check=False).stdout
    t.check("命令行列出口时说明授权已暂停、怎样恢复", "i3tctl exit confirm" in listing, listing[:400])
    t.check("停发一直保持到管理员确认", (hold() or {}).get("node") in (a.id, b.id), str(hold()))
    # 管理员核对了出口的配置（备份里 travel 分组还在，决定保留），确认之后照现在的配置重新下发。
    confirmed = restored.ctl("exit", "confirm")
    t.check("确认之后不再停发", confirmed.get("exit_hold") is None and hold() is None, str(confirmed.get("exit_hold")))
    t.check("管理员确认后，两端收到授权并经原网关恢复",
            waited(lambda: synced(restored) and granted() and seen() == b.host.ip, 30, "确认后授权生效"))
    actions = [entry["action"] for entry in restored.ctl("log", "--action", "network.exit")]
    t.check("停发和确认都在操作记录里", "network.exit.hold" in actions and "network.exit.confirm" in actions, str(actions[:12]))
    a.i3t("set", "exit-node", "off", check=True)
    t.check("明确关闭公司模式后可以直出", waited(lambda: seen() == a.host.ip, 10, "恢复直出"))


SCENARIOS = {
    "backup_and_restore": backup_and_restore,
    "backup_revoked_exit": backup_revoked_exit,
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
