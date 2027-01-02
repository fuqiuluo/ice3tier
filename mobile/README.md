# ice3tier 移动端

Android 可按[预览包说明](android/README.md)构建、安装和测试。开发时在本目录运行 `npm ci` 和 `npm start`，另开终端运行 `npm run android`。开发包与预览包共用 Android 应用 ID 和本机调试签名。

- `src/` 包含共用的入网、网络和设备页面，支持中英文与系统深浅色。UI 订阅原生状态，返回前台时重新读取一次，登录过程中可在前台查询授权进度。
- [NativeIce3tier.ts](specs/NativeIce3tier.ts) 定义 TurboModule 命令、状态事件和错误信息。注册令牌仅用于提交，页面不持久化。节点密钥、授权轮询和数据包处理留在原生层。
- Android 的 `IceModule` 连接 React Native 与 `Core`。现有 `core/` crate 提供 Android JNI 接口，复用工作区节点实现。VPN 生命周期由 `TunnelService` 管理，退出页面不会断开隧道。

## iOS 接入点

`ios/Ice3tier.xcodeproj`、Podfile 和 Swift 入口已使用同一 React Native 组件。安装 Xcode、CocoaPods 和 JS 依赖后，在 `ios` 目录运行 `pod install`，再从本目录运行 `npm run ios`。尚未注册原生模块时只提示当前构建未提供 VPN 支持。

接入时按 Codegen 生成的 `NativeIce3tierSpec` 实现名为 `Ice3tier` 的模块。主应用负责入网和网络配置，通过 `NETunnelProviderManager` 控制 Packet Tunnel 扩展。扩展应独立运行节点，通过 `NEPacketTunnelProvider.packetFlow` 收发包。需增加 Rust 的 iOS 绑定和包读写适配，配置 Network Extensions 权限、App Group 与密钥共享。Android 当前依赖的 JNI 和 VPN 文件描述符只适用于 Android。
