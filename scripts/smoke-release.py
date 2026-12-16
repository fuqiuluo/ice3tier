#!/usr/bin/env python3
"""验证编译好的发布程序：版本号、内嵌 WebUI、Linux glibc 兼容上限、Windows zip 结构，以及桌面程序的包。

跨平台（Linux / macOS / Windows），只用 Python 标准库。

用法示例：
  python3 scripts/smoke-release.py --bin-dir target/release --check-webui
  python3 scripts/smoke-release.py --bin-dir target/dist/x86_64-unknown-linux-gnu/dist --version 0.1.34 --check-webui --check-glibc 2.28
  python3 scripts/smoke-release.py --bin-dir target/dist/aarch64-unknown-linux-gnu/dist --no-run --check-glibc 2.28
  python  scripts/smoke-release.py --bin-dir target/x86_64-pc-windows-msvc/dist --version 0.1.34 --check-webui --check-zip dist/i3t-windows-x86_64.zip
  python3 scripts/smoke-release.py --bin-dir target/aarch64-apple-darwin/dist --no-run --version 0.1.34 --check-desktop-zip dist/i3t-desktop-macos-aarch64.zip
"""

from __future__ import annotations

import argparse
import hashlib
import os
import plistlib
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

PROGRAMS = ("i3t", "i3t-controller", "i3tctl")
NOT_INCLUDED_MARKER = "没有带 WebUI"


def find_program(bin_dir: Path, name: str) -> Path:
    for suffix in ("", ".exe"):
        candidate = bin_dir / f"{name}{suffix}"
        if candidate.is_file():
            return candidate
    raise FileNotFoundError(f"在 {bin_dir} 下找不到 {name}")


def parse_version_tuple(text: str) -> tuple[int, ...]:
    return tuple(int(part) for part in text.split("."))


def check_files_exist(bin_dir: Path) -> dict[str, Path]:
    found: dict[str, Path] = {}
    for name in PROGRAMS:
        path = find_program(bin_dir, name)
        size = path.stat().st_size
        if size == 0:
            raise RuntimeError(f"{path} 是空文件")
        found[name] = path
        print(f"OK  file {path.name} ({size} bytes)")
    return found


def check_versions(programs: dict[str, Path], expected: str | None) -> None:
    for name, path in programs.items():
        proc = subprocess.run([str(path), "--version"], check=True, capture_output=True, text=True, timeout=15)
        output = proc.stdout.strip()
        if not output:
            raise RuntimeError(f"{name} --version 没有输出")
        reported = output.split()[-1]
        if expected and reported != expected:
            raise RuntimeError(f"{name} --version 报的是 {reported!r}，期望 {expected!r}（完整输出：{output!r}）")
        print(f"OK  {name} --version -> {output}")


def free_loopback_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def fetch(opener: urllib.request.OpenerDirector, url: str, timeout: float = 5.0) -> tuple[int, str, bytes]:
    with opener.open(url, timeout=timeout) as resp:
        return resp.status, resp.headers.get("Content-Type", ""), resp.read()


def test_database() -> str:
    """controller 启动要连的数据库：测试用的 PostgreSQL（`scripts/test-postgres.sh start` 打印的那两个变量之一）。

    这里只看 WebUI，库里已经有没有表都一样，所以直接用服务器上现成的那个库。
    """
    url = os.environ.get("I3T_TEST_DATABASE_TCP_URL") or os.environ.get("I3T_TEST_DATABASE_URL")
    if not url:
        raise RuntimeError("--check-webui 要启动 i3t-controller，它要一个 PostgreSQL：先执行 scripts/test-postgres.sh start，"
                           "把它打印的 I3T_TEST_DATABASE_URL 放进环境变量")
    return url


