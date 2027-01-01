# 架构说明

[English](ARCHITECTURE.en.md)

轻码用 Rust 编写，界面用 [nsh](https://github.com/longbridge/nsh)。手机、网页和 Mac 共用同一套协议、加密和界面逻辑。

```text
手机、网页版、轻码会话
  界面(nsh) ── ch-client：连接、重连、会话和麦克风的状态
                   │  ch-channel：配对、Noise 加密、分帧
                   │  TCP(局域网、Tailscale)；网页版用 WebSocket
Mac 上的轻码       │
  ch-host：接收请求、推送变化
     ├── ch-cmux ── cmux 的本地接口、agent 的对话记录
     └── ch-macos ── 虚拟麦克风、发送按键
```

## 目录

| 目录 | 内容 |
| --- | --- |
| `crates/ch-proto` | 请求、应答和事件的类型，用 JSON 编码 |
| `crates/ch-channel` | 设备身份、配对、加密和几种承载 |
| `crates/ch-client` | 手机、网页版和轻码会话共用的连接管理和界面规则，不依赖 nsh |
| `crates/ch-host` | Mac 端的服务，也负责网页版和锁屏提醒 |
| `crates/ch-cmux` | cmux 接口、会话清单、待确认项、对话记录解析 |
| `crates/ch-audio` | 音频处理：电平、轻声增益、抖动缓冲 |
| `crates/ch-macos` | macOS 的原生能力：写虚拟麦克风、发键、监听快捷键、阻止休眠 |
| `crates/ch-relay` | 中继服务，应用里还没有启用 |
| `apps/mac` | 菜单栏应用“轻码” |
| `apps/mobile` | 手机应用，同一份代码也编成网页版 |
| `apps/desktop` | “轻码会话” |
| `deploy` | Mac 安装包的页面和脚本 |

`crates/` 是一个 Cargo 工作区，不依赖 nsh；三个应用各是独立的工作区。

## 连接

- 配对用的二维码里有 Mac 的身份公钥、地址和一次性令牌，5 分钟内有效。配对后双方按记下的公钥互相认证。
- 手机几乎同时尝试 Mac 的各个地址，先通的留下。断开后自动重连，回到前台或换了网络时立即重试。
- 协议可以增加字段，旧版本必须能忽略不认识的内容。改协议时要更新 `crates/ch-proto/tests` 里的固定样例。

## 会话

- 会话清单、终端画面、发送文字和按键都走 cmux 公开的本地接口，不使用 cmux 的源码。例外是 `terminal.paste`：它列在 cmux 的能力清单里，但没有文档，用来把一段文字整段提交。
- 关闭会话和改名调用 cmux 的命令行，因为只有命令行的写法有公开说明。cmux 不肯关工作区里的最后一个会话，确认只剩它以后改为关闭工作区。
- 手机和 Mac 的版本可能不同。旧版的 Mac 端不认识新的请求，也不会应答，所以手机先看快照里有没有相应的字段(`foldersSupported`、`manageSupported`)，没有就不提供这个功能。
- “对话”读取 Claude Code 和 Codex 自己的记录文件，“终端”显示 cmux 里的画面。记录文件的格式不是公开约定，agent 更新后可能要跟着改。
- 多个 Codex 终端共用一个后台进程时，按终端画面上的文字判断它对应哪一段对话；分不清时沿用上次认出来的，从没认出来过就不显示。
- 新建工作区时，手机请 Mac 列出文件夹的名称，用过的目录记在 Mac 上。读文件夹可能要等人在 Mac 上允许，所以单独进行并限时，不挡住这条连接上的其他请求。连着旧版的 Mac 端时，只给现有工作区的目录。
- 发送前会核对画面：有确认框时先提示，不会把文字当成答复发出去。
- 会话内容不保存在手机上。

## 麦克风

- 手机采集 48 kHz 单声道声音，每 10 毫秒一帧，加密后发到 Mac，写进虚拟麦克风“轻码”。听写软件把它当成普通的输入设备。
- 按住说话时，Mac 替你按下听写软件的快捷键；松手后等声音播完再松开，免得丢掉最后几个字。
- 驱动由 BlackHole 修改而来，和应用是两个独立的程序，用 `scripts/build_driver.sh` 从源码构建。

## 网页版

- `scripts/build_web.sh` 把 `apps/mobile` 编成 WebAssembly，随 Mac 应用一起打包。和原生应用不同的地方都在 `apps/mobile/src/platform/`。
- 图标角标和锁屏提醒需要 HTTPS，所以只经 `tailscale serve` 提供，不做没有 HTTPS 的版本。

## 检查和发布

推送到 `main` 和提合并请求时，`.github/workflows/check.yml` 检查格式、运行 clippy 和单元测试。界面流程的测试要在本机跑。

推送 `v` 开头的标签后，GitHub Actions 打包并建立发布页，标签要和各应用 `nsh.json` 里的版本一致。流程在 `.github/workflows/release.yml`，和本机打包用的是同一个脚本 `scripts/package.sh`，不使用任何 Apple 证书。
