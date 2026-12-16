#!/bin/sh
# 在 macOS 上编出桌面程序，打成 ice3tier.app：桌面程序，加上随它附带的 i3t（安装服务时的种子，见 core-service.md 第 7.2 节）。
# 打包本身在 scripts/package-desktop-macos.sh 里（签名、图标、Info.plist），发布流程直接用那个。
#
#   scripts/build-desktop-macos.sh [输出目录]      默认 target/desktop，相对于仓库的根目录
#
# 别的系统上没有要打的包：`cargo build --release -p i3t -p i3t-desktop`，把 i3t 和 i3t-desktop 放在同一个目录里，
# 再放上许可证（LICENSE-MIT、LICENSE-APACHE，图标里冰块的 desktop/assets/LICENSE-noto-emoji）。Windows 上还要发布包里的
# wintun.dll 和 wintun-LICENSE.txt：桌面程序安装服务之前会看 wintun.dll 在不在。发布的 i3t-desktop-windows-*.zip 就是这样放的。
set -eu

cd "$(dirname "$0")/.."
out=${1:-target/desktop}

# 编出来的程序在哪里问 cargo 自己：设了 CARGO_TARGET_DIR、CARGO_BUILD_TARGET（或者 cargo 配置里的 build.target-dir、
# build.target）时都不在 target/release。cargo 每编好（或者不用重编）一个目标说一行 JSON，程序的那一行里有 executable。
messages=$(cargo build --release -p i3t -p i3t-desktop --message-format=json-render-diagnostics)
# 一个程序一行；配置了几个 build.target 时同一个程序有几行，那样不知道该打哪一个，停下（旧的包还没删）。
built() {
    found=$(printf '%s\n' "$messages" | grep '"reason":"compiler-artifact"' | grep '"executable":"' | while IFS= read -r line; do
        if [ "$(printf '%s' "$line" | plutil -extract target.name raw -o - -)" = "$1" ]; then
            printf '%s\n' "$(printf '%s' "$line" | plutil -extract executable raw -o - -)"
        fi
    done)
    case $(printf '%s' "$found" | grep -c '') in
    0)
        echo "cargo 没有说 $1 编到了哪里" >&2
        exit 1
        ;;
    1) ;;
    *)
        printf '编出了不止一个 %s，一次只打一个目标的包（用 CARGO_BUILD_TARGET 选一个）：\n%s\n' "$1" "$found" >&2
        exit 1
        ;;
    esac
    printf '%s' "$found"
}
desktop=$(built i3t-desktop)
seed=$(built i3t)

exec scripts/package-desktop-macos.sh "$desktop" "$seed" "$out"