def check_embedded_webui(controller_bin: Path) -> None:
    node_port = free_loopback_port()
    admin_port = free_loopback_port()
    database = test_database()
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    with tempfile.TemporaryDirectory(prefix="i3t-smoke-ctl-") as tmp:
        data_dir = Path(tmp) / "data"
        cmd = [
            str(controller_bin),
            "--data-dir", str(data_dir),
            "--public-addr", f"127.0.0.1:{node_port}",
            "--listen", f"127.0.0.1:{node_port}",
            "--admin-listen", f"127.0.0.1:{admin_port}",
        ]
        # 连接串走环境变量，不出现在进程列表里。
        proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                env={**os.environ, "I3T_DATABASE_URL": database})
        try:
            base = f"http://127.0.0.1:{admin_port}"
            deadline = time.monotonic() + 30.0
            html = ""
            while True:
                if proc.poll() is not None:
                    out, err = proc.communicate(timeout=5)
                    raise RuntimeError(f"i3t-controller 提前退出（{proc.returncode}）：\nstdout:\n{out}\nstderr:\n{err}")
                try:
                    status, _ctype, body = fetch(opener, f"{base}/")
                    if status == 200:
                        html = body.decode("utf-8", errors="replace")
                        break
                except (urllib.error.URLError, OSError):
                    pass
                if time.monotonic() >= deadline:
                    raise TimeoutError("等了 30 秒，i3t-controller 仍未在管理端口应答")
                time.sleep(0.25)

            if NOT_INCLUDED_MARKER in html:
                raise RuntimeError("i3t-controller 返回的是“未包含 WebUI”占位页，web/dist 没有成功打进二进制")
            if '<div id="root">' not in html:
                raise RuntimeError(f"i3t-controller 返回的首页缺少 <div id=\"root\">：{html[:400]!r}")

            match = re.search(r"""(?:src|href)=["'](/assets/[^"']+\.js)["']""", html)
            if not match:
                raise RuntimeError(f"首页里找不到构建出的 /assets/*.js 引用：{html[:600]!r}")
            asset_path = match.group(1)
            asset_status, asset_ctype, asset_body = fetch(opener, f"{base}{asset_path}")
            if asset_status != 200 or not asset_body or "javascript" not in asset_ctype.lower():
                raise RuntimeError(
                    f"内嵌静态资源 {asset_path} 异常：status={asset_status}, content-type={asset_ctype!r}, len={len(asset_body)}"
                )

            spa_status, _spa_ctype, spa_body = fetch(opener, f"{base}/nodes")
            spa_html = spa_body.decode("utf-8", errors="replace")
            if spa_status != 200 or '<div id="root">' not in spa_html:
                raise RuntimeError(f"SPA 回退路由 /nodes 异常：status={spa_status}")

            print(f"OK  embedded WebUI served on {base}/ (asset {asset_path}, {len(asset_body)} bytes)")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=5)


def check_glibc(programs: dict[str, Path], max_version: str) -> None:
    ceiling = parse_version_tuple(max_version)
    env = {**os.environ, "LC_ALL": "C"}
    for name, path in programs.items():
        proc = subprocess.run(["readelf", "-V", str(path)], check=True, capture_output=True, text=True, env=env)
        versions = {parse_version_tuple(m.group(1)) for m in re.finditer(r"GLIBC_(\d+(?:\.\d+)+)", proc.stdout)}
        if not versions:
            raise RuntimeError(f"readelf -V 未在 {path} 中找到任何 GLIBC_* 符号版本")
        highest = max(versions)
        highest_str = ".".join(str(x) for x in highest)
        if highest > ceiling:
            too_new = sorted(".".join(str(x) for x in v) for v in versions if v > ceiling)
            raise RuntimeError(f"{name} 依赖高于 GLIBC_{max_version} 的符号版本：{', '.join(too_new)}")
        print(f"OK  {name} max GLIBC_{highest_str} <= GLIBC_{max_version}")


def check_windows_zip(zip_path: Path) -> None:
    if not zip_path.is_file():
        raise FileNotFoundError(f"找不到 Windows 压缩包：{zip_path}")
    required = ("i3t.exe", "wintun.dll", "wintun-LICENSE.txt")
    with zipfile.ZipFile(zip_path, "r") as archive:
        entries = {info.filename: info.file_size for info in archive.infolist()}
    missing = [name for name in required if entries.get(name, 0) <= 0]
    if missing:
        raise RuntimeError(f"{zip_path} 缺少或包含空文件：{missing}（现有：{sorted(entries)}）")
    print(f"OK  zip {zip_path.name}: " + ", ".join(f"{name} ({entries[name]} B)" for name in required))


