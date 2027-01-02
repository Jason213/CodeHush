[English](#english)

这一版修复了两个问题：

- 在 Claude Code 里恢复或换到另一段对话以后，对话页可能是空的，只有终端页有内容。更新 Mac 上的轻码就能解决。
- Android 上“正在后台接收待确认提醒”的通知用的是系统自带的图标，现在换成轻码的图标。

| 文件 | 装在哪里 |
| --- | --- |
| `CodeHush-…-macos.pkg` | 运行 cmux、要用手机麦克风的 Mac：轻码，带虚拟麦克风驱动和网页版 |
| `CodeHush-Sessions-…-macos.pkg` | 另一台 Mac：轻码会话，远程查看和操作会话 |
| `CodeHush-…-android-arm64.apk` | Android 手机 |
| `CodeHush-…-ios-unsigned.ipa` | iPhone：没有签名，要用自己的 Apple 账号签名后安装；不想签名就用网页版 |

Mac 安装包没有经过 Apple 公证，第一次打开会被系统拦下。处理方法和配对步骤见[安装说明](https://github.com/Jason213/CodeHush/blob/main/docs/INSTALL.md)。

源码就是本页附件里的 Source code。虚拟麦克风驱动由 BlackHole 修改而来，它的源码版本和构建脚本见其中的 `THIRD-PARTY-NOTICES.md` 和 `scripts/build_driver.sh`，各个库的许可见 `THIRD-PARTY-LICENSES.txt`。

更新时先更新 Mac，再更新手机。更新 Mac 以后，要在“系统设置 > 隐私与安全性 > 辅助功能”里重新允许轻码。

## English

This version fixes two problems:

- After resuming or switching to another conversation in Claude Code, the conversation page could be empty while the terminal page still worked. Updating CodeHush on the Mac fixes it.
- On Android, the ongoing notification for background receiving used a stock system icon. It now uses the CodeHush icon.

| File | Where to install it |
| --- | --- |
| `CodeHush-…-macos.pkg` | The Mac that runs cmux or uses the phone as a microphone: CodeHush, with the virtual microphone driver and the web version |
| `CodeHush-Sessions-…-macos.pkg` | Another Mac: CodeHush Sessions, to view and control sessions remotely |
| `CodeHush-…-android-arm64.apk` | Android phones |
| `CodeHush-…-ios-unsigned.ipa` | iPhone: not signed, so sign it with your own Apple account before installing it, or use the web version instead |

The Mac packages are not notarized by Apple, so macOS blocks them the first time. The [installation guide](https://github.com/Jason213/CodeHush/blob/main/docs/INSTALL.en.md) explains how to allow them and how to pair. The interface is in Simplified Chinese only for now.

The source is the Source code file attached to this page. The virtual microphone driver is a modified build of BlackHole; its source version and build script are in `THIRD-PARTY-NOTICES.md` and `scripts/build_driver.sh` there. Library licenses are in `THIRD-PARTY-LICENSES.txt`.

Update the Mac first, then the phone. After updating the Mac, allow 轻码 again under System Settings > Privacy & Security > Accessibility.
