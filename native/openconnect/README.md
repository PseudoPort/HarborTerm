# OpenConnect for the app

The app loads OpenConnect as a separate library, and only when it connects to a VPN. Without it, everything else still works.

## Our patches

Both systems build OpenConnect 9.21 with the same patches.

| File | What it changes |
| --- | --- |
| `0001-windows-accept-a-pipe-as-the-tunnel.patch` | The app can read and write the VPN packets itself on Windows |
| `0002-say-why-the-login-has-ended.patch` | The app gets to know the gateway's own reason when it ends a sign-in |

## Windows

`build-windows.ps1` builds `libopenconnect-5.dll` with our patches and puts it in `target\openconnect\bin`, together with the libraries it needs. It runs without administrator rights. The [setup in the build plan](../../docs/plan.md#setup-on-windows-without-administrator-rights) and `scoop install cmake ninja` give you the tools.

| File | What it is |
| --- | --- |
| `windows-libs.sha256` | The MSYS2 packages with the other libraries, and their checksums |
| `licenses` | The license texts that some of those packages leave out |
| `config.h`, `sec_api/stdlib_s.h`, `CMakeLists.txt` | Replace OpenConnect's own configure step, which needs a Unix shell |

## Mac

`build-macos.sh` builds the library with Apple's compiler. Everything else that it needs comes from Homebrew. `collect-macos.mjs` then puts all of it into `target/openconnect/bin`, so that the finished app works without Homebrew. `npm run package:macos` does both by itself. Homebrew's files need at least the macOS that they were made for, and the app takes over that limit.

## Sources and licenses

- OpenConnect 9.21 comes from [infradead.org](https://www.infradead.org/openconnect/download.html). It is under LGPL 2.1, and so are our patches.
- The other libraries are ready-made packages from [MSYS2](https://packages.msys2.org) and [Homebrew](https://brew.sh), each under its own license. The finished app has a `licenses` folder with all texts and the places of the sources.
- Neither is stored in this repository. The Windows script checks every file that it downloads before it uses it, and the Mac script does the same with OpenConnect.