# 桌面程序的包里该有的文件（i3t-desktop-<平台>.zip，release.yml 打的）：桌面程序、和它放在一起的种子 i3t、许可证。
DESKTOP_LICENSES = ("LICENSE-MIT", "LICENSE-APACHE", "LICENSE-noto-emoji")
DESKTOP_LAYOUT = {
    "macos": {
        "desktop": "ice3tier.app/Contents/MacOS/ice3tier",
        "seed": "ice3tier.app/Contents/MacOS/i3t",
        "others": ["ice3tier.app/Contents/Info.plist", "ice3tier.app/Contents/Resources/ice3tier.icns",
                   "ice3tier.app/Contents/_CodeSignature/CodeResources"]
                  + [f"ice3tier.app/Contents/Resources/{name}" for name in DESKTOP_LICENSES],
    },
    "windows": {
        "desktop": "ice3tier.exe",
        "seed": "i3t.exe",
        # 桌面程序安装服务之前看种子旁边有没有 wintun.dll，没有就不装。
        "others": ["wintun.dll", "wintun-LICENSE.txt", *DESKTOP_LICENSES],
    },
}
# 程序头里的 CPU 类型：Mach-O 的 cputype，PE 的 Machine。
MACHO_CPU = {"aarch64": 0x0100000C, "x86_64": 0x01000007}
PE_MACHINE = {"aarch64": 0xAA64, "x86_64": 0x8664}
PE_SUBSYSTEM_WINDOWS_GUI = 2


def check_binary_header(name: str, data: bytes, os_name: str, arch: str, gui: bool = False) -> None:
    """程序是不是这个平台、这个架构的：交叉编译时拿错目标的程序，在编译它的机器上看不出来。"""
    if os_name == "macos":
        if data[:4] != b"\xcf\xfa\xed\xfe":
            raise RuntimeError(f"{name} 不是 64 位的 Mach-O 程序（开头是 {data[:4].hex()}）")
        (cpu,) = struct.unpack_from("<i", data, 4)
        if cpu != MACHO_CPU[arch]:
            raise RuntimeError(f"{name} 的 CPU 类型是 {cpu:#x}，{arch} 应该是 {MACHO_CPU[arch]:#x}")
    else:
        if data[:2] != b"MZ":
            raise RuntimeError(f"{name} 不是 Windows 程序")
        (pe,) = struct.unpack_from("<I", data, 0x3C)
        if data[pe:pe + 4] != b"PE\0\0":
            raise RuntimeError(f"{name} 没有 PE 头")
        (machine,) = struct.unpack_from("<H", data, pe + 4)
        if machine != PE_MACHINE[arch]:
            raise RuntimeError(f"{name} 的 Machine 是 {machine:#x}，{arch} 应该是 {PE_MACHINE[arch]:#x}")
        # 可选头从 COFF 头（20 字节）之后开始，Subsystem 在它的第 68 字节（PE32 和 PE32+ 一样）。
        (subsystem,) = struct.unpack_from("<H", data, pe + 24 + 68)
        if gui and subsystem != PE_SUBSYSTEM_WINDOWS_GUI:
            raise RuntimeError(f"{name} 的 Subsystem 是 {subsystem}，不是图形程序（2）：打开时会多一个控制台窗口")
    print(f"OK  {name}: {os_name}-{arch}" + (" GUI" if gui else ""))


def macho_uuid(name: str, data: bytes) -> bytes:
    """64 位 Mach-O 程序的 LC_UUID：链接器按内容算的，codesign 改签名时不动它。"""
    ncmds, _sizeofcmds = struct.unpack_from("<II", data, 16)
    offset = 32
    for _ in range(ncmds):
        cmd, size = struct.unpack_from("<II", data, offset)
        if cmd == 0x1B:
            return data[offset + 8:offset + 24]
        offset += size
    raise RuntimeError(f"{name} 里没有 LC_UUID")


