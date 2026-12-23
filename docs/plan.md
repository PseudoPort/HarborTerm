# HarborTerm build plan

HarborTerm is one app for SSH tabs, SFTP and, when you need it, the VPN. SSH and SFTP work with no VPN at all. The app works out by itself which hosts are behind a VPN, so there is no route to choose. It needs no administrator rights on Windows, because VPN traffic stays inside the app and never touches a Windows network adapter.

- **VPN, optional:** OpenConnect's library runs inside the app. It speaks Cisco AnyConnect, GlobalProtect, Fortinet, Pulse, Juniper, F5 and Array ([protocols](https://www.infradead.org/openconnect/protocols.html)).
- **App:** Tauri 2 with a Rust core, so the same code moves to Android and iOS after the desktop version.
- **Builds:** a Windows machine without administrator rights, a Mac, and GitHub Actions. This repository keeps them in step.
- **License:** Apache 2.0.
- **Biggest risk:** the VPN works against our own test gateway, but no company gateway has been tried yet. Milestone M1 settles that before the full screens are built.

![HarborTerm drawn as a harbor. SSH and SFTP tabs are boats. The dialer sends them straight to your servers, or through the VPN tunnel to the servers behind it.](images/system-map.png)

## Screens

The app is one window: tabs across the top, and a narrow menu for Terminal, Files, Hosts and VPN. These are wireframes, so the look can still change.

| Screen | What it settles |
| --- | --- |
| [Terminal, VPN off](wireframes/1-terminal-vpn-off.png) | Tabs and splits work with no VPN. Hosts that need one carry a small VPN tag |
| [Add a host](wireframes/10-add-a-host.png) | One address is enough. A line under it says which way the host opens, and why |
| [Opening a host that needs the VPN](wireframes/2-host-that-needs-the-vpn.png) | The app asks only for the missing step, such as a one-time code. Your other tabs keep working |
| [A host that does not answer](wireframes/11-host-that-does-not-answer.png) | The only time the app asks about a VPN, once per host |
| [Terminal, VPN on](wireframes/3-terminal-vpn-on.png) | Direct and VPN hosts sit side by side. The button at the top right shows the time left |
| [Files over SFTP](wireframes/4-files-over-sftp.png) | Two panes over the same SSH connection, and a queue that resumes after a drop |
| [Host editor](wireframes/5-host-editor.png) | Shows the route the app picked. A fixed route and a jump host sit under Advanced |
| [VPN panel](wireframes/6-vpn-panel.png) | The networks behind the VPN, keep-alive options, SOCKS5 and port forwards |
| Phones: [hosts](wireframes/7-android-hosts.png), [terminal](wireframes/8-android-terminal.png), [back after a break](wireframes/9-iphone-back-after-a-break.png) | A key bar for Esc, Ctrl and the arrows, and a quick return after iOS pauses the app |

## SSH tabs

SSH works in the app since M2, and it needs no VPN. These checks ran on Windows 11 against a small SSH server on the same computer.

| Check | Result |
| --- | --- |
| Sign-in with a password, a key file, a locked key file, or a password and a one-time code | Works |
| Host key of a new host | Shown first, and nothing is sent before you accept it |
| Host key that has changed | Stops the connection until you confirm that you know why |
| Jump hosts | Work, and each one has its own host key and sign-in |
| Splits and more tabs on one host | Share one sign-in. A host that allows one shell for each connection gets more connections |
| Opening an ended shell again | Clears the terminal. The old connection closed with its last shell, so this signs in again |
| Host that ends a session at once | The app tries once more with a connection of its own, then says that the host did it |
| Lost connection | Comes back by itself after 1, 2, 4, 8, 15 and then every 30 seconds, without a question |
| Saved password | Kept in the password store of the system, and forgotten when you say so |
| 100,000 lines of output | Drawn in about a second, with a debug build |
| On a Mac | The automatic tests pass. A terminal, a split and a saved password work in the app |
| OpenSSH servers, keys in an SSH agent, and copy and paste | Not tested yet |

