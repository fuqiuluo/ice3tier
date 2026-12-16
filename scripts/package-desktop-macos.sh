#!/bin/sh
# 把编好的桌面程序和 i3t 打成 ice3tier.app，不编译：发布流程（.github/workflows/release.yml）用它打包 dist 档位编出来的程序，
# 平时用 scripts/build-desktop-macos.sh，它先编再调这里。
#
#   scripts/package-desktop-macos.sh <桌面程序> <i3t> [输出目录]      输出目录默认是仓库里的 target/desktop
#
# i3t 随 App 附带，是安装服务时的种子（见 core-service.md 第 7.2 节）。两个程序要是同一个架构，App 不分架构。
# 签的是 ad-hoc 签名（codesign -s -），没有 Developer ID 签名和公证：从浏览器下载的要先
# `xattr -dr com.apple.quarantine ice3tier.app` 才打得开。
set -eu

if [ $# -lt 2 ] || [ $# -gt 3 ]; then
    echo "用法：$0 <桌面程序> <i3t> [输出目录]" >&2
    exit 2
fi
# 三个路径都相对于调用时的目录，下面要换到仓库的根目录去取许可证和图标，先写成绝对路径。
absolute() {
    case $1 in
    /*) printf '%s' "$1" ;;
    *) printf '%s/%s' "$PWD" "$1" ;;
    esac
}
desktop=$(absolute "$1")
seed=$(absolute "$2")
out=$(absolute "${3:-$(dirname "$0")/../target/desktop}")
for program in "$desktop" "$seed"; do
    if [ ! -f "$program" ]; then
        echo "找不到 $program" >&2
        exit 1
    fi
done

cd "$(dirname "$0")/.."
version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)

app="$out/ice3tier.app"
rm -rf "${app:?}"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$desktop" "$app/Contents/MacOS/ice3tier"
# 种子和桌面程序在同一个目录里：桌面程序按这个位置找它。
cp "$seed" "$app/Contents/MacOS/i3t"
# 许可证跟着程序走：ice3tier 自己的，和图标里的冰块（Noto Emoji，Apache-2.0 要求随分发附上许可证）。
cp LICENSE-MIT LICENSE-APACHE desktop/assets/LICENSE-noto-emoji "$app/Contents/Resources/"

# 应用图标（Finder、启动台、登录项里的那个）：desktop/assets/app-icon.svg 用系统自带的 sips 画成 .icns 要的各种大小，
# iconutil 合起来。sips 按每种大小重新画矢量图，不是放大一张小图。
iconset="$out/ice3tier.iconset"
rm -rf "${iconset:?}"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" -s format png desktop/assets/app-icon.svg --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -z $((size * 2)) $((size * 2)) -s format png desktop/assets/app-icon.svg --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns -o "$app/Contents/Resources/ice3tier.icns" "$iconset"
rm -rf "${iconset:?}"

# LSUIElement：菜单栏程序，启动时不在 Dock 里出现。
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>ice3tier</string>
  <key>CFBundleIconFile</key><string>ice3tier</string>
  <key>CFBundleIdentifier</key><string>com.github.fuqiuluo.ice3tier.desktop</string>
  <key>CFBundleName</key><string>ice3tier</string>
  <key>CFBundleDisplayName</key><string>ice3tier</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF

codesign --force --deep -s - "$app"
echo "$app"
