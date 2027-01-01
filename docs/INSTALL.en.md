# Installation guide

[简体中文](INSTALL.md)

At your desk, the phone is your Mac's microphone: speak quietly into it and your dictation app types for you. Away from your desk, view and answer the agent sessions in cmux from the phone.

The Mac needs macOS 14 or later, on Apple silicon or Intel. All packages are on the [Releases](https://github.com/Jason213/CodeHush/releases) page.

The app's interface is in Simplified Chinese only for now, so this guide shows each label as it appears in the app, followed by its meaning.

## Install

1. **Mac**: double-click `CodeHush-…-macos.pkg`. CodeHush opens by itself when the installation finishes, and its icon appears on the right of the menu bar.

   The package is not notarized by Apple, so macOS blocks it the first time. Open System Settings > Privacy & Security and click Open Anyway. You can also install it from a terminal; replace the file name with the one you downloaded:

   ```sh
   xattr -c CodeHush-0.1.0-macos.pkg
   sudo installer -pkg CodeHush-0.1.0-macos.pkg -target /
   ```

2. **Phone**: on Android, download and install `CodeHush-…-android-arm64.apk`. The iPhone package, `CodeHush-…-ios-unsigned.ipa`, is not signed, so sign it with your own Apple account before installing it. If you would rather not, use the web version described below.
3. **Pair**: click the CodeHush icon in the menu bar, choose “配对手机…” (Pair phone…), and scan the code with CodeHush on the phone. If macOS asks whether CodeHush may accept incoming network connections, allow it.

## Use the phone as a microphone

You need a dictation app that lets you choose its input device and starts with a keyboard shortcut.

- Allow CodeHush (轻码) under System Settings > Privacy & Security > Accessibility. It presses your dictation app's shortcut for you.
- In the dictation app, choose “轻码” as the input device. Set its shortcut to match “说话快捷键” (talk shortcut) on the “麦克风” (Microphone) page of the CodeHush window. The default is the right Command key.

## View cmux sessions

You need cmux 0.65.2 or later. Run these in a cmux terminal:

```sh
cmux config set automation.socketControlMode automation
cmux hooks setup
```

- By default cmux only accepts connections from programs it started. The first command lifts that limit, which also lets other programs running under your account control cmux.
- The second command installs hooks for Codex and other agents. You can skip it if you only use Claude Code.
- New sessions started from the phone run `claude` or `codex`. If you start them with another command or with arguments, enter it on the “会话” (Sessions) page of the CodeHush window.
- When you create a workspace, you can browse the Mac's folders on the phone. The first time you look inside Desktop, Documents or Downloads, the Mac asks whether CodeHush may access them, and someone has to allow it on the Mac. If nobody is there, type the path into the search field instead.
- Pictures in “对话” (Conversation) load when you tap them. Tap again to see one full screen, and pinch to zoom. In CodeHush Sessions, pinch on the trackpad or hold Control and scroll.
- Touch and hold a session on the phone, or tap “…” at the top right inside it, to rename it or its workspace, or to close it.
- When the phone and the Mac are not on the same Wi-Fi, install Tailscale on both and sign in to the same account.
- The Mac may be locked but must not sleep. If you will be away for long, turn on “不让这台 Mac 休眠” (Keep this Mac awake) on the “通用” (General) page. It uses more battery, and closing the lid still puts the Mac to sleep. The same page can open CodeHush when you log in.

## Web version: view sessions on an iPhone without installing an app

The web version shows and controls sessions but cannot be a microphone. It pairs separately from the phone app, and you can use both.

Prepare both devices once:

1. Install Tailscale on the Mac and the iPhone, sign in to the same account, and keep both connected. Tailscale is not available in the App Store in mainland China, so the iPhone needs an Apple account from another region there. For the Mac, you can download it from the [Tailscale website](https://tailscale.com/download).
2. Turn on HTTPS Certificates on the [DNS page of the Tailscale admin console](https://login.tailscale.com/admin/dns). This publishes the Mac's host name in public certificate logs and cannot be undone. Your sessions stay private, and only devices on your Tailscale network can open the page.

Then add it to the iPhone's Home Screen:

1. In the CodeHush window on the Mac, choose “网页版” (Web version) on the left, turn it on, and wait for the QR code. If it says “还打不开” (not reachable yet), follow the hint next to it. CodeHush tries again by itself once the problem is fixed.
2. Scan the code with the iPhone's camera and open it in Safari.
3. Tap Share, then Add to Home Screen. If you don't see Share, tap “…” next to the address bar first.
4. **Open CodeHush from the Home Screen** before pairing. A pairing made in Safari does not work from the Home Screen.
5. Choose “配对手机” (Pair phone) on the Mac and “扫码配对” (Scan to pair) on the iPhone, allow the camera, and scan the new code. If scanning does not work, copy the pairing text from the Mac and paste it.
6. Tap “开启” (Turn on) on the first page and allow notifications. When a session is waiting for you, you get a notification on the Lock Screen and a number on the icon. The notification only says how many sessions are waiting, not what they contain.

Good to know:

- You are not notified while the page is showing, only when the phone is locked or you are in another app.
- After you deal with a session on the computer, the number on the icon goes down the next time you open the page.
- After CodeHush on the Mac is updated, the first page says “Mac 上的轻码更新了”. Tap “刷新” (Refresh). There is no need to add it or pair again.
- When you no longer need it, turn off the web version on the Mac, then revoke the phone on the “手机” (Phones) page.

## View sessions from another Mac

You can also view and control the sessions from another Mac instead of a phone.

1. On the other Mac, install `CodeHush-Sessions-…-macos.pkg`. If macOS blocks it, do the same as above.
2. On the Mac running cmux, click the CodeHush icon in the menu bar, choose “配对手机…” (Pair phone…), click “复制配对文本” (Copy pairing text), and paste it into CodeHush Sessions. The text works once and expires after 5 minutes. Don't post it in a group chat.
3. To send text and answers from there, turn on “允许手机输入和答复” (Allow phones to type and answer) in CodeHush on the Mac running cmux.

If the two Macs are not on the same Wi-Fi, connect both to Tailscale as well.

## Troubleshooting

| Problem | What to do |
| --- | --- |
| “没有找到虚拟麦克风的驱动” (virtual microphone driver not found) | Install the pkg again |
| “cmux 没有允许轻码连接” (cmux does not allow CodeHush to connect) | Run the `cmux config set …` command above in a cmux terminal. You don't need to restart cmux. If it still fails, check that `effective_mode` in `cmux socket-status --json` is `automation` |
| Dictation does not start when you hold to talk | Check the Accessibility permission, and that the shortcut is the same in both apps |
| The web version does not open on the phone | Check that Tailscale is connected. An iPhone runs one VPN at a time, so another VPN or proxy app disconnects it |
| The web version says port 8443 is already forwarded to another service | See what is using it with `/Applications/Tailscale.app/Contents/MacOS/Tailscale serve status`. If you no longer need it, run the same program with `serve --https=8443 off` |
| The web version asks you to pair again when opened from the Home Screen | You paired in Safari earlier. Pair once more from the Home Screen |
| The web version sends no notifications | Open it from the Home Screen at least once and check that its settings say “已开启提醒” (notifications on). If not, allow 轻码 under Settings > Notifications on the iPhone. There are also no notifications while the Mac is asleep |

## Update and uninstall

To update, install the new pkg. Pairings and settings are kept. If you also update the phone or CodeHush Sessions, update this Mac first. After updating, allow CodeHush again under System Settings > Privacy & Security > Accessibility: select 轻码, click “-” to remove it, then add it back.

To uninstall, first turn off the web version and “登录时自动打开” (Open at login), quit CodeHush, and run the commands below. The last one deletes pairings and settings.

```sh
sudo rm -rf /Applications/轻码.app
sudo rm -rf /Library/Audio/Plug-Ins/HAL/CodeHushVirtualMic.driver
sudo killall coreaudiod
rm -rf ~/Library/Application\ Support/com.codehush.next.mac
```

## Third-party licenses

The virtual microphone driver is a modified build of BlackHole, licensed under GPL-3.0. Licenses and where to find the source are in [THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md), which is also included in the app.
