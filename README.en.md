<p align="center">
  <img alt="CodeHush icon" src="apps/mac/icon.svg" width="160">
</p>

<h1 align="center">CodeHush (轻码)</h1>

<p align="center">
  <strong>Speak softly into your phone to type on your Mac, and keep an eye on the coding agents running there.</strong><br>
  A microphone at your desk, and a remote for Claude Code and Codex in cmux when you are away.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: GPL-3.0" src="https://img.shields.io/badge/License-GPL--3.0-057061?labelColor=34404F"></a>
  <a href="https://github.com/Jason213/CodeHush/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Jason213/CodeHush?label=release&labelColor=34404F&color=C2693D"></a>
  <a href="https://github.com/Jason213/CodeHush/actions/workflows/check.yml"><img alt="Result of the automatic checks" src="https://img.shields.io/github/actions/workflow/status/Jason213/CodeHush/check.yml?branch=main&label=build&labelColor=34404F"></a>
  <a href="#apps"><img alt="macOS 14+" src="https://img.shields.io/badge/macOS-14%2B-2452B5?labelColor=34404F"></a>
  <a href="#apps"><img alt="iOS 18+" src="https://img.shields.io/badge/iOS-18%2B-2452B5?labelColor=34404F"></a>
  <a href="#apps"><img alt="Android 10+" src="https://img.shields.io/badge/Android-10%2B-2452B5?labelColor=34404F"></a>
  <a href="https://github.com/longbridge/nsh"><img alt="Rust + nsh" src="https://img.shields.io/badge/Rust-nsh-B8862B?labelColor=34404F"></a>
</p>

<p align="center">
  <a href="README.md">简体中文</a> ·
  <a href="https://github.com/Jason213/CodeHush/releases/latest">Download</a> ·
  <a href="docs/INSTALL.en.md">Installation guide</a> ·
  <a href="docs/INSTALL.en.md#web-version-view-sessions-on-an-iphone-without-installing-an-app">iPhone web version</a> ·
  <a href="docs/ARCHITECTURE.en.md">Architecture</a> ·
  <a href="SECURITY.en.md">Security</a> ·
  <a href="#feedback-and-contributions">Contributing</a>
</p>

- **At your desk**: the phone becomes your Mac's microphone. Speak quietly into it and the dictation app on your Mac turns it into text.
- **Away from it**: view the Claude Code and Codex sessions and plain terminals in [cmux](https://github.com/manaflow-ai/cmux) on your phone, answer their questions, send more text, and create, rename or close sessions. The app icon shows how many sessions are waiting for you.

The phone connects straight to the Mac with end-to-end encryption, without a server or an account. When they are not on the same Wi-Fi, connect them with [Tailscale](https://tailscale.com).

| Microphone | Sessions | Conversation | Answering in the terminal |
| --- | --- | --- | --- |
| ![The microphone page on the phone with a hold-to-talk button](docs/images/phone-microphone.png) | ![The session list on the phone with one session waiting for an answer](docs/images/phone-sessions.png) | ![A conversation on the phone showing an agent editing code](docs/images/phone-chat.png) | ![A terminal on the phone answered with the arrow keys](docs/images/phone-confirm.png) |

The same sessions in CodeHush Sessions on another Mac:

![The CodeHush Sessions window with the session list and a conversation](docs/images/desktop.png)

The sessions in these screenshots are made up. The user interface is in Simplified Chinese only for now.

## Apps

| App | Runs on | What it does |
| --- | --- | --- |
| CodeHush for Mac | The Mac running cmux, macOS 14 or later | Menu bar app: virtual microphone, sessions, web version |
| CodeHush for phones | iOS 18 or later, Android 10 or later (arm64) | Microphone and sessions |
| Web version | The iPhone home screen, nothing to install | Sessions, opened through Tailscale |
| CodeHush Sessions | Another Mac | Sessions |

## Install

Download from [Releases](https://github.com/Jason213/CodeHush/releases) and follow the [installation guide](docs/INSTALL.en.md).

The packages are built without an Apple developer certificate: macOS asks you to allow the first launch under System Settings > Privacy & Security, and the iPhone package is unsigned, so sign it with your own Apple account or use the web version instead.

## Build

You need:

- Rust 1.97 or later, [nsh](https://github.com/longbridge/nsh) 0.11.0 and jq
- For the Mac and iPhone apps: Xcode, and `rustup target add x86_64-apple-darwin aarch64-apple-ios`
- For the web version, which is built together with the Mac app: `brew install llvm` and `rustup target add wasm32-unknown-unknown`
- For Android: Android SDK 36, an NDK and a JDK, `ANDROID_HOME` set, and `rustup target add aarch64-linux-android`

```sh
scripts/package.sh mac      # or desktop, android, ios; written to dist
```

To install the current code on your own devices, keeping pairings and settings:

```sh
scripts/install.sh mac      # or desktop, android, iphone; see scripts/install.sh --help
```

During development, run an app with nsh, and it updates as you change the code:

```sh
cd apps/mac && nsh run --target macos
cd apps/mobile && nsh run --target ios      # or android
```

The build cache keeps growing. When either script above finishes and the cache is over 40 GB in total, it is cleaned automatically. You can also clean it yourself:

```sh
scripts/clean.sh            # only what development and tests use; add --all to remove everything
```

Run the tests:

```sh
cargo test --workspace --features ch-host/testing
cd apps/mobile && cargo test      # the same for apps/mac and apps/desktop
```

On pushes to `main` and on pull requests, GitHub Actions checks formatting and runs clippy and these tests, except when only documentation changed. The workflow is `.github/workflows/check.yml`.

Interface tests are the `*.test.tsx` files in each app's directory. Run them with `nsh test` against a demo host with made-up data; cmux is not needed. Screenshots go to `out/` in the app's directory (`out/demo/` for the phone app and CodeHush Sessions), which you have to create before the first run. Start the demo host with:

```sh
cargo run -p ch-host --features testing --example demo_host
```

See [Architecture](docs/ARCHITECTURE.en.md) for how the code is organized. Comments in the code are in Chinese.

## Security

A paired phone can type into the terminals on your Mac, which means it can run commands there. Pair only your own devices, and revoke a lost phone on the Mac. See [Security](SECURITY.en.md) for details and for how to report a vulnerability.

## Feedback and contributions

For problems and suggestions, open an [issue](https://github.com/Jason213/CodeHush/issues) with the version, the system and the steps. Leave session contents, pairing text and real network addresses out of screenshots and logs. Report security problems privately, as described in [Security](SECURITY.en.md).

To change the code, open a pull request that does one thing, and run the tests above first. Commit messages follow Conventional Commits with the subject `type(scope): 中文 / English`, and a body in Chinese followed by the same in English. If you only write one of the two languages, the maintainer can add the other.

## License

[GPL-3.0](LICENSE). The virtual microphone driver is a modified build of [BlackHole](https://github.com/ExistentialAudio/BlackHole); see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) for it and other third-party material.

This project is not affiliated with Anthropic, OpenAI, Tailscale or cmux.
