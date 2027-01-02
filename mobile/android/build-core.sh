#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
ndk=${ANDROID_NDK_HOME:-"$ANDROID_HOME/ndk/29.0.14206865"}
case "$(uname -s)" in
  Darwin) host=darwin-x86_64 ;;
  Linux) host=linux-x86_64 ;;
  *) echo "请在 macOS 或 Linux 上构建" >&2; exit 1 ;;
esac
bin="$ndk/toolchains/llvm/prebuilt/$host/bin"
export CC_aarch64_linux_android="$bin/aarch64-linux-android26-clang"
export AR_aarch64_linux_android="$bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
if [[ ${1:-} == --clippy ]]; then
  exec cargo clippy --locked --target aarch64-linux-android -p i3t-mobile -p i3t-agent -p i3t-vnet -- -D warnings
fi

out=mobile/android/app/build/native
mkdir -p "$out/jniLibs/arm64-v8a"
# Android 的系统证书校验需要与 Rust 依赖配套的 JVM 组件。
version=$(awk '/^name = "rustls-platform-verifier-android"$/{getline; print $3}' Cargo.lock | tr -d '"')
case "$version" in
  0.2.0) hash=aa021794230fbc2f0be355999e2cf67398dd563de066a2e17001ffbd0b69101b ;;
  *) echo "未配置 rustls-platform-verifier-android $version 的 AAR 校验值" >&2; exit 1 ;;
esac
cache=mobile/android/app/build/verifier-cache
mkdir -p "$cache"
aar="$cache/verifier-$version.aar"
check_verifier() {
  echo "$hash  $1" | shasum -a 256 -c - >/dev/null
}
if ! test -f "$aar" || ! check_verifier "$aar"; then
  base=https://raw.githubusercontent.com/rustls/rustls-platform-verifier/maven-archive/android-release-support/maven/org/rustls/rustls-platform-verifier
  curl -fLsS --retry 3 "$base/$version/rustls-platform-verifier-$version.aar" -o "$aar.tmp"
  check_verifier "$aar.tmp"
  mv "$aar.tmp" "$aar"
fi
cp "$aar" "$out/verifier.aar"
cargo build --locked --target aarch64-linux-android --release -p i3t-mobile
"$bin/llvm-strip" --strip-unneeded "$CARGO_TARGET_DIR/aarch64-linux-android/release/libi3t_mobile.so" -o "$out/jniLibs/arm64-v8a/libi3t_mobile.so"
