# HarborTerm

HarborTerm is a terminal app for SSH and SFTP in tabs. It also has an OpenConnect VPN built in, which comes on only when a host needs it.

> **Status: early development.** There is nothing to download yet. SSH works in tabs and splits, SFTP in two panes, and the VPN comes on when a host needs it, all when you run the app from the source. Packages for Windows and the Mac are [written but not released](docs/plan.md#the-desktop-app). The VPN has only met [our own test gateways](docs/plan.md#the-vpn-in-the-app) so far. The [build plan](docs/plan.md) shows what comes next.

![HarborTerm drawn as a harbor. SSH and SFTP tabs are boats. The dialer sends them straight to your servers, or through the VPN tunnel to the servers behind it.](docs/images/system-map.png)

## What it will do

- **SSH in tabs and splits**, with keys, known hosts, jump hosts and automatic reconnect.
- **A terminal on your own computer** next to them, in the same tabs and splits.
- **SFTP in the same window**, with two panes, a transfer queue and resume after a drop.
- **A VPN that is optional.** SSH and SFTP work with no VPN at all. The app works out by itself which hosts are behind one, so there is no route to choose.
- **No administrator rights.** VPN traffic stays inside the app, so Windows needs no driver and no extra network adapter.
- **The VPN for other programs too**, through a SOCKS5 proxy or a forwarded port on 127.0.0.1.

Windows and macOS come first, then Android and iOS.

## Wireframes

| Terminal with the VPN off | Direct and VPN hosts side by side |
| --- | --- |
| ![Three terminal panes on hosts that connect directly](docs/wireframes/1-terminal-vpn-off.png) | ![Two hosts through the VPN and one direct host in the same window](docs/wireframes/3-terminal-vpn-on.png) |

| Adding a host takes one address | The one time it asks about a VPN |
| --- | --- |
| ![A small window with one address field. A line under it says that the host goes through the Office VPN](docs/wireframes/10-add-a-host.png) | ![A host that does not answer, with a choice between two VPNs and another direct try](docs/wireframes/11-host-that-does-not-answer.png) |

The other screens are in [docs/wireframes](docs/wireframes).

## Run it from the source

Set up [Windows](docs/plan.md#setup-on-windows-without-administrator-rights) or a [Mac](docs/plan.md#setup-on-a-mac) first. Then, from this folder:

```bash
cd apps/desktop
npm install
npm run tauri dev
```

`cargo test` in this folder runs the tests. The plan says how to run [the one that uses the real window](docs/plan.md#ssh-tabs).

## Keys

| | Windows | Mac |
| --- | --- | --- |
| Find a host | Ctrl+Shift+K | Cmd+K |
| New terminal on this computer | Ctrl+Shift+N | Cmd+N |
| New tab, close a pane or tab | Ctrl+Shift+T, Ctrl+Shift+W | Cmd+T, Cmd+W |
| Next tab, previous tab | Ctrl+Tab, Ctrl+Shift+Tab | Ctrl+Tab, Ctrl+Shift+Tab |
| Split right, split down | Ctrl+Shift+D, Ctrl+Shift+E | Cmd+D, Cmd+Shift+D |
| Go to another pane | Ctrl+Shift+arrow | Cmd+Option+arrow |
| Copy, paste | Ctrl+Shift+C, Ctrl+Shift+V | Cmd+C, Cmd+V |
| Find in the terminal | Ctrl+Shift+F | Cmd+F |
| Larger, smaller, normal text | Ctrl with +, − or 0 | Cmd with +, − or 0 |
| Settings | Ctrl+, | Cmd+, |

On a Mac, the menu at the top has these keys as well, and Cmd+Shift+W closes the window. Ctrl with a letter goes to the shell. Only Ctrl+C copies instead, while a text is selected. Enter opens an ended or lost shell again. An ended one starts with an empty terminal. With no terminal open, the keys for a split open one on this computer.

In a list of files, Enter opens a folder and Backspace goes up. Shift selects a range, and Ctrl (Cmd on a Mac) selects one more.

## Built with

Rust, [Tauri 2](https://v2.tauri.app), [russh](https://github.com/Eugeny/russh), [OpenConnect](https://www.infradead.org/openconnect/), [smoltcp](https://github.com/smoltcp-rs/smoltcp) and [xterm.js](https://xtermjs.org).

## License

HarborTerm is released under the [Apache License 2.0](LICENSE). OpenConnect is a separate library under LGPL 2.1.

HarborTerm is an independent project. Cisco and AnyConnect are trademarks of Cisco.
