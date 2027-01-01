# Architecture

[简体中文](ARCHITECTURE.md)

CodeHush is written in Rust, with its interface built on [nsh](https://github.com/longbridge/nsh). The phone apps, the web version and the Mac apps share one protocol, one encryption layer and the same interface logic.

```text
Phone apps, web version, CodeHush Sessions
  interface (nsh) ── ch-client: connecting, reconnecting, session and microphone state
                        │  ch-channel: pairing, Noise encryption, framing
                        │  TCP (local network, Tailscale); WebSocket for the web version
CodeHush on the Mac     │
  ch-host: answers requests, pushes changes
     ├── ch-cmux ── cmux's local interface, the agents' conversation records
     └── ch-macos ── virtual microphone, key presses
```

## Directories

| Directory | Contents |
| --- | --- |
| `crates/ch-proto` | Types for requests, responses and events, encoded as JSON |
| `crates/ch-channel` | Device identity, pairing, encryption and the transports |
| `crates/ch-client` | Connection handling and interface rules shared by the phone apps, the web version and CodeHush Sessions; does not depend on nsh |
| `crates/ch-host` | The service on the Mac, including the web version and Lock Screen notifications |
| `crates/ch-cmux` | The cmux interface, the session list, pending questions, and parsing of conversation records |
| `crates/ch-audio` | Audio processing: levels, gain for quiet speech, jitter buffer |
| `crates/ch-macos` | Native macOS features: writing to the virtual microphone, pressing keys, listening for shortcuts, preventing sleep |
| `crates/ch-relay` | A relay service, not used by the apps yet |
| `apps/mac` | The menu bar app, CodeHush |
| `apps/mobile` | The phone app; the same code also builds the web version |
| `apps/desktop` | CodeHush Sessions |
| `deploy` | Pages and scripts for the Mac installers |

`crates/` is one Cargo workspace and does not depend on nsh. Each of the three apps is its own workspace.

## Connection

- The pairing QR code holds the Mac's public identity key, its addresses and a one-time token, and is valid for 5 minutes. After pairing, each side authenticates the other by the public key it stored.
- The phone tries all of the Mac's addresses almost at once and keeps the first that answers. It reconnects by itself after a drop, and retries right away when the app returns to the foreground or the network changes.
- Fields may be added to the protocol, and older versions must ignore what they don't recognize. When you change the protocol, update the fixed samples in `crates/ch-proto/tests`.

## Sessions

- The session list, terminal screens, sent text and key presses all use cmux's public local interface, without any cmux source code. The one exception is `terminal.paste`, which cmux lists among its capabilities but does not document. It submits a piece of text as a whole.
- Closing and renaming go through cmux's command line, because only the command line is publicly documented for them. cmux refuses to close the last session in a workspace, so once it is confirmed to be the last, the workspace is closed instead.
- The phone and the Mac may run different versions. An older Mac app does not know new requests and never answers them, so the phone first checks for the matching field in the snapshot (`foldersSupported`, `manageSupported`) and leaves the feature out when it is missing.
- “对话” (Conversation) reads the record files written by Claude Code and Codex, and “终端” (Terminal) shows the screen in cmux. The format of the record files is not a public contract and may need changes here when the agents are updated.
- When several Codex terminals share one background process, the text on each screen decides which conversation belongs to it. If that is ambiguous, the last match is kept; if there never was one, no conversation is shown.
- When you create a workspace, the phone asks the Mac for folder names, and the Mac remembers the folders you used. Reading a folder may wait for someone to allow it on the Mac, so it runs separately with a time limit and does not hold up other requests on the connection. With an older Mac app, only the folders of existing workspaces are offered.
- The terminal is checked before text is sent. If a confirmation dialog is open, the app asks you to deal with it first, so your text is never sent as the answer.
- Session contents are not stored on the phone.

## Microphone

- The phone records 48 kHz mono audio in 10 ms frames, encrypts them and sends them to the Mac, which writes them to the virtual microphone “轻码”. The dictation app sees an ordinary input device.
- While you hold to talk, the Mac holds down the dictation app's shortcut. When you let go, it waits until the remaining audio has played before releasing the key, so the last words are not lost.
- The driver is a modified build of BlackHole and a separate program from the app. `scripts/build_driver.sh` builds it from source.

## Web version

- `scripts/build_web.sh` compiles `apps/mobile` to WebAssembly, and the result is packaged with the Mac app. Everything that differs from the native app is in `apps/mobile/src/platform/`.
- The icon badge and Lock Screen notifications need HTTPS, so the page is only served through `tailscale serve`. There is no version without HTTPS.

## Checks and releases

On pushes to `main` and on pull requests, `.github/workflows/check.yml` checks formatting and runs clippy and the unit tests. Interface tests have to be run locally.

When a tag starting with `v` is pushed, GitHub Actions builds the packages and creates the release. The tag must match the version in each app's `nsh.json`. The workflow is `.github/workflows/release.yml`. It uses the same script as local builds, `scripts/package.sh`, and no Apple certificate.
