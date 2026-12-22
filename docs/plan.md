# HarborTerm build plan

HarborTerm is one app for SSH tabs, SFTP and, when you need it, the VPN. SSH and SFTP work with no VPN at all; only the hosts you tie to a VPN use it. The app needs no administrator rights on Windows, because VPN traffic stays inside the app and never touches a Windows network adapter.

- **VPN, optional:** OpenConnect's library runs inside the app. It speaks Cisco AnyConnect, GlobalProtect, Fortinet, Pulse, Juniper, F5 and Array ([protocols](https://www.infradead.org/openconnect/protocols.html)).
- **App:** Tauri 2 with a Rust core, so the same code moves to Android and iOS after the desktop version.
- **Builds:** a Windows machine without administrator rights, a Mac, and GitHub Actions. This repository keeps them in step.
- **License:** Apache 2.0.
- **Biggest risk:** sign-in to a real VPN gateway is not tested yet. Milestone M1 settles that before the full screens are built.

![HarborTerm drawn as a harbor. SSH and SFTP tabs are boats. The dialer sends them straight to your servers, or through the VPN tunnel to a company network when a host asks for it.](images/system-map.png)

## Screens

The app is one window: tabs across the top, and a narrow menu for Terminal, Files, Hosts and VPN. These are wireframes, so the look can still change.

| Screen | What it settles |
| --- | --- |
| [Terminal, VPN off](wireframes/1-terminal-vpn-off.png) | Tabs and splits work with no VPN. Hosts that need one carry a small VPN tag |
| [Opening a host that needs the VPN](wireframes/2-host-that-needs-the-vpn.png) | The app asks only for the missing step, such as a one-time code. Your other tabs keep working |
| [Terminal, VPN on](wireframes/3-terminal-vpn-on.png) | Direct and VPN hosts sit side by side. The button at the top right shows the time left |
| [Files over SFTP](wireframes/4-files-over-sftp.png) | Two panes over the same SSH connection, and a queue that resumes after a drop |
| [Host editor](wireframes/5-host-editor.png) | Each host has one route: direct, through a VPN or through another host |
| [VPN panel](wireframes/6-vpn-panel.png) | Keep-alive options, the hosts tied to the VPN, SOCKS5 and port forwards |
| Phones: [hosts](wireframes/7-android-hosts.png), [terminal](wireframes/8-android-terminal.png), [back after a break](wireframes/9-iphone-back-after-a-break.png) | A key bar for Esc, Ctrl and the arrows, and a quick return after iOS pauses the app |

## VPN without administrator rights

