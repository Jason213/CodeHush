# Security

[简体中文](SECURITY.md)

## Reporting a vulnerability

Please [report it privately](https://github.com/Jason213/CodeHush/security/advisories/new) on GitHub instead of opening a public issue. Include the version, the steps to reproduce it and its impact. Only the latest version is maintained.

## Before you use it

- **A paired device can control your terminals.** It can read every session in cmux, send text and key presses to them, and create, rename and close sessions. In other words, it can run commands on the Mac as you. When you don't need that, turn off “允许手机输入和答复” (Allow phones to type and answer) on the Mac, and phones can only view.
- **A paired device can see folder names.** To choose a folder for a new workspace, it can browse any folder your account can read, not only your home folder. It sees folder names only, not file names or contents. Turning off “允许手机输入和答复” stops this too.
- **cmux has to accept connections from this Mac.** The `automation` mode in the installation guide lets other programs running under your account control cmux, not only CodeHush.
- **The pairing text is a one-time key.** It is valid for 5 minutes and stops working once used. Don't post it in a group chat or share a screenshot of it.

## How you are protected

- **Pairing**: the QR code on the Mac holds its public identity key and a one-time token. With them the phone confirms that it is talking to this Mac, and the Mac confirms that you allowed this phone and stores its public key.
- **Encryption**: every connection starts with a new Noise handshake (`Noise_XX_25519_ChaChaPoly_BLAKE2s`) in which both sides verify each other. Everything after that is end-to-end encrypted.
- **Revoking**: when you revoke a device on the Mac, its connection is dropped at once and it cannot connect again.
- **Listening**: the Mac listens on one TCP port on all network interfaces. Any device that can reach it may try to connect, but one that is not paired cannot complete the handshake. The pairing code only contains local network and Tailscale addresses. Don't forward this port to the internet.
- **Web version**: off by default. The service only listens on the Mac itself, and `tailscale serve` offers it over HTTPS to your Tailscale network. You still have to pair after opening the page. Lock Screen notifications go through the browser vendor's push service, are encrypted, and contain only the number of sessions waiting.
- **Keys**: identity keys are stored in the app's own data folder, readable only by your account. They are not in the system keychain, so a program that runs as you can read them. The web version keeps its keys in the browser's storage for the page. If you clear website data, you have to pair again; remember to revoke the old pairing on the Mac.
- **Logs**: session contents, typed text, keys and pairing text are never logged.
