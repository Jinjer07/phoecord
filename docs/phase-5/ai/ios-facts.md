# Discord Phoenix on iOS: can PhoeCord work there

Task 5.5.1, 26 and 27.12.2026. Two sources:

- Discord 359.1 (build 128162) of the App Store, our own copy, **still encrypted**: file names, load commands, imports, exports and the strings outside the encrypted part. No code of Discord's was read.
- One test on an iPhone with iOS 18.1.1: the untouched app with its traffic through PhoeCord's proxy on a Mac (section 6). The hooks of section 4 were not tried on a device.

What comes from a source is linked; what is only known in general is marked "not checked".

## The answer

| Way | Answer |
|:--|:--|
| Changing the app | **Stop, for now.** All 13 binaries are encrypted (FairPlay). As far as I know, such a copy no longer starts once it is changed and signed again (not checked). There is no ordinary way for a user to get a decrypted copy without a jailbreak, and our rules forbid handing out a ready IPA |
| The network: our proxy on a computer, the app untouched | **It works in the old client**: requests and the gateway both pass through PhoeCord. **In Phoenix: not known**, not tried: the test account has no Nitro |

The network way carries the network plugins only, nothing that draws, and only while the phone is in the same Wi-Fi as a computer that runs PhoeCord.

## 1. Is Phoenix in the app

Yes, beside the old client, as on Android.

