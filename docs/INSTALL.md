# 安装说明

[English](INSTALL.en.md)

手机在电脑旁边时当 Mac 的麦克风，轻声说话就能用听写软件输入；离开电脑时，在手机上查看和答复 cmux 里的 agent 会话。

Mac 需要 macOS 14 及以上，Apple 芯片和 Intel 都可以。安装包都在 [Releases](https://github.com/Jason213/CodeHush/releases) 页面。

## 安装

1. **Mac**：双击 `CodeHush-…-macos.pkg`，装完后轻码会自动打开，图标在菜单栏右侧。

   安装包没有经过 Apple 公证，第一次双击会被系统拦下，这时到“系统设置 > 隐私与安全性”里点“仍要打开”。也可以改用命令安装，把文件名换成你下载的那个：

   ```sh
   xattr -c CodeHush-1.0.1-macos.pkg
   sudo installer -pkg CodeHush-1.0.1-macos.pkg -target /
   ```

2. **手机**：Android 下载 `CodeHush-…-android-arm64.apk` 安装。iPhone 的 `CodeHush-…-ios-unsigned.ipa` 没有签名，要用自己的 Apple 账号签名后安装；不想签名就用下面的网页版。
3. **配对**：点菜单栏的轻码图标，选“配对手机…”，用手机上的轻码扫码。系统询问是否允许轻码接受传入的网络连接时，选“允许”。

## 当麦克风用

需要一个能选择输入设备、用快捷键启动的听写软件。

- 在“系统设置 > 隐私与安全性 > 辅助功能”里允许轻码，它要替你按听写软件的快捷键。
- 听写软件的输入设备选“轻码”，快捷键设成和轻码主窗口“麦克风”里的“说话快捷键”一致，默认是右⌘。

## 看 cmux 会话

需要 cmux 0.65.2 及以上。在 cmux 的终端里执行：

```sh
cmux config set automation.socketControlMode automation
cmux hooks setup
```

- cmux 默认只让它自己启动的程序连接，第一条放开这个限制，之后你账号下的其他程序也能控制 cmux。
- 第二条给 Codex 等 agent 装上 hook，只用 Claude Code 可以不执行。
- 从手机新建会话时，默认运行 `claude` 和 `codex`。你平时用别的命令启动，或要带参数，就在轻码主窗口的“会话”里填上。
- 新建工作区时可以在手机上找 Mac 的文件夹。第一次看“桌面”“文稿”“下载”里面时，Mac 会弹框问是否允许轻码访问，要在 Mac 上点允许；人不在旁边时，改为在搜索框里输入路径。
- “对话”里的图片点一下才读取，再点一下全屏看，双指放大缩小；“轻码会话”里用触控板双指，或按住 Control 滚动滚轮。
- 在手机上长按一个会话，或在会话里点右上角的“…”，可以给它和工作区改名，或关闭它。
- 手机和 Mac 不在同一个 Wi-Fi 时，两边都装上 Tailscale，登录同一个账号。
- Mac 可以锁屏，不能休眠。离开时间长就在轻码主窗口的“通用”里打开“不让这台 Mac 休眠”：用电池时更耗电，合上盖子仍会休眠。同一页还能设置登录时自动打开轻码。

## 网页版：iPhone 不装应用也能看会话

网页版只能看和操作会话，不能当麦克风。它和手机应用要分别配对，可以同时用。

先在两边准备好(只做一次)：

1. Mac 和 iPhone 都装上 Tailscale，登录同一个账号，并保持连接。中国大陆区的 App Store 没有 Tailscale，iPhone 要用其他地区的 Apple 账户下载；Mac 可以从 [Tailscale 官网](https://tailscale.com/download)下载。
2. 在 [Tailscale 管理后台的 DNS 页面](https://login.tailscale.com/admin/dns)开启“HTTPS Certificates”。开启后，这台 Mac 的主机名会出现在公开的证书记录里，不能撤回；会话内容不会公开，只有你 Tailscale 网络里的设备打得开。

然后安装到 iPhone 主屏幕：

1. 在 Mac 的轻码主窗口左边选“网页版”，打开开关，等二维码出现。显示“还打不开”时，按那句提示处理，处理好以后会自动再试。
2. 用 iPhone 相机扫这个二维码，在 Safari 里打开。
3. 点“分享”，选“添加到主屏幕”。没有看到“分享”时，先点地址栏旁边的“…”。
4. **从主屏幕打开轻码**，再配对。在 Safari 里配对的，主屏幕上用不了。
5. 在 Mac 上点“配对手机”，在 iPhone 上点“扫码配对”，允许使用相机，扫新出现的二维码。扫不了时，把 Mac 上的配对文本复制过去粘贴。
6. 点首页的“开启”，允许通知。以后有会话等你确认，锁屏上会提醒，图标上会显示数量；提醒只写有几个会话，不带会话内容。

使用中要知道的：

- 轻码网页正显示着时不提醒，锁屏或切到别的应用以后才提醒。
- 在电脑上处理完以后，图标上的数字要等下次打开网页才会减少。
- Mac 上的轻码更新以后，首页会提示“Mac 上的轻码更新了”，点“刷新”就行，不用重新添加和配对。
- 不用了就在 Mac 上关掉“网页版”，再在主窗口的“手机”里撤销这台手机的配对。

## 用另一台 Mac 看会话

不用手机，也可以在另一台 Mac 上看和操作这些会话。

1. 在另一台 Mac 上双击 `CodeHush-Sessions-…-macos.pkg` 安装，被系统拦下时的处理和上面一样。
2. 在有 cmux 的这台 Mac 上点菜单栏的轻码图标，选“配对手机…”，点“复制配对文本”，把它粘贴到“轻码会话”里。配对文本 5 分钟内有效，只能用一次，不要发到群里。
3. 要在那边发送文字和答复，这台 Mac 的轻码里要打开“允许手机输入和答复”。

两台 Mac 不在同一个 Wi-Fi 时，同样要都连上 Tailscale。

## 遇到问题

| 现象 | 处理 |
| --- | --- |
| 提示“没有找到虚拟麦克风的驱动” | 重新安装一次 pkg |
| 提示“cmux 没有允许轻码连接” | 在 cmux 的终端里执行上面的 `cmux config set …`，不用重启 cmux。还不行就看 `cmux socket-status --json` 里的 `effective_mode` 是不是 `automation` |
| 按住说话，听写没有启动 | 检查辅助功能权限，以及两边的快捷键是否一致 |
| 网页版在手机上打不开 | 看 Tailscale 是否连着；iPhone 同时只能开一个 VPN，开着别的代理软件时它会断开 |
| 网页版提示 8443 端口已经转发给别的服务 | 先看是什么在用：`/Applications/Tailscale.app/Contents/MacOS/Tailscale serve status`；确定不要了，再把末尾换成 `serve --https=8443 off` 执行 |
| 网页版从主屏幕打开后，又要求配对 | 之前是在 Safari 里配对的，在主屏幕上再配对一次 |
| 网页版收不到提醒 | 要从主屏幕打开过，并在网页的设置里看到“已开启提醒”；没有的话，到 iPhone“设置 > 通知”里允许轻码。Mac 休眠时也不会提醒 |

## 更新和卸载

更新：直接安装新的 pkg，配对和设置会保留。手机和“轻码会话”也要更新时，先更新这台 Mac。更新后要在“系统设置 > 隐私与安全性 > 辅助功能”里重新允许轻码：先选中它点“-”删掉，再重新添加。

卸载：先关掉“网页版”和“登录时自动打开”，退出轻码后执行下面的命令，最后一条会删除配对和设置。

```sh
sudo rm -rf /Applications/轻码.app
sudo rm -rf /Library/Audio/Plug-Ins/HAL/CodeHushVirtualMic.driver
sudo killall coreaudiod
rm -rf ~/Library/Application\ Support/com.codehush.next.mac
```

## 第三方许可

虚拟麦克风驱动由 BlackHole 修改而来，按 GPL-3.0 授权。许可和源码出处在 [THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md)，应用包里也有一份。
