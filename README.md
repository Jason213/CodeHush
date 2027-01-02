<p align="center">
  <img alt="轻码的图标" src="apps/mac/icon.svg" width="160">
</p>

<h1 align="center">轻码 CodeHush</h1>

<p align="center">
  <strong>用手机轻声输入，也能随时查看 Mac 上的 agent。</strong><br>
  手机在电脑旁当麦克风，离开电脑时查看和操作 cmux 里的 Claude Code、Codex 会话。
</p>

<p align="center">
  <a href="LICENSE"><img alt="许可：GPL-3.0" src="https://img.shields.io/badge/License-GPL--3.0-057061?labelColor=34404F"></a>
  <a href="https://github.com/Jason213/CodeHush/releases/latest"><img alt="最新版本" src="https://img.shields.io/github/v/release/Jason213/CodeHush?label=release&labelColor=34404F&color=C2693D"></a>
  <a href="https://github.com/Jason213/CodeHush/actions/workflows/check.yml"><img alt="自动检查的结果" src="https://img.shields.io/github/actions/workflow/status/Jason213/CodeHush/check.yml?branch=main&label=build&labelColor=34404F"></a>
  <a href="#有哪些应用"><img alt="macOS 14+" src="https://img.shields.io/badge/macOS-14%2B-2452B5?labelColor=34404F"></a>
  <a href="#有哪些应用"><img alt="iOS 18+" src="https://img.shields.io/badge/iOS-18%2B-2452B5?labelColor=34404F"></a>
  <a href="#有哪些应用"><img alt="Android 10+" src="https://img.shields.io/badge/Android-10%2B-2452B5?labelColor=34404F"></a>
  <a href="https://github.com/longbridge/nsh"><img alt="Rust + nsh" src="https://img.shields.io/badge/Rust-nsh-B8862B?labelColor=34404F"></a>
</p>

<p align="center">
  <a href="README.en.md">English</a> ·
  <a href="https://github.com/Jason213/CodeHush/releases/latest">下载最新版</a> ·
  <a href="docs/INSTALL.md">安装说明</a> ·
  <a href="docs/INSTALL.md#网页版iphone-不装应用也能看会话">iPhone 网页版</a> ·
  <a href="docs/ARCHITECTURE.md">架构说明</a> ·
  <a href="SECURITY.md">安全说明</a> ·
  <a href="#反馈和参与">参与开发</a>
</p>

