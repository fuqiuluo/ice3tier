# ice3tier Android 预览版

面向 Android 8.0 及以上的 ARM64 手机（`arm64-v8a`）。[React Native 页面](../src)通过 Kotlin TurboModule 接入现有 Rust 节点。预览 APK 内置 Hermes 和 JS 包，手机上无需运行开发服务器。

## 试用

1. 在「浏览器登录」里填写控制器对外提供的 HTTPS 入网地址，核对短码和公钥指纹。浏览器批准后，Rust 会自动提交注册，无需先切回应用。也可以选「注册令牌」，粘贴为这台设备生成的完整注册令牌。请勿使用管理令牌。
2. 打开网络名称右侧的开关，允许 Android 创建 VPN。Android 13 及以上首次连接还会询问是否显示状态通知。拒绝后仍可在应用内连接和断开。
3. 点击设备可复制 IP 或测试连接。「中继」标识 Core 选择的路径。详情中的预估延迟可能使用对端上次上报的数据，点击「测试连接」才能看到这次探测的结果。关闭详情页或断开 VPN 会取消正在进行的探测。
4. 用手机上的浏览器打开另一台设备在虚拟 IP 上提供的 HTTP 服务，验证实际应用流量。断开后保留入网信息和上次同步的列表。

右上角可查看路由和流量。断开后可以选择「离开网络」清除本地入网记录。此操作保留设备密钥，控制器上的节点需由管理员另行移除。

如果组网网段和当前 Wi-Fi、蜂窝或有线网络重叠，应用会阻止连接。运行期间出现重叠时会停止 VPN 并在首页提示。切换到不冲突的网络后可手动重新连接。

## 构建

在 macOS 或 Linux 上准备 Node.js 22.14+、npm、JDK 17、Android SDK Platform 36、NDK 29.0.14206865、CMake 3.22.1、Rust 工具链、`curl` 和 `shasum`。设置 `ANDROID_HOME` 指向 SDK。从仓库根目录运行以下命令。

```sh
rustup target add aarch64-linux-android
cd mobile
npm ci
npm run typecheck
npm test
cd android
./gradlew :app:assemblePreview :app:testPreviewUnitTest :app:lintPreview
adb install -r app/build/outputs/apk/preview/app-preview.apk
```

Gradle 在构建前调用 `build-core.sh` 编译 Rust 动态库并校验配套的系统证书验证组件。预览包使用本机 Android 调试证书签名，供内部试用。保留同一签名可覆盖安装。

## CI 试用包

提交到 `main` 或创建、更新 PR 时，GitHub Actions 的 `CI` 工作流会运行 `Android (arm64-v8a)`。任务会检查 TypeScript 和 Android 目标的 Rust 代码，执行单元测试和 Android Lint，构建 APK 并检查签名、16 KB 对齐、Rust 动态库、Hermes 和 JS 包。

打开对应的 Actions 运行记录，在 Artifacts 下载 `ice3tier-<版本>-preview-arm64-v8a`，解压后可获得 APK。保留期为 14 天。CI 使用运行器的临时调试证书，不同批次和本地构建的签名可能不同。已有重要入网记录的手机请继续使用同一证书签名的包，卸载应用会丢失本机身份。

本地可在 `mobile/android` 下运行 `bash build-core.sh --clippy`，然后执行上面的 Gradle 命令。

## 实现范围

- `mobile/core` 通过 JNI 调用 `i3t-login`、`i3t-agent` 和节点状态接口。`TunnelService` 创建 Android VPN 网卡，Rust 复制文件描述符并交给 `i3t-vnet`。断开时先停止节点释放网卡，再停止前台服务。
- 浏览器授权期间由 `EnrollmentJob` 协助后台运行。轮询密钥与注册令牌仅存于内存。提交前若应用进程被强行结束，需重新发起登录。已提交但未收到回执时，可用「重新核实」恢复。
- 仅路由当前组网的 IPv4 网段。应用自身的控制连接和传输套接字走底层网络。暂未接入网关、全局代理、DNS、开机自动连接或始终开启的 VPN。
- 入网状态和节点密钥保存在应用私有的 `noBackupFilesDir`，尚未接入 Android Keystore。清除应用数据或卸载会删除本机身份。
