# Third-party notices

Terminal 3000 is licensed under the MIT license (see `LICENSE`). It depends on
the third-party crates listed below. The list covers the normal (non-dev,
non-build) dependency tree of the Windows build and is checked against
`Cargo.lock` whenever a dependency changes:

```
cargo tree --locked --target x86_64-pc-windows-msvc -e normal --prefix none --format "{p} | {l}"
```

Where a crate offers a choice of licenses, Terminal 3000 uses it under the MIT
license. `unicode-ident` additionally carries the Unicode-3.0 license for its
data tables; it is used only by procedural macros at build time and is not
linked into the executable.

`alacritty_terminal` is available under Apache-2.0 only; a binary release must
ship the Apache-2.0 license text and that crate's notices next to the
executable. The installer does: `scripts\build-installer.ps1` takes the license
files of every crate in the list from the crate's package and installs them
beside the program as `THIRD-PARTY-LICENSES.txt`, together with the license
texts of the Rust standard library. When the installer includes the console
host files of Windows Terminal (`conpty.dll`, `OpenConsole.exe`), their MIT
license text and the third-party notices of Windows Terminal, both from
`installer/licenses`, go into the same file. This file is installed beside it.

| Crate | Version | License |
|---|---|---|
| aho-corasick | 1.1.5 | Unlicense OR MIT |
| alacritty_terminal | 0.26.0 | Apache-2.0 |
| arrayvec | 0.7.9 | MIT OR Apache-2.0 |
| atomic-waker | 1.1.2 | Apache-2.0 OR MIT |
| base64 | 0.22.1 | MIT OR Apache-2.0 |
| bitflags | 2.13.2 | MIT OR Apache-2.0 |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 |
| concurrent-queue | 2.5.0 | Apache-2.0 OR MIT |
| crossbeam-utils | 0.8.23 | MIT OR Apache-2.0 |
| cursor-icon | 1.2.0 | MIT OR Apache-2.0 OR Zlib |
| fastrand | 2.5.0 | Apache-2.0 OR MIT |
| futures-io | 0.3.34 | MIT OR Apache-2.0 |
| home | 0.5.11 | MIT OR Apache-2.0 |
| itoa | 1.0.19 | MIT OR Apache-2.0 |
| libc | 0.2.192 | MIT OR Apache-2.0 |
| lock_api | 0.4.14 | MIT OR Apache-2.0 |
| log | 0.4.35 | MIT OR Apache-2.0 |
| memchr | 2.8.4 | Unlicense OR MIT |
| miow | 0.6.1 | MIT OR Apache-2.0 |
| parking_lot | 0.12.5 | MIT OR Apache-2.0 |
| parking_lot_core | 0.9.12 | MIT OR Apache-2.0 |
| pin-project-lite | 0.2.19 | Apache-2.0 OR MIT |
| piper | 0.2.5 | MIT OR Apache-2.0 |
| polling | 3.12.0 | Apache-2.0 OR MIT |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 |
| quote | 1.0.47 | MIT OR Apache-2.0 |
| regex-automata | 0.4.19 | MIT OR Apache-2.0 |
| regex-syntax | 0.8.12 | MIT OR Apache-2.0 |
| scopeguard | 1.2.0 | MIT OR Apache-2.0 |
| serde_core | 1.0.230 | MIT OR Apache-2.0 |
| serde_json | 1.0.157 | MIT OR Apache-2.0 |
| smallvec | 1.16.7 | MIT OR Apache-2.0 |
| syn | 2.0.119 | MIT OR Apache-2.0 |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| unicode-width | 0.2.3 | MIT OR Apache-2.0 |
| vte | 0.15.0 | Apache-2.0 OR MIT |
| windows | 0.101.0 | MIT OR Apache-2.0 |
| windows-collections | 0.101.0 | MIT OR Apache-2.0 |
| windows-core | 0.101.0 | MIT OR Apache-2.0 |
| windows-future | 0.101.0 | MIT OR Apache-2.0 |
| windows-implement | 0.101.0 | MIT OR Apache-2.0 |
| windows-interface | 0.101.0 | MIT OR Apache-2.0 |
| windows-link | 0.2.1, 0.101.0 | MIT OR Apache-2.0 |
| windows-numerics | 0.101.0 | MIT OR Apache-2.0 |
| windows-reference | 0.101.0 | MIT OR Apache-2.0 |
| windows-result | 0.101.0 | MIT OR Apache-2.0 |
| windows-strings | 0.101.0 | MIT OR Apache-2.0 |
| windows-sys | 0.59.0, 0.61.2, 0.101.0 | MIT OR Apache-2.0 |
| windows-targets | 0.52.6 | MIT OR Apache-2.0 |
| windows-threading | 0.101.0 | MIT OR Apache-2.0 |
| windows-time | 0.101.0 | MIT OR Apache-2.0 |
| windows_x86_64_msvc | 0.52.6 | MIT OR Apache-2.0 |
| zmij | 1.0.23 | MIT |

## Optional console host

`scripts/get-conpty.ps1` puts `conpty.dll` and `OpenConsole.exe` beside the
executable. Neither file is part of this repository. They come from the NuGet
package `Microsoft.Windows.Console.ConPTY` 1.25.261218001, built from
<https://github.com/microsoft/terminal>, which is under the MIT license. A
binary release that holds the two files must ship this notice:

```
Copyright (c) Microsoft Corporation. All rights reserved.

MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED *AS IS*, WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Code and data reproduced in the sources

### Windows Terminal (Microsoft) — text blending

`crates/t3k/src/render/blend.rs` and `crates/t3k/src/render/shaders.hlsl` use
the gamma ratio table and the contrast and alpha-correction formulas of
`src/renderer/atlas/dwrite_helpers.cpp` and `dwrite_helpers.hlsl` from
<https://github.com/microsoft/terminal>, which are under the MIT license:

```
Copyright (c) Microsoft Corporation. All rights reserved.

MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED *AS IS*, WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### Unicode data

`crates/t3k/src/render/presentation.rs` contains the ranges of the
`Emoji_Presentation` property (Unicode 17.0), and
`crates/t3k/src/render/boxdraw.rs` a table derived from the character names of
the Box Drawing block. Unicode data files are provided under the Unicode
License v3 (<https://www.unicode.org/license.txt>), Copyright ©
Unicode, Inc.