- Phoenix is `Frameworks/PhoenixFatClient.framework`: 100 MB, native arm64 code, no WebAssembly file in the app. Rust and the Swift host are one binary; on Android they are two libraries.
- It exports 8 functions. The old client uses `phoenix_fat_client_app_delegate`, `..._scene_delegate` and others by name.
- The old client (React Native, `main.jsbundle`) does not link the framework. It names its path and has messages for a framework that does not load or lacks its entry points, so it loads it at run time.
- **The switch** seems to be Android's: the names `discord_fat_client`, `last_launch_client_key`, `phoenix_welcome_pending`, a module `PhoenixLaunchModule`, and a way back to the old client after launches that failed. It is kept in `NSUserDefaults`. Which value picks Phoenix was not read.
- Early access began on 10.12.2026 for full Nitro ([Switching to Mac](https://www.switchingtomac.com/discord-phoenix-early-access-mac-iphone/)).

## 2. Is there a bridge

Yes, by its names the same one: `Networking`, `WebSocket.open`, `WebSocket.sendText`, `WebSocket.sendBinary`, `applyOps`, the events `@http` and `@ws`, a "guest" (Rust) and a "host" (`LibdiscordHost`, Swift).

- **There is no JNI between them.** Both sides are in one binary, so the bridge itself cannot be caught from outside as on Android.
- **One step further out it can, probably.** The framework imports the class `NSURLSession` and, by name, Swift's `send` and `receive` of `NSURLSessionWebSocketTask`. The first is Objective-C, the other two are pointers in data: both ways of section 4 that need no change of code.
- **Not known:** whether every request goes there. The framework also imports `connect`, `send` and Network.framework's `NWConnection`; voice needs sockets anyway.
- **The gateway** asks for `compress=zstd-stream`, and the app carries a zstd dictionary. At `NSURLSessionWebSocketTask` the messages would still be compressed, so we would have to unpack and pack them ourselves.
- `phoecord-android-bridge` reads the frames of the bridge. If we sit at `NSURLSession`, that part does not fit; the engine and the network plugins do.

## 3. How our code gets in

- A `dylib` inside the app, named in a load command of the app's binary, everything signed again with one certificate. The system checks each library against the app's Team ID ([Apple](https://support.apple.com/guide/security/app-code-signing-process-sec7c917bf14/web)).
- LiveContainer loads tweaks into apps this way, with an added load command ([README](https://github.com/LiveContainer/LiveContainer)).
- It needs a binary that is not encrypted: see "The answer".
- The app group and the App ID change with another certificate. The switch of section 1 is read by code shared with the extensions, so it may be lost with them (not checked).
- Phoenix imports App Attest (`DCAppAttestService`). What Discord's server does when a copy signed by somebody else cannot answer it is not known.

## 4. Which hooks are possible without a jailbreak

| Way | Possible | Why |
|:--|:--|:--|
| Inline hooks at run time, as on the desktop | no, without a debugger | Pages both writable and executable need an entitlement only Apple gives ([Apple](https://support.apple.com/guide/security/security-of-runtime-process-sec15bfe098e/web)); mandatory signing stops self-modifying code |
| The same with JIT switched on by a debugger | not for ordinary users | StikDebug needs a pairing file and `get-task-allow` ([README](https://github.com/StikDebug/StikDebug)). On iOS 26 with A15 or M2 and later each app needs a script of its own ([LiveContainer](https://livecontainer.github.io/docs/guides/jit-support)) |
| Imported functions, by pointers in data | yes | [fishhook](https://github.com/facebook/fishhook) does it on devices. Only calls that go from one library to another |
| Objective-C methods | yes | The runtime's tables are data. Swift and Rust calls do not pass there |
| Function pointers and vtables in writable data | yes, if there are any | Needs a locator per build |
| Code changed in the file before signing | yes | The signature is made after the change. Needs a decrypted binary and a locator per build |

None of these was tried on a device by us.

## 5. What a user has to do

- With a free Apple ID: signing again every 7 days, 3 apps at a time, 10 App IDs in a week ([AltStore](https://faq.altstore.io/altstore-classic/app-ids) for the App IDs; the rest is from guides). Discord has 4 extensions, each with an App ID of its own, so the whole app takes 5 of the 10.
- [SideStore](https://github.com/SideStore/SideStore) signs again on the phone; the first installation needs a computer.
- Probably lost with a free Apple ID: push notifications (not checked).
- And a decrypted copy of Discord, which is the real obstacle.

## 6. The network way

**The test, 27.12.2026.** PhoeCord's own proxy (main of 26.12.2026, unchanged) on a Mac with a certificate made for this test, a small relay in front of it that let in this one phone, the certificate installed and trusted on the iPhone, the relay set as the proxy of the Wi-Fi network. That it was the old client is judged by its requests (`/ios/359.1/manifest.json`).

| Question | Seen |
|:--|:--|
| Does the app pin its certificates? | The old client does not for `discord.com` and `gateway.discord.gg`: with the certificate trusted it connected. Before that it broke off every connection to them during the TLS handshake. It carries code for pinning (`Certificate pinning failed for`, `nitro-fetch-pinning.json`), but no such file is in the app |
| Do the requests go through the proxy? | Yes: the list of chats, messages, profiles; a message sent from the phone was answered with 200 |
| Does the gateway? | Yes: JSON with zstd. The proxy unpacked it, ran the plugin chain and packed it again: `READY` of 345 KB in 36 ms, a new message in 3 ms (debug build) |
| Phoenix | Not tried: it needs full Nitro, which the test account does not have. It imports none of Security's `SecTrust` functions, which speaks against pinning but does not prove it |

Not seen in this test: a plugin that changes something on the screen (only the two that are on by default ran), voice, a long run. The plugins were tried later that day: [`ios-plugins.md`](ios-plugins.md).

**Where the proxy can run**

- **On the user's computer in the same network:** as in the test. PhoeCord serves only its own computer today (`server.rs`, `allowed`), on purpose; opening it to a phone needs a way to let in that phone alone.
- **On the phone:** needs a Network Extension. A free Apple ID cannot sign one, a paid developer account can ([Apple's forum](https://developer.apple.com/forums/thread/825136)).

**What it costs the user**

- Installing our certificate and, in a second place, trusting it. Forgetting the second step looks like a Discord that loads forever; it happened in the test.
- The proxy setting holds for all traffic in that Wi-Fi: with the computer off, the phone has no internet there until the setting is taken out. Outside that network Discord runs without PhoeCord.
- The proxy reads the account's traffic, the token included. The certificate has to be the user's own; ours can sign for Discord's domains only.

## Shared code

`cargo check` for `aarch64-apple-ios`, on main of 26.12.2026:

| Crate | Result |
|:--|:--|
| `phoecord-core`, `phoecord-plugins` | pass unchanged |
| `phoecord-transport`, `phoecord-android-bridge` | not known: the C code of SQLite and wasmtime needs the iPhone SDK, which comes with Xcode |

## Left to do, if we go on

1. The same test with Phoenix, on an account that has it.
2. The rest of the network plugins: what was seen so far is in [`ios-plugins.md`](ios-plugins.md).
3. How a phone is let into the proxy safely, and what happens on the phone when the computer is off.
4. For changing the app: whether a user can get a copy that can be signed again. Without that nothing else there is worth doing.