The VPN works as a normal user if the app handles the VPN packets itself. A usual VPN client creates a network adapter and changes routes, and Windows lets only administrators do that. OpenConnect documents the other way: [pass the packets to a program with its own small network stack](https://www.infradead.org/openconnect/nonroot.html).

HarborTerm is that program. SSH and SFTP tabs connect through the built-in stack. Other programs can use the VPN through a SOCKS5 proxy or a forwarded port on 127.0.0.1.

### Tested so far

The tunnel path passed every check that is possible without a gateway. All checks ran on Windows 11 as a standard user.

| Check | Result |
| --- | --- |
| Packets through a Windows pipe, read and written the way OpenConnect does it | 20,000 of 20,000 arrived intact in each direction |
| Pipe speed | About 6.8 Gbit/s |
| Local listener on 127.0.0.1, needed for SOCKS5 and port forwards | Works |
| OpenConnect's adapter call on a pipe | Refused by Windows, so OpenConnect needs a small patch |
| Sign-in to a real gateway | Not tested yet, first job of M1 |

The patch is one place in [OpenConnect's Windows tunnel code](https://gitlab.com/openconnect/openconnect/-/blob/master/tun-win32.c): it makes a call that only a network adapter understands. We skip that call when the tunnel is a pipe.

### Limits of this mode

- Other programs do not enter the VPN on their own. They need the SOCKS5 proxy or a port forward, and this includes Remote Desktop.
- `ping` from a normal command prompt cannot reach internal hosts.
- A gateway that insists on Cisco's host scan may refuse the connection, because OpenConnect [does not support that scan on Windows](https://www.infradead.org/openconnect/platforms.html).
- A whole-computer mode with a real adapter can come later, for machines where you have administrator rights.

## Architecture

Every SSH and SFTP connection is opened by one part, the dialer. It goes straight to the server by default, and takes a VPN, a jump host or a proxy only when that host asks for it. With the VPN off, the whole VPN part of the drawing is idle and everything else works as usual.

```mermaid
flowchart TB
  subgraph UI["Screens in a web view"]
    T["Terminal and SFTP tabs"]
    V["VPN panel"]
  end
  APPS["Browser, database tool, RDP"]
  subgraph CORE["Rust core"]
    SSH["SSH and SFTP sessions"]
    PX["SOCKS5 and port forwards"]
    D{"Dialer"}
    subgraph VPN["VPN part, optional"]
      SUP["VPN supervisor"]
      NET["In-app network stack"]
      OC["OpenConnect library"]
    end
  end
  T --> SSH
  V --> SUP
  APPS -->|127.0.0.1| PX
  SSH --> D
  PX --> D
  SUP --> OC
  D -->|direct, the default| PUB["Servers you reach directly"]
  D -->|only hosts tied to a VPN| NET
  NET -->|IP packets| OC
  OC -->|port 443| GW["VPN gateway"]
  GW --> SRV["Internal servers"]
```

### Building blocks

Versions are the newest stable ones on 22 December 2026.

| Part | Choice | Why |
| --- | --- | --- |
| App shell | [Tauri 2.13](https://v2.tauri.app/start/prerequisites/) | One Rust core for Windows, macOS, Android and iOS, and a [Windows installer that needs no admin](https://v2.tauri.app/distribute/windows-installer/) |
| Screens | Svelte with TypeScript, and xterm.js 6 | xterm.js is a finished terminal; the Rust screen toolkits we checked have none |
| SSH | [russh 0.66.2](https://docs.rs/russh/0.66.2/russh/) or newer | Runs over any stream we give it, which the dialer needs. Versions before 0.65.1 have known security holes |
| SFTP | [russh-sftp 4.0](https://docs.rs/russh-sftp/4.0.0/russh_sftp/) | Shares the SSH connection |
| VPN protocol | [OpenConnect 9.21](https://www.infradead.org/openconnect/changelog.html) as a library | The only mature open client for AnyConnect; no complete Rust one was found |
| In-app network stack | [smoltcp 0.14](https://docs.rs/smoltcp/0.14.0/smoltcp/) | TCP/IP without a network adapter |
| Storage | SQLite for profiles, [OS keychain](https://docs.rs/keyring/4.2.0/keyring/) for secrets | Passwords and key passphrases never sit in our own files |

[Luma](https://github.com/LuminescentDev/Luma), an open-source client, already runs Tauri 2, russh and xterm.js on desktop and phones, so the base is proven. It has no VPN.

HarborTerm is released under Apache 2.0. OpenConnect is [LGPL 2.1](https://www.infradead.org/openconnect/licence.html), which allows this as long as we ship it as a separate library file. Our patch to it is published in this repository under LGPL 2.1.

## Key flows

### Opening a host

A host opens with one click, with or without a VPN. Most hosts connect directly. If you tied the host to a VPN and that VPN is down, the app connects it first and stops only when the gateway wants something from you.

```mermaid
sequenceDiagram
  actor You
  participant Tab as Host tab
  participant Sup as VPN supervisor
  participant GW as VPN gateway
  participant Srv as Server
  You->>Tab: Open a host
  alt No VPN on this host, the default
    Tab->>Srv: SSH directly
  else Host is tied to a VPN
    Tab->>Sup: Is this VPN up?
    opt VPN is down
      Sup->>GW: Sign in over port 443
      GW-->>You: Only the missing step, such as a one-time code
      You->>GW: Answer it
      GW-->>Sup: Connected
    end
    Sup-->>Tab: Ready
    Tab->>Srv: SSH through the VPN
  end
  Srv-->>You: Shell is open
```

### Keeping the VPN alive

A short network drop does not close the SSH tabs that use the VPN. They live on the app's own network stack, so they wait while the VPN reconnects with the same session.

```mermaid
stateDiagram-v2
  state "Off" as Off
  state "Signing in" as SignIn
  state "Connected" as Up
  state "Reconnecting" as Retry
  state "Needs sign-in" as Again
  [*] --> Off
  Off --> SignIn: Connect
  SignIn --> Up: Accepted
  SignIn --> Off: Refused
  Up --> Retry: Drop
  Retry --> Up: Resumed
  Retry --> Again: Session refused
  Up --> Again: Time limit reached
  Again --> Up: Signed in again
  Again --> Off: Dismissed
  Up --> Off: Disconnect
```

- **Drops:** OpenConnect retries for [300 seconds by default](https://www.infradead.org/openconnect/manual.html). We set a longer window and also retry at once after sleep or a network change.
- **Idle limit:** SSH keep-alive messages from open tabs count as traffic, so an idle terminal does not look idle to the gateway.
- **Server time limit:** the gateway can end a session after a fixed time, and no client can extend it. The app shows the time left and asks you to sign in again early.
- **After a new sign-in:** the internal address can change, which ends open SSH connections. The app reopens the tabs and can reattach a `tmux` session.
- **Tabs without a VPN:** they never wait for it. They use normal SSH keep-alive, reopen after a drop, and can reattach `tmux` the same way.

## Milestones

Each milestone ends with a check that anyone can run, and the next one starts only after it passes. The riskiest part, the VPN, comes right after the foundation.

```mermaid
flowchart TB
  M0["M0 Foundation"] -->|same commit runs on both machines| M1["M1 VPN proof"]
  M1 -->|SSH to an internal host without admin| M2["M2 SSH tabs"]
  M1 -.->|gateway refuses us| B["Plan B: SSH and SFTP over the company VPN client"]
  B -.-> M2
  M2 --> M3["M3 SFTP"]
  M2 --> M4["M4 VPN in the app"]
  M3 --> M5["M5 Desktop MVP"]
  M4 --> M5
  M5 -->|installs without an admin prompt| M6["M6 Android"]
  M6 --> M7["M7 iOS"]
```

If only the Windows library gives trouble in M1, OpenConnect can run inside WSL. The app then reaches it through SOCKS5.

| Milestone | What gets built | Done when |
| --- | --- | --- |
| M0 Foundation | Repository, pinned tools, CI, an empty app window | The same commit runs on Windows and on a Mac |
| M1 VPN proof | Patched OpenConnect, in-app network stack, a small command-line tester | An internal host answers SSH from a standard user account, first behind a test gateway, then behind a real one |
| M2 SSH tabs | Tabs, splits, keys, known hosts, jump hosts, reconnect, all without a VPN | A normal day of SSH work fits in it |
| M3 SFTP | Two-pane browser, transfer queue, resume | A large upload survives a cut connection and its checksum matches |
| M4 VPN in the app | Profiles, SSO, one-time codes, keep-alive, tied hosts, SOCKS5 and forwards | The computer sleeps and wakes, and an open SSH tab carries on |
| M5 Desktop MVP | Settings, theme, Windows installer, macOS app, updates | It installs on Windows with no administrator prompt |
| M6 Android | Same core, touch key bar, background service | A session through the VPN stays up with the screen off |
| M7 iOS | Same core, quick resume | You return from another app to a working shell |

The test gateway is [ocserv](https://gitlab.com/openconnect/ocserv), an open-source VPN server that speaks the AnyConnect protocol. It runs on Linux in CI, so every change is tested through a real tunnel without touching any company's gateway.

## Working on two machines

This repository is the only link between the Windows machine and the Mac. Pull before you start, push before you leave, and both stay the same.

```mermaid
flowchart LR
  L["Windows machine"] <-->|pull and push| G[("GitHub repo")]
  M["Mac"] <-->|pull and push| G
  G --> CI["GitHub Actions"]
  CI --> W["Windows release"]
  CI --> O["OpenConnect library for each system"]
  CI --> T["Tests through a test gateway"]
```

| Job | Where | Why |
| --- | --- | --- |
| Daily work and the Windows app | Windows machine | Real conditions: no administrator rights |
| macOS and iOS app | Mac | [Xcode runs only on macOS](https://v2.tauri.app/start/prerequisites/) |
| Android app | Mac first | One machine for both phone systems. Windows can follow, because Tauri's phone build tool [now copies files where Windows refuses links](https://github.com/tauri-apps/cargo-mobile2/blob/dev/CHANGELOG.md) |
| Windows release, OpenConnect library, tunnel tests | GitHub Actions | It has Microsoft's compiler, whose installer needs administrator rights |

### Rules that keep both machines equal

- Tool versions are pinned in the repository: `rust-toolchain.toml`, `Cargo.lock` and the JavaScript lock file.
- `.gitattributes` fixes line endings, so Windows and macOS do not rewrite each other's files.
- One short branch per feature, and `main` always builds.
- This repository is public, so host lists, VPN addresses and secrets never go into it. CI checks every push for leaked secrets.
- GitHub's standard build machines are [free for public repositories](https://docs.github.com/en/billing/concepts/product-billing/github-actions), so CI can build Windows, macOS and Linux on every change.

### Setup on Windows, without administrator rights

These steps are not tested end to end yet. M0 does that and corrects them here. [Scoop](https://scoop.sh) installs everything into your own user folder:

```powershell
scoop install git nodejs mingw-mstorsjo-llvm-ucrt rustup-gnu
rustup set default-host x86_64-pc-windows-gnullvm
rustup default stable
```

This route avoids Microsoft's compiler. Rust [supports it](https://doc.rust-lang.org/nightly/rustc/platform-support/windows-gnullvm.html), but Tauri tests mainly with Microsoft's compiler, so M0 proves it before we rely on it. If it fails, [cargo-xwin](https://github.com/rust-cross/cargo-xwin) can fetch Microsoft's libraries without an installer once you accept their license.

### Setup on a Mac

Install the full Xcode from the App Store for iOS, then:

```bash
brew install rustup node openconnect
```

### Repository layout

The folders below are the target. They appear as the milestones need them.

```text
apps/desktop/          Tauri app and screens, later also Android and iOS
crates/core/           sessions, profiles, events
crates/ssh/            SSH, SFTP, keys, known hosts
crates/vpn/            OpenConnect bridge and VPN supervisor
crates/netstack/       in-app TCP/IP and VPN DNS
crates/proxy/          SOCKS5 and port forwards
native/openconnect/    build scripts and our patch
docs/                  this plan, the wireframes and the system map
.github/workflows/     CI
```

## Risks

The gateway is the one risk that can change the plan, which is why M1 comes so early.

| Risk | What it would mean | Our answer |
| --- | --- | --- |
| A gateway refuses OpenConnect | No VPN inside the app for that gateway | Test it in M1. SSH and SFTP do not depend on it, so the app still works on top of the company's own VPN client |
| Company policy | A second VPN client may not be allowed, even if it works | Ask the IT team before the first sign-in with a company account |
| The compiler route without Microsoft's tools breaks Tauri | No Windows builds without administrator rights | Prove it in M0. Fall back to cargo-xwin or GitHub Actions |
| iOS pauses apps in the background | The system [may close a paused app's connections](https://developer.apple.com/library/archive/technotes/tn2277/_index.html) | Reconnect on return and reattach `tmux` |
| Terminal typing on phones | xterm.js still has open bugs with Android keyboards | Our own key bar and text field, tested first in M6 |
| Apple account | Free installs [expire after 7 days](https://developer.apple.com/support/compare-memberships/) | A paid Apple developer account before M7 |
| The app holds keys and VPN sessions | A leak would be serious | Secrets stay in the OS keychain, a changed host key blocks the connection, the proxy listens on 127.0.0.1 only, and CI checks every dependency |

## Open decision

Screens are planned in Svelte with TypeScript, and everything else in Rust. Screens in Rust are possible with Leptos, but they take longer because fewer ready-made parts exist.