New host keys go into HarborTerm's own list. It reads `~/.ssh/known_hosts` as well, but never writes to it.

One test uses the real window like a person would. It needs Windows and takes about 10 seconds:

```powershell
npm --prefix apps/desktop run build
cargo build -p harborterm-desktop -p harborterm-test-ssh-server --features tauri/custom-protocol --target-dir target/test-app
node tools/test-app/test.mjs
```

The app keeps its hosts in your user folder. Set `HARBORTERM_DATA` to use another folder.

## A terminal on this computer

"This computer" at the top of the host list opens a shell without a connection. Its tabs and splits work like the ones of a host. On a Mac it is your login shell in your home folder, and on Windows it is PowerShell.

| Check | Result |
| --- | --- |
| Opening one from the list, the start page, the menu and with Cmd+N, and splitting it | Works in the real window on a Mac |
| Started like from Finder, with no language and only the folders of the system | The login shell brings back your folders, and letters outside of English work |
| 100,000 lines of output | Drawn in about a second, with a debug build |
| Endless output | Ctrl+C stops it at once |
| Closing a terminal, loading the page again, and ending the app | No shell stays behind |
| A command that is only half typed when its terminal closes | Does not run |
| A program that goes on in the background after `exit` | Does not hold up the end of the shell |
| Windows | The automatic tests use a real PowerShell on GitHub Actions. Nobody has tried it by hand yet |

- **The end of a shell:** `exit` or Ctrl+D ends it. Enter then opens a new one, and a second Ctrl+D closes the terminal.
- **Phones:** iOS lets no app start a shell, so this stays a part of the desktop app.

## Files over SFTP

The Files view works since M3: your computer on the left, the host on the right, and the transfers below. It uses the SSH connection of an open terminal, so there is no second sign-in. These checks ran on a Mac against the small SSH server from this repository.

| Check | Result |
| --- | --- |
| 80 MB upload in the app, with the connection cut on the way | Goes on by itself from where it stopped, and the checksum matches |
| 60 MB upload and download in an automatic test, with the connection cut on the way | The same |
| Upload whose tab was closed halfway | Goes on from there when you upload the file again |
| Folder with 41 files | Arrives complete |
| File that is already there | Never replaced without a question |
| Pause, cancel, and a new folder | Work. Cancel also removes the half copy |
| `sftp-server` of OpenSSH, as macOS has it | Works in an automatic test |
| The Files view on Windows, and a real OpenSSH host | Not tested yet |

- **Half copies:** a file grows as `name.harborterm-part` and gets its real name at the end. A file with the real name is always complete.
- **Checksum:** the host runs `sha256sum` or `shasum`, and the app compares the result with its own. A host that has neither gets a check of the size. In a folder, only files that went on after a break get a checksum.
- **Lost connection:** the app tries again after 1, 2, 4, 8, 15 and then every 30 seconds, like a terminal.

## VPN without administrator rights

