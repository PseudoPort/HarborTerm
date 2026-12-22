# OpenConnect for the app

The app loads OpenConnect as a separate library, and only when it connects to a VPN. Without it, everything else still works.

## Windows

`build-windows.ps1` builds `libopenconnect-5.dll` and puts it in `target\openconnect\bin`, together with the libraries it needs. It runs without administrator rights. The [setup in the build plan](../../docs/plan.md#setup-on-windows-without-administrator-rights) and `scoop install cmake ninja` give you the tools.

| File | What it is |
| --- | --- |
| `0001-windows-accept-a-pipe-as-the-tunnel.patch` | Our change to OpenConnect 9.21 |
| `windows-libs.sha256` | The MSYS2 packages with the other libraries, and their checksums |
| `licenses` | The license texts that some of those packages leave out |
| `config.h`, `sec_api/stdlib_s.h`, `CMakeLists.txt` | Replace OpenConnect's own configure step, which needs a Unix shell |

## Mac

`collect-macos.mjs` copies the library and everything it needs from Homebrew to `target/openconnect/bin`, so that the finished app works without Homebrew. `npm run package:macos` runs it by itself. Homebrew's files need at least the macOS that they were made for, and the app takes over that limit.

## Sources and licenses

- OpenConnect 9.21 comes from [infradead.org](https://www.infradead.org/openconnect/download.html). It is under LGPL 2.1, and so is our patch.
- The other libraries are ready-made packages from [MSYS2](https://packages.msys2.org) and [Homebrew](https://brew.sh), each under its own license. The finished app has a `licenses` folder with all texts and the places of the sources.
- Neither is stored in this repository. The Windows script downloads them and checks every file before it uses it.