def check_desktop_zip(zip_path: Path, programs: dict[str, Path], expected_version: str | None) -> None:
    match = re.fullmatch(r"i3t-desktop-(macos|windows)-(aarch64|x86_64)\.zip", zip_path.name)
    if not match:
        raise RuntimeError(f"桌面程序的包名应该是 i3t-desktop-<macos|windows>-<aarch64|x86_64>.zip：{zip_path.name}")
    os_name, arch = match.groups()
    layout = DESKTOP_LAYOUT[os_name]
    with zipfile.ZipFile(zip_path, "r") as archive:
        infos = {info.filename: info for info in archive.infolist()}
        missing = [name for name in [layout["desktop"], layout["seed"], *layout["others"]]
                   if name not in infos or infos[name].file_size <= 0]
        if missing:
            raise RuntimeError(f"{zip_path} 缺少或包含空文件：{missing}（现有：{sorted(infos)}）")
        desktop = archive.read(layout["desktop"])
        seed = archive.read(layout["seed"])
        if os_name == "macos":
            # 解压之后要能直接运行：两个程序在 zip 里记着可执行位。
            for name in (layout["desktop"], layout["seed"]):
                if not (infos[name].external_attr >> 16) & 0o111:
                    raise RuntimeError(f"{zip_path} 里的 {name} 没有可执行位")
            plist = plistlib.loads(archive.read("ice3tier.app/Contents/Info.plist"))
            if expected_version and plist.get("CFBundleShortVersionString") != expected_version:
                raise RuntimeError(f"Info.plist 的版本是 {plist.get('CFBundleShortVersionString')!r}，期望 {expected_version!r}")
    check_binary_header(layout["desktop"], desktop, os_name, arch, gui=os_name == "windows")
    check_binary_header(layout["seed"], seed, os_name, arch)
    # 包里的种子就是单独发布的那个节点程序，不是另编的一份。Windows 上一个字节都不差。macOS 上签 App 时连它一起重签
    # （x86_64 的节点程序本来没有签名，不签过不了 App 的签名校验），签名不一样，链接器写进去的 UUID 还是同一个。
    released = programs["i3t"].read_bytes()
    if os_name == "macos":
        same = macho_uuid(layout["seed"], seed) == macho_uuid(str(programs["i3t"]), released)
        how = "same LC_UUID as"
    else:
        same = hashlib.sha256(seed).digest() == hashlib.sha256(released).digest()
        how = "identical to"
    if not same:
        raise RuntimeError(f"{zip_path} 里的 {layout['seed']} 和 {programs['i3t']} 不是同一个程序")
    print(f"OK  {layout['seed']} in the zip is {how} {programs['i3t'].name}")
    if os_name == "macos" and sys.platform == "darwin":
        check_macos_app(zip_path)
    print(f"OK  zip {zip_path.name}: {len(infos)} entries")


def check_macos_app(zip_path: Path) -> None:
    """用户解压出来的 App：签名完整（ad-hoc），只链接系统自带的库（编译机上 Homebrew 装的库用户那里没有）。"""
    with tempfile.TemporaryDirectory(prefix="i3t-smoke-desktop-") as tmp:
        # ditto 解压和 Finder 一样保留属性和可执行位。
        subprocess.run(["ditto", "-x", "-k", str(zip_path), tmp], check=True)
        app = Path(tmp) / "ice3tier.app"
        subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)
        print("OK  codesign --verify --deep --strict ice3tier.app")
        if shutil.which("otool"):
            for program in ("ice3tier", "i3t"):
                path = app / "Contents" / "MacOS" / program
                out = subprocess.run(["otool", "-L", str(path)], check=True, capture_output=True, text=True).stdout
                libraries = [line.split(" (", 1)[0].strip() for line in out.splitlines()[1:] if line.strip()]
                foreign = [lib for lib in libraries if not lib.startswith(("/System/Library/", "/usr/lib/"))]
                if foreign:
                    raise RuntimeError(f"{program} 链接了系统之外的库：{foreign}")
                print(f"OK  {program} links only system libraries ({len(libraries)})")


def main() -> int:
    parser = argparse.ArgumentParser(description="Smoke-test built ice3tier release binaries.")
    parser.add_argument("--bin-dir", required=True, type=Path, help="包含 i3t、i3t-controller、i3tctl 的目录")
    parser.add_argument("--version", default=None, help="期望的 --version 版本号")
    parser.add_argument("--check-webui", action="store_true", help="启动 i3t-controller 并验证内嵌 WebUI 可访问")
    parser.add_argument("--check-glibc", default=None, help="检查 Linux ELF 符号最高 GLIBC 版本不超过该值（如 2.28）")
    parser.add_argument("--check-zip", default=None, type=Path, help="校验 Windows 发布 zip 包含 i3t.exe/wintun.dll/许可")
    parser.add_argument("--check-desktop-zip", default=None, type=Path,
                        help="校验桌面程序的包 i3t-desktop-<平台>.zip：文件齐全、架构对、种子就是 --bin-dir 里的 i3t；macOS 上再验签名")
    parser.add_argument("--no-run", action="store_true", help="交叉编译产物无法在本机执行，跳过运行检查")
    args = parser.parse_args()

    programs = check_files_exist(args.bin_dir)
    if not args.no_run:
        check_versions(programs, args.version)
        if args.check_webui:
            check_embedded_webui(programs["i3t-controller"])
    if args.check_glibc:
        check_glibc(programs, args.check_glibc)
    if args.check_zip:
        check_windows_zip(args.check_zip)
    if args.check_desktop_zip:
        check_desktop_zip(args.check_desktop_zip, programs, args.version)
    return 0


if __name__ == "__main__":
    sys.exit(main())
