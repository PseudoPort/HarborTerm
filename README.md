# HarborTerm

HarborTerm is a terminal app for SSH and SFTP in tabs. It also has an OpenConnect VPN built in, which you switch on only when a host needs it.

> **Status: planning.** There is nothing to download yet. The [build plan](docs/plan.md) shows what gets built first.

![HarborTerm drawn as a harbor. SSH and SFTP tabs are boats. The dialer sends them straight to your servers, or through the VPN tunnel to a company network when a host asks for it.](docs/images/system-map.png)

## What it will do

- **SSH in tabs and splits**, with keys, known hosts, jump hosts and automatic reconnect.
- **SFTP in the same window**, with two panes, a transfer queue and resume after a drop.
- **A VPN that is optional.** SSH and SFTP work with no VPN at all. A host that needs one brings it up by itself.
- **No administrator rights.** VPN traffic stays inside the app, so Windows needs no driver and no extra network adapter.
- **The VPN for other programs too**, through a SOCKS5 proxy or a forwarded port on 127.0.0.1.

Windows and macOS come first, then Android and iOS.

## Wireframes

| Terminal with the VPN off | Direct and VPN hosts side by side |
| --- | --- |
| ![Three terminal panes on hosts that connect directly](docs/wireframes/1-terminal-vpn-off.png) | ![Two hosts through the VPN and one direct host in the same window](docs/wireframes/3-terminal-vpn-on.png) |

The other screens are in [docs/wireframes](docs/wireframes).

## Built with

Rust, [Tauri 2](https://v2.tauri.app), [russh](https://github.com/Eugeny/russh), [OpenConnect](https://www.infradead.org/openconnect/), [smoltcp](https://github.com/smoltcp-rs/smoltcp) and [xterm.js](https://xtermjs.org).

## License

HarborTerm is released under the [Apache License 2.0](LICENSE). OpenConnect is a separate library under LGPL 2.1.

HarborTerm is an independent project. Cisco and AnyConnect are trademarks of Cisco.
