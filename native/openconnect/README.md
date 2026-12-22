# OpenConnect for Windows

`build-windows.ps1` builds `libopenconnect-5.dll` and puts it in `target\openconnect\bin`, together with the libraries it needs. It runs without administrator rights. The [setup in the build plan](../../docs/plan.md#setup-on-windows-without-administrator-rights) and `scoop install cmake ninja` give you the tools.

The app loads the DLL only when it connects to a VPN. Without the DLL, everything else still works.

| File | What it is |
| --- | --- |
| `0001-windows-accept-a-pipe-as-the-tunnel.patch` | Our change to OpenConnect 9.21 |
| `windows-libs.sha256` | The MSYS2 packages with the other libraries, and their checksums |
| `config.h`, `sec_api/stdlib_s.h`, `CMakeLists.txt` | Replace OpenConnect's own configure step, which needs a Unix shell |

## Sources and licenses

- OpenConnect 9.21 comes from [infradead.org](https://www.infradead.org/openconnect/download.html). It is under LGPL 2.1, and so is our patch.
- The other libraries are ready-made packages from [MSYS2](https://packages.msys2.org), each under its own license.
- Neither is stored in this repository. The script downloads them and checks every file before it uses it.