- **在电脑旁边**：手机当 Mac 的麦克风。对着手机轻声说话，Mac 上的听写软件就能转成文字。
- **离开电脑**：在手机上查看 [cmux](https://github.com/manaflow-ai/cmux) 里的 Claude Code、Codex 会话和普通终端，回答提问，继续发送文字，也能新建、改名和关闭会话。有会话等你确认时，图标上会显示数量。

手机和 Mac 直接连接，内容端到端加密，不需要服务器，也不用注册账号。不在同一个 Wi-Fi 时，用 [Tailscale](https://tailscale.com) 连接。

| 当麦克风 | 全部会话 | 看对话 | 在终端里答复 |
| --- | --- | --- | --- |
| ![手机上的麦克风页，有按住说话的按钮](docs/images/phone-microphone.png) | ![手机上的会话列表，一个会话在等用户确认](docs/images/phone-sessions.png) | ![手机上的对话页，显示 agent 改代码的过程](docs/images/phone-chat.png) | ![手机上的终端页，用方向键选择后答复](docs/images/phone-confirm.png) |

在另一台 Mac 上用“轻码会话”看同样的会话：

![轻码会话的窗口，左边是会话列表，右边是对话](docs/images/desktop.png)

截图里的会话是编造的演示数据。

## 有哪些应用

| 应用 | 装在哪里 | 能做什么 |
| --- | --- | --- |
| 轻码(Mac) | 运行 cmux 的 Mac，macOS 14 及以上 | 菜单栏应用，提供虚拟麦克风、会话和网页版 |
| 轻码(手机) | iPhone，iOS 18 及以上；Android 10 及以上(arm64) | 麦克风和会话 |
| 网页版 | iPhone 的主屏幕，不用安装应用 | 会话，经 Tailscale 打开 |
| 轻码会话 | 另一台 Mac | 会话 |

界面目前只有简体中文。

## 安装

从 [Releases](https://github.com/Jason213/CodeHush/releases) 下载，步骤见[安装说明](docs/INSTALL.md)。

发布的安装包没有使用 Apple 的开发者证书：Mac 上第一次打开要手动放行；iPhone 的安装包没有签名，要用自己的 Apple 账号签名，或者改用网页版。

## 自己编译

需要：

- Rust 1.97 及以上，[nsh](https://github.com/longbridge/nsh) 0.11.0，jq
- Mac 端和 iPhone：Xcode，`rustup target add x86_64-apple-darwin aarch64-apple-ios`
- 网页版(打包 Mac 端时会一起生成)：`brew install llvm`，`rustup target add wasm32-unknown-unknown`
- Android：Android SDK 36、NDK 和 JDK，设置 `ANDROID_HOME`，`rustup target add aarch64-linux-android`

```sh
scripts/package.sh mac      # 或 desktop、android、ios，生成在 dist 目录
```

装到自己的设备上，会覆盖已有的那一份，配对和设置保留：

```sh
scripts/install.sh mac      # 或 desktop、android、iphone，证书等设置见 scripts/install.sh --help
```

开发时用 nsh 直接运行，界面会随代码更新：

```sh
cd apps/mac && nsh run --target macos
cd apps/mobile && nsh run --target ios      # 或 android
```

编译缓存会越攒越多。上面两个脚本做完以后，一共超过 40 GB 就自动清理；也可以自己清：

```sh
scripts/clean.sh            # 只清开发和测试用的；加 --all 全部清掉
```

测试：

```sh
cargo test --workspace --features ch-host/testing
cd apps/mobile && cargo test      # apps/mac、apps/desktop 同样
```

推送到 `main` 和提合并请求时，GitHub Actions 会检查格式、运行 clippy 和这些测试，只改了文档时不跑。流程在 `.github/workflows/check.yml`。

界面流程的测试在各应用目录的 `*.test.tsx` 里，用 `nsh test` 运行，对着合成数据的演示主机，不需要 cmux。截图写到应用目录下的 `out/`(手机和“轻码会话”是 `out/demo/`)，第一次运行前要先建好这个目录。演示主机这样启动：

```sh
cargo run -p ch-host --features testing --example demo_host
```

代码结构和设计见[架构说明](docs/ARCHITECTURE.md)。

## 安全

配对过的手机能向你 Mac 上的终端输入，等于能在这台 Mac 上执行命令。请只配对自己的设备，手机丢了就在 Mac 上撤销它。细节和反馈安全问题的方式见 [SECURITY.md](SECURITY.md)。

## 反馈和参与

遇到问题或有建议，请提 [Issue](https://github.com/Jason213/CodeHush/issues)，写明版本、系统和操作步骤。截图和日志里不要带会话内容、配对文本和真实的网络地址。安全问题请按 [SECURITY.md](SECURITY.md) 私下提交。

改代码请提合并请求，一次只做一件事，先在本机跑一遍上面的测试。提交说明按 Conventional Commits 写，标题是 `类型(范围): 中文 / English`，正文先中文后英文；只会写其中一种也可以，维护者会补上另一种。

## 许可

轻码按 [GPL-3.0](LICENSE) 授权。虚拟麦克风驱动由 [BlackHole](https://github.com/ExistentialAudio/BlackHole) 修改而来，它和其他第三方素材的许可见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)。

本项目与 Anthropic、OpenAI、Tailscale 和 cmux 没有关联。