The VPN works as a normal user if the app handles the VPN packets itself. A usual VPN client creates a network adapter and changes routes, and Windows lets only administrators do that. OpenConnect documents the other way: [pass the packets to a program with its own small network stack](https://www.infradead.org/openconnect/nonroot.html).

HarborTerm is that program. SSH and SFTP tabs connect through the built-in stack. Other programs can use the VPN through a SOCKS5 proxy or a forwarded port on 127.0.0.1.

### Tested so far

The whole way works against a test gateway: sign-in, the tunnel, name lookup, and SSH to a host that this computer cannot reach without the VPN. All checks ran on Windows 11 as a standard user.

| Check | Result |
| --- | --- |
| Packets through a Windows pipe, read and written the way OpenConnect does it | 20,000 of 20,000 arrived intact in each direction |
| Pipe speed | About 6.8 Gbit/s |
| Local listener on 127.0.0.1, needed for SOCKS5 and port forwards | Works |
| OpenConnect's adapter call on a pipe | Refused by Windows, so OpenConnect needs a small patch |
| Sign-in to the test gateway, with a group and a password | Works |
| Networks and names behind the gateway | Arrive, and the app picks the route from them |
| SSH to an internal host, by name and by address | Works, and the host is out of reach without the VPN |
| 20 MB over SSH through the VPN | About 2 seconds on one computer, with a debug build |
| Wrong password, certificate, host key or name | Each one stops the connection |
| Sign-in to a company gateway | Not tested yet, the last job of M1 |

[Our patch](../native/openconnect/0001-windows-accept-a-pipe-as-the-tunnel.patch) changes two things in [OpenConnect's Windows tunnel code](https://gitlab.com/openconnect/openconnect/-/blob/master/tun-win32.c). It skips a call that only a network adapter understands, and it lets reading and writing wait separately.

To run these checks again, build the library and the test tool, then start the test. It needs WSL with `ocserv` and `python3`.

```powershell
native\openconnect\build-windows.ps1
cargo build -p harborterm-vpn-test --bins --examples
tools\test-gateway\test.ps1
```

On a Mac, where the library comes from Homebrew, `cargo test -p harborterm-vpn` signs in to a small gateway of our own. It also cuts the connection under an open stream, which has to carry on.

To try another gateway, run `cargo run -p harborterm-vpn-test -- vpn.example.com`. It asks for the password on the screen, and prints the networks and names behind that gateway. If the gateway wants a sign-in in the browser, it prints the address of that page.

### The VPN in the app

The VPN panel works since M4. A host behind a VPN switches it on by itself, and all tabs share one sign-in. These checks ran in the real window on a Mac, against the small gateway from this repository.

| Check | Result |
| --- | --- |
| Sign-in with a group, a password and a one-time code | Works |
| Sign-in on a web page, in your browser or in a window of the app | Works, and the page can do nothing in the app |
| Host that does not answer directly | The app asks once which VPN to try, and remembers it |
| VPN cut while a terminal is open | Comes back by itself, and what you typed in the meantime arrives |
| App held still for four and a half minutes without a network, like in a sleeping computer | The same terminal carries on within a second after the network is back |
| Gateway with a time limit | The app warns you first. After the new sign-in the terminal opens again |
| Gateway with a new certificate | Gets nothing until you accept it |
| Gateway that says no | The app shows the gateway's own reason and what you can do. It also shows the steps, without the address, the user name or the password, so you can send them to somebody |
| Gateway with several groups | The group that the gateway takes by default is picked for you, and you can take another |
| Gateway that hides the field for a one-time code from VPN programs | The app shows the field |
| Other programs through SOCKS5 or a forwarded port | Work, and the ports close with the VPN |
| Windows | The automatic tests with the real OpenConnect pass on GitHub Actions. The panel itself was not tried yet |
| A computer that really sleeps | Not tested yet |
| A company gateway | The Mac app signs in to an AnyConnect gateway of a company. SSH through it was not tried yet |

To try it on your own computer, start a host and a gateway in two terminals:

```bash
HARBORTERM_SSH_PASSWORD=one cargo run -p harborterm-test-ssh-server -- 2299
HARBORTERM_VPN_PASSWORD=two cargo run -p harborterm-test-vpn-gateway -- 4443 22=2299
```

Then add a VPN with the gateway `https://127.0.0.1:4443`, and open `tester@db1.corp.test`. The user name is `tester` in both places. `HARBORTERM_VPN_CODE=123456` adds a one-time code, `HARBORTERM_VPN_GROUPS=Staff,Admins` adds groups, `HARBORTERM_VPN_MINUTES=20` adds a time limit, and `HARBORTERM_VPN_WEB=browser` or `window` moves the sign-in to a web page.

### Limits of this mode

- Other programs do not enter the VPN on their own. They need the SOCKS5 proxy or a port forward, and this includes Remote Desktop.
- `ping` from a normal command prompt cannot reach internal hosts.
- A gateway that insists on Cisco's host scan may refuse the connection, because OpenConnect [does not support that scan on Windows](https://www.infradead.org/openconnect/platforms.html).
- A gateway that insists on a certificate of yours refuses the connection, because the app can not send one yet.
- The web sign-in of GlobalProtect does not work yet, because its last page hides the result where the app's window cannot see it. AnyConnect gateways do not have this problem.
- The app's own sign-in window stays empty when the computer does not trust the certificate of the sign-in page. It also forgets everything when it closes, so nothing about you stays on the disk.
- A whole-computer mode with a real adapter can come later, for machines where you have administrator rights.

## The desktop app

Settings, packages for both systems and updates are written since M5. These checks ran on a Mac with an Apple chip, except where noted.

| Check | Result |
| --- | --- |
| Light, dark and the look of the computer, text size, lines to keep | Change at once, and are still there after a restart |
| Mac app without Homebrew on the computer | Starts, signs in to our test gateway, and opens SSH through the VPN. It brings its own OpenConnect |
| Mac menu: our own entries except Previous Tab and the website, and Cmd+W with two panes, one pane and no tab | They do what they say. Cmd+W never closes the window |
| Update from one version to the next, with a VPN and a terminal open | The app logs out of the gateway, replaces itself and starts again with the same settings |
| Update with a changed package, or an old package that claims to be newer | Refused |
| Windows installer, on every push on GitHub Actions | Asks for no administrator. The app is installed for one user, opens, closes, and is removed again |
| Installer on a computer without administrator rights, and an update on Windows | Not tested yet |

- **Windows:** the installer puts the app into your own user folder, so Windows asks for no administrator. It is made on GitHub Actions.
- **Mac:** the app runs on Apple chips. It needs at least the macOS of the computer that packaged it, because the libraries come from Homebrew. GitHub Actions uses macOS 15 for that reason.
- **First start:** the packages have no paid certificate from Apple or Microsoft. A Mac opens a downloaded app only after you [allow it in the system settings](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac), and Windows [may show a warning](https://v2.tauri.app/distribute/sign/windows/).
- **Updates:** the app asks GitHub for a new version when it starts, unless you turn that off. It installs one only after you press the button. Every package needs a signature from the key of this project.

`npm run package:macos` in `apps/desktop` packages the Mac app. `npm run package:windows` makes the Windows installer, after `native\openconnect\build-windows.ps1`. Do not publish packages from your own computer, because they contain the names of your folders.

### Making a release

The first release needs a key. It stays with the owner of the repository, and a lost key means that installed apps can never update again.

1. Run `npm run tauri signer generate -- -w ~/.tauri/harborterm.key` in `apps/desktop`, and choose a password. Keep a copy of both in a safe place.
2. Save the content of `harborterm.key` on GitHub as the Actions secret `TAURI_SIGNING_PRIVATE_KEY`, and the password as `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
3. Put the content of `harborterm.key.pub` into `pubkey` in `apps/desktop/src-tauri/tauri.conf.json`. This one is public.

Then, for every release:

1. Run `npm version 0.1.0 --no-git-tag-version` in `apps/desktop` with the new version, and commit the change.
2. Push a tag with the same version, such as `v0.1.0`. GitHub Actions tests and packages the app, and writes a draft of the release.
3. Try the packages from the draft, and publish it. From then on, installed apps find the new version.

## Architecture

Every SSH and SFTP connection is opened by one part, the dialer. It goes straight to the server by default, and takes a VPN only when the server is behind one. [How the route is picked](#how-the-route-is-picked) explains how it knows. With the VPN off, the whole VPN part of the drawing is idle and everything else works as usual.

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
  D -->|only hosts behind a VPN| NET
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
| Local terminal | [portable-pty 0.9](https://docs.rs/portable-pty/0.9.0/portable_pty/) | From the WezTerm terminal, and one way for both Windows and macOS |
| SFTP | [russh-sftp 4.0](https://docs.rs/russh-sftp/4.0.0/russh_sftp/) | Shares the SSH connection |
| VPN protocol | [OpenConnect 9.21](https://www.infradead.org/openconnect/changelog.html) as a library | The only mature open client for AnyConnect; no complete Rust one was found |
| In-app network stack | [smoltcp 0.14](https://docs.rs/smoltcp/0.14.0/smoltcp/) | TCP/IP without a network adapter |
| Storage | SQLite for profiles, [OS keychain](https://docs.rs/keyring/4.2.0/keyring/) for secrets | Passwords and key passphrases never sit in our own files |

[Luma](https://github.com/LuminescentDev/Luma), an open-source client, already runs Tauri 2, russh and xterm.js on desktop and phones, so the base is proven. It has no VPN.

HarborTerm is released under Apache 2.0. OpenConnect is [LGPL 2.1](https://www.infradead.org/openconnect/licence.html), which allows this as long as we ship it as a separate library file. Our patch to it is published in this repository under LGPL 2.1.

## Key flows

### Opening a host

A host opens with one click, with or without a VPN. Most hosts connect directly. If the host is behind a VPN that is off, the app connects the VPN first and stops only when the gateway wants something from you.

```mermaid
sequenceDiagram
  actor You
  participant Tab as Host tab
  participant Sup as VPN supervisor
  participant GW as VPN gateway
  participant Srv as Server
  You->>Tab: Open a host
  alt Host is not behind a VPN
    Tab->>Srv: SSH directly
  else Host is behind a VPN
    Tab->>Sup: Is this VPN on?
    opt VPN is off and there is no direct answer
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

### How the route is picked

You add a host by its address and nothing else. Whether an address is behind a VPN depends on the network, not on the host, so the list is kept once, in the VPN profile. Every host uses it, also the ones you add later. [Windows](https://learn.microsoft.com/en-us/windows/security/operating-system-security/network-security/vpn/vpn-auto-trigger-profile) and [Apple](https://developer.apple.com/documentation/networkextension/neevaluateconnectionruleaction/connectifneeded) have the same kind of rule: a host name in the VPN's settings starts the VPN.

```mermaid
flowchart TB
  O["Open a host"] --> N{{"Is the address behind a VPN?"}}
  N -->|no| D["Connect directly"]
  N -->|yes| V{{"Is that VPN already on?"}}
  V -->|no| S{{"Does the host answer directly, with its saved key?"}}
  V -->|yes| T["Go through the VPN"]
  S -->|yes, you are in the office| D
  S -->|no| C["Connect the VPN"]
  C --> T
  D -->|no answer| Q["Ask once which VPN to try, then remember it"]
```

- **The list:** the networks and names behind a VPN. The gateway can send them at sign-in, and [OpenConnect already reads them](https://gitlab.com/openconnect/openconnect/-/blob/master/cstp.c). You can add your own.
- **In the office:** while the VPN is off, the app first tries the direct way for about one second. It goes that way only if the server shows its saved host key, and no password is sent before that. It remembers the result until the computer changes networks.
- **New hosts:** with no saved key to compare, a host in a VPN's network goes through the VPN, unless another host already showed that you are in the office.
- **Names:** on the way through the VPN, a name is looked up on the company's DNS server, inside the tunnel.
- **When the app cannot know:** some gateways send no list. If a host then does not answer, the app asks once which VPN to try, and adds the address to that VPN's list when it works.
- **By hand:** Advanced can fix a host to one route, for the rare case that two networks use the same addresses. The jump host is a separate setting and works together with a VPN.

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
| M1 VPN proof | Patched OpenConnect, in-app network stack, a small command-line tester that also prints the networks and names a gateway sends | An internal host answers SSH from a standard user account, first behind a test gateway, then behind a real one |
| M2 SSH tabs | Tabs, splits, keys, known hosts, jump hosts, reconnect, all without a VPN | A normal day of SSH work fits in it |
| M3 SFTP | Two-pane browser, transfer queue, resume | A large upload survives a cut connection and its checksum matches |
| M4 VPN in the app | Profiles, SSO, one-time codes, keep-alive, automatic routes, SOCKS5 and forwards | The computer sleeps and wakes, and an open SSH tab carries on |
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

[Scoop](https://scoop.sh) installs everything into your own user folder:

```powershell
scoop install git nodejs mingw-mstorsjo-llvm-ucrt rustup-gnu
rustup set default-host x86_64-pc-windows-gnullvm
```

Open a new terminal in this folder and install the Rust version that the repository pins:

```powershell
rustup toolchain install
```

This route avoids Microsoft's compiler. M0 proved it on Windows 11 as a standard user: the app builds, opens its window, and the screens talk to the Rust core. Rust [supports this route](https://doc.rust-lang.org/nightly/rustc/platform-support/windows-gnullvm.html), but Tauri tests mainly with Microsoft's compiler, so an update can still break it. If that happens, [cargo-xwin](https://github.com/rust-cross/cargo-xwin) can fetch Microsoft's libraries without an installer once you accept their license.

Without Microsoft's compiler the app needs `WebView2Loader.dll` next to `harborterm-desktop.exe`. The build puts it there, and somebody who packages the app this way has to add it to the installer. The installer from GitHub Actions does not need it.

### Setup on a Mac

Install the full Xcode from the App Store for iOS, then:

```bash
brew install rustup node openconnect
```

The tests of the VPN need our own OpenConnect. `native/openconnect/build-macos.sh` builds it in half a minute.

### Repository layout

The folders below are the target. They appear as the milestones need them.

```text
apps/desktop/          Tauri app and screens, later also Android and iOS
crates/core/           sessions, profiles, routes, events
crates/ssh/            SSH, SFTP, keys, known hosts
crates/store/          saved hosts, and passwords in the OS keychain
crates/test-ssh-server/ a small SSH server for the tests
crates/test-vpn-gateway/ a small VPN gateway for the tests
crates/vpn/            OpenConnect bridge and VPN supervisor
crates/vpn-test/       command-line check for a VPN gateway
crates/netstack/       in-app TCP/IP and VPN DNS
crates/proxy/          SOCKS5 and port forwards
native/openconnect/    build scripts and our patch
tools/test-gateway/    a VPN gateway in WSL, and the test that uses it
tools/test-app/        a test that uses the real window
tools/test-package/    tests that install or start the finished packages
tools/release/         tells installed apps about a new version
docs/                  this plan, the wireframes and the system map
.github/workflows/     CI
```

## Risks

The gateway is the one risk that can change the plan, which is why M1 comes so early.

| Risk | What it would mean | Our answer |
| --- | --- | --- |
| A gateway refuses OpenConnect | No VPN inside the app for that gateway | Test it in M1. SSH and SFTP do not depend on it, so the app still works on top of the company's own VPN client |
| The app picks the wrong route | A sign-in could reach a stranger's server that has the same address | The saved host key must match before any password is sent, and Advanced can fix the route |
| Company policy | A second VPN client may not be allowed, even if it works | Ask the IT team before the first sign-in with a company account |
| An update breaks the compiler route without Microsoft's tools | No Windows builds without administrator rights | It works since M0, and versions are pinned. Fall back to cargo-xwin or GitHub Actions |
| iOS pauses apps in the background | The system [may close a paused app's connections](https://developer.apple.com/library/archive/technotes/tn2277/_index.html) | Reconnect on return and reattach `tmux` |
| Terminal typing on phones | xterm.js still has open bugs with Android keyboards | Our own key bar and text field, tested first in M6 |
| The key for updates gets lost or stolen | Installed apps can never update again, or accept a stranger's version | Only the owner has it, with a password and a copy in a safe place |
| Apple account | Free installs [expire after 7 days](https://developer.apple.com/support/compare-memberships/) | A paid Apple developer account before M7 |
| The app holds keys and VPN sessions | A leak would be serious | Secrets stay in the OS keychain, a changed host key blocks the connection, the proxy listens on 127.0.0.1 only, and CI checks every dependency |

## Open decision

Screens are planned in Svelte with TypeScript, and everything else in Rust. Screens in Rust are possible with Leptos, but they take longer because fewer ready-made parts exist.
