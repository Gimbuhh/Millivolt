# Third-Party Notices

This repository references or packages the following third-party software and data.
All third-party licenses and attributions are tracked here.

## simple-nvidia-undervolt (v1.0.11)

- **Repository:** https://github.com/vuplea/simple-nvidia-undervolt
- **License:** MIT License
- **Copyright:** Copyright (c) 2026 vuplea
- **Usage in Millivolt:**
  - Invoked as a pinned, SHA-256-verified external sidecar binary (`simple-nvidia-undervolt.exe`, not committed to this repository).
  - The built-in vetted preset catalog in `crates/shared/src/presets.rs` is derived from upstream `profiles/profiles.json` (`v1.0.10`, unchanged in `v1.0.11`).
  - Sanity bounds in `crates/shared/src/bounds.rs` cite upstream plausibility limits in `src/TuneRequest.cs` and `src/NvApi.cs`.

```text
MIT License

Copyright (c) 2026 vuplea

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Intel PresentMon (v2.6.1)

- **Repository:** https://github.com/GameTechDev/PresentMon
- **License:** MIT License
- **Copyright:** Copyright (C) 2017-2026 Intel Corporation
- **Usage in Millivolt:**
  - `crates/telemetry` dynamically loads the `PresentMonAPI2.dll` deployed by the Intel PresentMon Service (`PresentMonSharedService`, >= `2.6.1`) and matches C ABI types/constants documented in `PresentMonAPI.h`.
  - `hw-service` runs the package's console program (`PresentMon-2.6.1-x64.exe`, hash-checked) for a game on a virtual display. Millivolt doesn't ship it.

```text
MIT License

Copyright (C) 2017-2026 Intel Corporation

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies
of the Software, and to permit persons to whom the Software is furnished to do
so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## PawnIO & PawnIO.Modules (v2.2.0 / v0.2.12)

- **Repositories:**
  - Driver installer: https://github.com/namazso/PawnIO.Setup
  - Signed hardware modules: https://github.com/namazso/PawnIO.Modules
- **Licenses:**
  - `PawnIO` driver ([GPL-2.0-or-later with the upstream linking exception](https://github.com/namazso/PawnIO#license)), installed externally as an official signed Windows kernel driver (`PawnIO_setup.exe`).
  - `PawnIO.Modules` (`AMDFamily17.bin`, `IntelMSR.bin`): GNU Lesser General Public License v2.1 or later (`LGPL-2.1-or-later`), Copyright (C) 2025 namazso `<admin@namazso.eu>`.
- **Usage in Millivolt:**
  - Signed `.bin` modules are never linked or compiled into Millivolt binaries; they are staged as external SHA-256-verified data blobs under `%ProgramData%\Millivolt\pawnio-modules\` and loaded at runtime into the official signed PawnIO driver via `DeviceIoControl`.
  - Millivolt's CPU register-decoding logic in `crates/hw-service/src/cpu_sensors.rs` is implemented independently in Rust from public AMD PPR (Family 17h–1Ah), Intel SDM Vol. 4, and Linux `k10temp` register specifications.
  - Full LGPL-2.1 license text and upstream module sources are available at https://github.com/namazso/PawnIO.Modules.

## GPUI (v0.3.0)

- **Repository:** https://github.com/zed-industries/gpui (crates `gpui`, `gpui_platform` and their `gpui_*` sub-crates, all `=0.3.0`)
- **License:** Apache License 2.0 (full text: https://www.apache.org/licenses/LICENSE-2.0)
- **Copyright:** Zed Industries, Inc. and GPUI contributors
- **Usage in Millivolt:** UI framework of the desktop app (`apps/desktop`, `millivolt.exe`), linked as a Cargo dependency. No GPUI source is copied into this repository; the UI code in `apps/desktop` is original.

## tray-icon (v0.27)

- **Repository:** https://github.com/tauri-apps/tray-icon
- **License:** MIT OR Apache-2.0
- **Usage in Millivolt:** System tray icon of the desktop app (`millivolt.exe`).

## minisign-verify (v0.3) and minisign (v0.11)

- **Repositories:** https://github.com/jedisct1/rust-minisign-verify, https://github.com/jedisct1/rust-minisign
- **License:** MIT, Copyright (c) 2019-2026 Frank Denis (`minisign` also Copyright (c) 2017 Daniel Rangel). In `minisign-verify`, `src/crypto/{blake2b,cryptoutil,curve25519,ed25519}.rs` derive from the rust-crypto project under the ISC license (Copyright (c) 2006-2009 Graydon Hoare, 2009-2013 Mozilla Foundation); `sha256.rs`, `sha512.rs` and `slh_dsa.rs` are MIT.
- **Usage in Millivolt:** `minisign-verify` checks the post-quantum SLH-DSA signature of `components-manifest.json` against the public keys compiled into `hw-service`. `minisign` is used only by the dev tool `tools/manifest-tool` and by unit tests (in-memory throwaway keys); it is not shipped.

## zip (v9)

- **Repository:** https://github.com/zip-rs/zip2
- **License:** MIT
- **Usage in Millivolt:** `hw-service` extracts the vetted PawnIO module files from the pinned, hash-checked `PawnIO.Modules` release archive (only the listed `.bin` members, each size- and hash-checked).

## wgpu and naga (v31.0.1), pollster (v0.4.0)

- **Repositories:** https://github.com/gfx-rs/wgpu (crates `wgpu`, `wgpu-core`, `wgpu-hal`, `wgpu-types`, `naga` and their `wgpu-*`/`naga-*` sub-crates, all `31.0.1`), https://github.com/zesterer/pollster
- **License:** MIT OR Apache-2.0 (wgpu, naga, pollster)
- **Copyright:** The gfx-rs developers; Joshua Barretto (pollster)
- **Usage in Millivolt:** The built-in Mode B benchmark and stress-test workload (`crates/bench-workload`, `millivolt-bench.exe`) renders and computes on the GPU through wgpu's DX12 (Vulkan fallback) backend, either in its own window or headless in background / Auto-tune mode, with shaders compiled from WGSL by naga and FXC (`d3dcompiler_47.dll`, part of Windows). No wgpu source is copied into this repository; the shaders and workload are original.
- **Transitive dependencies of the workload** (all permissive, linked as Cargo dependencies): `ash`, `gpu-allocator`, `renderdoc-sys`, `range-alloc`, `presser`, `profiling`, `half`, `bytemuck`, `arrayvec`, `bit-set`, `bit-vec`, `indexmap`, `hashbrown`, `parking_lot`, `smallvec`, `ordered-float` (MIT), `libm` (MIT), `zmij` (MIT) and the Microsoft `windows` crates are MIT and/or Apache-2.0; `spirv` and `codespan-reporting` are Apache-2.0; `libloading` is ISC; `foldhash` is Zlib; `zerocopy` is BSD-2-Clause OR Apache-2.0 OR MIT. The compressed Cold Current scene is read with `flate2` and `crc32fast` (MIT OR Apache-2.0), `miniz_oxide` (MIT OR Zlib OR Apache-2.0), `adler2` (0BSD OR MIT OR Apache-2.0) and `simd-adler32` (MIT); the window uses `raw-window-handle` (MIT OR Apache-2.0 OR Zlib). Versions are pinned in `Cargo.lock`.

## Stream Deck plugin

- The plugin bundles [@elgato/streamdeck and @streamdeck/core](https://github.com/elgatosf/streamdeck), @elgato/schemas, @elgato/utils, [ws](https://github.com/websockets/ws), [zod](https://github.com/colinhacks/zod) and [sdpi-components 4.0.1](https://github.com/GeekyEggo/sdpi-components). All use the MIT license. The plugin includes their copyright and license texts in `LICENSE.txt`.
- The property inspectors load the local copy of sdpi-components in `apps/streamdeck-plugin/vendor`. Its license is beside it. npm versions are pinned in `package-lock.json`. The Elgato CLI, esbuild and resvg are build tools only.

### Lit

The bundled sdpi-components includes [Lit](https://lit.dev/) packages lit-html 2.4.0, lit-element 3.2.2 and @lit/reactive-element 1.4.1. The plugin also includes this license in `LICENSE.txt`.

```text
BSD 3-Clause License

Copyright (c) 2017 Google LLC. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its
   contributors may be used to endorse or promote products derived from
   this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

## Glorp, Blorp and Plorp emotes

- **Source:** 7TV: [Glorp](https://7tv.app/emotes/01H16FA16G0005EZED5J0EY7KN) uploaded by nicowoes, [Blorp](https://7tv.app/emotes/01HRG09SR0000BKJ8Q2KW47BZG) and [Plorp](https://7tv.app/emotes/01HRG0AP28000BKJ8Q2KW47BZN) uploaded by pikoha.
- **License:** 7TV states no license for these pictures. They belong to their respective owners, and Millivolt's own license doesn't cover them.
- **Usage in Millivolt:** Resized to 48 px and shown beside the accent names in **Settings** and under **Voltage color** on the **Overlay** page (`apps/desktop/icons/accents/`).

## NSIS (v3.13) build tool only

- **Website:** https://nsis.sourceforge.io/
- **License:** zlib/libpng license (the installer stub and plug-ins; see https://nsis.sourceforge.io/License)
- **Usage in Millivolt:** Builds `Millivolt-Setup-v<version>.exe` from `installer/millivolt.nsi`. The NSIS stub, Modern UI and the bundled `nsExec` plug-in are part of every installer; the zlib license requires no attribution in the product but is recorded here.

- NSIS 3.13 uses the LZMA compression module under Common Public License 1.0 with the special linking exception in NSIS `COPYING`.

## Windows Rust dependencies

Generated by `tools/rust_notices.py` from the five application dependency trees.

| Crate | Version | Declared license |
| --- | --- | --- |
| [accesskit](https://crates.io/crates/accesskit/0.24.1) | v0.24.1 | MIT OR Apache-2.0 |
| [accesskit_consumer](https://crates.io/crates/accesskit_consumer/0.38.0) | v0.38.0 | MIT OR Apache-2.0 |
| [accesskit_windows](https://crates.io/crates/accesskit_windows/0.34.0) | v0.34.0 | MIT OR Apache-2.0 |
| [adler2](https://crates.io/crates/adler2/2.0.1) | v2.0.1 | 0BSD OR MIT OR Apache-2.0 |
| [aho-corasick](https://crates.io/crates/aho-corasick/1.1.5) | v1.1.5 | Unlicense OR MIT |
| [allocator-api2](https://crates.io/crates/allocator-api2/0.2.22) | v0.2.22 | MIT OR Apache-2.0 |
| [anstream](https://crates.io/crates/anstream/1.0.1) | v1.0.1 | MIT OR Apache-2.0 |
| [anstyle-parse](https://crates.io/crates/anstyle-parse/1.0.1) | v1.0.1 | MIT OR Apache-2.0 |
| [anstyle-query](https://crates.io/crates/anstyle-query/1.1.6) | v1.1.6 | MIT OR Apache-2.0 |
| [anstyle-wincon](https://crates.io/crates/anstyle-wincon/3.0.12) | v3.0.12 | MIT OR Apache-2.0 |
| [anstyle](https://crates.io/crates/anstyle/1.0.15) | v1.0.15 | MIT OR Apache-2.0 |
| [anyhow](https://crates.io/crates/anyhow/1.0.105) | v1.0.105 | MIT OR Apache-2.0 |
| [arrayref](https://crates.io/crates/arrayref/0.3.9) | v0.3.9 | BSD-2-Clause |
| [arrayvec](https://crates.io/crates/arrayvec/0.7.9) | v0.7.9 | MIT OR Apache-2.0 |
| [ash](https://crates.io/crates/ash/0.38.0+1.3.281) | v0.38.0+1.3.281 | MIT OR Apache-2.0 |
| [async-channel](https://crates.io/crates/async-channel/2.5.0) | v2.5.0 | Apache-2.0 OR MIT |
| [async-task](https://crates.io/crates/async-task/4.8.0) | v4.8.0 | Apache-2.0 OR MIT |
| [backtrace](https://crates.io/crates/backtrace/0.3.77) | v0.3.77 | MIT OR Apache-2.0 |
| [base64](https://crates.io/crates/base64/0.23.1) | v0.23.1 | MIT OR Apache-2.0 |
| [bit-set](https://crates.io/crates/bit-set/0.11.1) | v0.11.1 | Apache-2.0 OR MIT |
| [bit-vec](https://crates.io/crates/bit-vec/0.10.2) | v0.10.2 | Apache-2.0 OR MIT |
| [bit_field](https://crates.io/crates/bit_field/0.10.4) | v0.10.4 | MIT OR Apache-2.0 |
| [bitflags](https://crates.io/crates/bitflags/2.13.2) | v2.13.2 | MIT OR Apache-2.0 |
| [block-buffer](https://crates.io/crates/block-buffer/0.10.4) | v0.10.4 | MIT OR Apache-2.0 |
| [bumpalo](https://crates.io/crates/bumpalo/3.20.4) | v3.20.4 | MIT OR Apache-2.0 |
| [bytemuck](https://crates.io/crates/bytemuck/1.25.2) | v1.25.2 | Zlib OR Apache-2.0 OR MIT |
| [bytemuck_derive](https://crates.io/crates/bytemuck_derive/1.12.1) | v1.12.1 | (proc-macro) Zlib OR Apache-2.0 OR MIT |
| [byteorder-lite](https://crates.io/crates/byteorder-lite/0.1.0) | v0.1.0 | Unlicense OR MIT |
| [byteorder](https://crates.io/crates/byteorder/1.5.1) | v1.5.1 | Unlicense OR MIT |
| [bytes](https://crates.io/crates/bytes/1.12.2) | v1.12.2 | MIT |
| [cfg-if](https://crates.io/crates/cfg-if/1.0.5) | v1.0.5 | MIT OR Apache-2.0 |
| [clap](https://crates.io/crates/clap/4.6.10) | v4.6.10 | MIT OR Apache-2.0 |
| [clap_builder](https://crates.io/crates/clap_builder/4.6.10) | v4.6.10 | MIT OR Apache-2.0 |
| [clap_derive](https://crates.io/crates/clap_derive/4.6.9) | v4.6.9 | (proc-macro) MIT OR Apache-2.0 |
| [clap_lex](https://crates.io/crates/clap_lex/1.1.2) | v1.1.2 | MIT OR Apache-2.0 |
| [codespan-reporting](https://crates.io/crates/codespan-reporting/0.13.1) | v0.13.1 | Apache-2.0 |
| [color_quant](https://crates.io/crates/color_quant/1.1.0) | v1.1.0 | MIT |
| [colorchoice](https://crates.io/crates/colorchoice/1.0.6) | v1.0.6 | MIT OR Apache-2.0 |
| [concurrent-queue](https://crates.io/crates/concurrent-queue/2.5.0) | v2.5.0 | Apache-2.0 OR MIT |
| [convert_case](https://crates.io/crates/convert_case/0.10.0) | v0.10.0 | MIT |
| [cpufeatures](https://crates.io/crates/cpufeatures/0.2.17) | v0.2.17 | MIT OR Apache-2.0 |
| [crc32fast](https://crates.io/crates/crc32fast/1.5.6) | v1.5.6 | MIT OR Apache-2.0 |
| [crossbeam-channel](https://crates.io/crates/crossbeam-channel/0.5.17) | v0.5.17 | MIT OR Apache-2.0 |
| [crossbeam-deque](https://crates.io/crates/crossbeam-deque/0.8.8) | v0.8.8 | MIT OR Apache-2.0 |
| [crossbeam-epoch](https://crates.io/crates/crossbeam-epoch/0.9.21) | v0.9.21 | MIT OR Apache-2.0 |
| [crossbeam-utils](https://crates.io/crates/crossbeam-utils/0.8.23) | v0.8.23 | MIT OR Apache-2.0 |
| [crypto-common](https://crates.io/crates/crypto-common/0.1.7) | v0.1.7 | MIT OR Apache-2.0 |
| [data-encoding](https://crates.io/crates/data-encoding/2.11.1) | v2.11.1 | MIT |
| [data-url](https://crates.io/crates/data-url/0.3.2) | v0.3.2 | MIT OR Apache-2.0 |
| [deranged](https://crates.io/crates/deranged/0.5.9) | v0.5.9 | MIT OR Apache-2.0 |
| [derive_more-impl](https://crates.io/crates/derive_more-impl/2.1.1) | v2.1.1 | (proc-macro) MIT |
| [derive_more](https://crates.io/crates/derive_more/2.1.1) | v2.1.1 | MIT |
| [digest](https://crates.io/crates/digest/0.10.7) | v0.10.7 | MIT OR Apache-2.0 |
| [displaydoc](https://crates.io/crates/displaydoc/0.2.7) | v0.2.7 | (proc-macro) MIT OR Apache-2.0 |
| [document-features](https://crates.io/crates/document-features/0.2.12) | v0.2.12 | (proc-macro) MIT OR Apache-2.0 |
| [dpi](https://crates.io/crates/dpi/0.1.2) | v0.1.2 | Apache-2.0 AND MIT |
| [dunce](https://crates.io/crates/dunce/1.0.5) | v1.0.5 | CC0-1.0 OR MIT-0 OR Apache-2.0 |
| [dyn-clone](https://crates.io/crates/dyn-clone/1.0.20) | v1.0.20 | MIT OR Apache-2.0 |
| [either](https://crates.io/crates/either/1.19.0) | v1.19.0 | MIT OR Apache-2.0 |
| [enumn](https://crates.io/crates/enumn/0.1.14) | v0.1.14 | (proc-macro) MIT OR Apache-2.0 |
| [equivalent](https://crates.io/crates/equivalent/1.0.3) | v1.0.3 | Apache-2.0 OR MIT |
| [etagere](https://crates.io/crates/etagere/0.2.15) | v0.2.15 | MIT/Apache-2.0 |
| [euclid](https://crates.io/crates/euclid/0.22.14) | v0.22.14 | MIT OR Apache-2.0 |
| [event-listener-strategy](https://crates.io/crates/event-listener-strategy/0.5.4) | v0.5.4 | Apache-2.0 OR MIT |
| [event-listener](https://crates.io/crates/event-listener/5.4.2) | v5.4.2 | Apache-2.0 OR MIT |
| [exr](https://crates.io/crates/exr/1.74.3) | v1.74.3 | BSD-3-Clause |
| [fax](https://crates.io/crates/fax/0.2.7) | v0.2.7 | MIT |
| [fdeflate](https://crates.io/crates/fdeflate/0.3.7) | v0.3.7 | MIT OR Apache-2.0 |
| [flate2](https://crates.io/crates/flate2/1.1.11) | v1.1.11 | MIT OR Apache-2.0 |
| [float-cmp](https://crates.io/crates/float-cmp/0.9.0) | v0.9.0 | MIT |
| [flume](https://crates.io/crates/flume/0.12.0) | v0.12.0 | Apache-2.0/MIT |
| [foldhash](https://crates.io/crates/foldhash/0.2.0) | v0.2.0 | Zlib |
| [font-types](https://crates.io/crates/font-types/0.12.7) | v0.12.7 | MIT OR Apache-2.0 |
| [fontdb](https://crates.io/crates/fontdb/0.24.0) | v0.24.0 | MIT |
| [form_urlencoded](https://crates.io/crates/form_urlencoded/1.2.3) | v1.2.3 | MIT OR Apache-2.0 |
| [futures-channel](https://crates.io/crates/futures-channel/0.3.34) | v0.3.34 | MIT OR Apache-2.0 |
| [futures-core](https://crates.io/crates/futures-core/0.3.34) | v0.3.34 | MIT OR Apache-2.0 |
| [futures-executor](https://crates.io/crates/futures-executor/0.3.34) | v0.3.34 | MIT OR Apache-2.0 |
| [futures-io](https://crates.io/crates/futures-io/0.3.34) | v0.3.34 | MIT OR Apache-2.0 |
| [futures-macro](https://crates.io/crates/futures-macro/0.3.34) | v0.3.34 | (proc-macro) MIT OR Apache-2.0 |
| [futures-sink](https://crates.io/crates/futures-sink/0.3.34) | v0.3.34 | MIT OR Apache-2.0 |
| [futures-task](https://crates.io/crates/futures-task/0.3.34) | v0.3.34 | MIT OR Apache-2.0 |
| [futures-util](https://crates.io/crates/futures-util/0.3.34) | v0.3.34 | MIT OR Apache-2.0 |
| [futures](https://crates.io/crates/futures/0.3.34) | v0.3.34 | MIT OR Apache-2.0 |
| [generic-array](https://crates.io/crates/generic-array/0.14.7) | v0.14.7 | MIT |
| [getrandom](https://crates.io/crates/getrandom/0.3.4) | v0.3.4 | MIT OR Apache-2.0 |
| [getrandom](https://crates.io/crates/getrandom/0.4.3) | v0.4.3 | MIT OR Apache-2.0 |
| [gif](https://crates.io/crates/gif/0.14.2) | v0.14.2 | MIT OR Apache-2.0 |
| [gpu-allocator](https://crates.io/crates/gpu-allocator/0.28.0) | v0.28.0 | MIT OR Apache-2.0 |
| [gpui-macros](https://crates.io/crates/gpui-macros/0.3.0) | v0.3.0 | (proc-macro) Apache-2.0 |
| [gpui](https://crates.io/crates/gpui/0.3.0) | v0.3.0 | Apache-2.0 |
| [gpui_derive_refineable](https://crates.io/crates/gpui_derive_refineable/0.3.0) | v0.3.0 | (proc-macro) Apache-2.0 |
| [gpui_http_client](https://crates.io/crates/gpui_http_client/0.3.0) | v0.3.0 | Apache-2.0 |
| [gpui_platform](https://crates.io/crates/gpui_platform/0.3.0) | v0.3.0 | Apache-2.0 |
| [gpui_platform_windows](https://crates.io/crates/gpui_platform_windows/0.3.0) | v0.3.0 | Apache-2.0 |
| [gpui_refineable](https://crates.io/crates/gpui_refineable/0.3.0) | v0.3.0 | Apache-2.0 |
| [gpui_renderer_d3d11](https://crates.io/crates/gpui_renderer_d3d11/0.3.0) | v0.3.0 | Apache-2.0 |
| [gpui_scheduler](https://crates.io/crates/gpui_scheduler/0.3.0) | v0.3.0 | Apache-2.0 |
| [gpui_shared_string](https://crates.io/crates/gpui_shared_string/0.3.0) | v0.3.0 | Apache-2.0 |
| [gpui_sum_tree](https://crates.io/crates/gpui_sum_tree/0.3.0) | v0.3.0 | Apache-2.0 |
| [gpui_util](https://crates.io/crates/gpui_util/0.3.0) | v0.3.0 | Apache-2.0 |
| [half](https://crates.io/crates/half/2.7.1) | v2.7.1 | MIT OR Apache-2.0 |
| [harfrust](https://crates.io/crates/harfrust/0.12.0) | v0.12.0 | MIT |
| [hash32](https://crates.io/crates/hash32/0.3.1) | v0.3.1 | MIT OR Apache-2.0 |
| [hashbrown](https://crates.io/crates/hashbrown/0.16.1) | v0.16.1 | MIT OR Apache-2.0 |
| [hashbrown](https://crates.io/crates/hashbrown/0.17.2) | v0.17.2 | MIT OR Apache-2.0 |
| [heapless](https://crates.io/crates/heapless/0.9.4) | v0.9.4 | MIT OR Apache-2.0 |
| [heck](https://crates.io/crates/heck/0.5.0) | v0.5.0 | MIT OR Apache-2.0 |
| [http-body](https://crates.io/crates/http-body/1.1.0) | v1.1.0 | MIT |
| [http](https://crates.io/crates/http/1.6.0) | v1.6.0 | MIT OR Apache-2.0 |
| [httparse](https://crates.io/crates/httparse/1.10.1) | v1.10.1 | MIT OR Apache-2.0 |
| [icu_collections](https://crates.io/crates/icu_collections/2.4.0) | v2.4.0 | Unicode-3.0 |
| [icu_locale_core](https://crates.io/crates/icu_locale_core/2.4.0) | v2.4.0 | Unicode-3.0 |
| [icu_locale_fallback](https://crates.io/crates/icu_locale_fallback/2.4.0) | v2.4.0 | Unicode-3.0 |
| [icu_locale_fallback_data](https://crates.io/crates/icu_locale_fallback_data/2.4.0) | v2.4.0 | Unicode-3.0 |
| [icu_normalizer](https://crates.io/crates/icu_normalizer/2.4.0) | v2.4.0 | Unicode-3.0 |
| [icu_normalizer_data](https://crates.io/crates/icu_normalizer_data/2.4.0) | v2.4.0 | Unicode-3.0 |
| [icu_properties](https://crates.io/crates/icu_properties/2.4.0) | v2.4.0 | Unicode-3.0 |
| [icu_properties_data](https://crates.io/crates/icu_properties_data/2.4.0) | v2.4.0 | Unicode-3.0 |
| [icu_provider](https://crates.io/crates/icu_provider/2.4.0) | v2.4.0 | Unicode-3.0 |
| [icu_segmenter](https://crates.io/crates/icu_segmenter/2.4.0) | v2.4.0 | Unicode-3.0 |
| [icu_segmenter_data](https://crates.io/crates/icu_segmenter_data/2.4.0) | v2.4.0 | Unicode-3.0 |
| [idna](https://crates.io/crates/idna/1.1.0) | v1.1.0 | MIT OR Apache-2.0 |
| [idna_adapter](https://crates.io/crates/idna_adapter/1.2.2) | v1.2.2 | Apache-2.0 OR MIT |
| [image-webp](https://crates.io/crates/image-webp/0.2.5) | v0.2.5 | MIT OR Apache-2.0 |
| [image](https://crates.io/crates/image/0.25.10) | v0.25.10 | MIT OR Apache-2.0 |
| [imagesize](https://crates.io/crates/imagesize/0.15.0) | v0.15.0 | MIT |
| [indexmap](https://crates.io/crates/indexmap/2.14.2) | v2.14.2 | Apache-2.0 OR MIT |
| [inventory](https://crates.io/crates/inventory/0.3.25) | v0.3.25 | MIT OR Apache-2.0 |
| [is_terminal_polyfill](https://crates.io/crates/is_terminal_polyfill/1.70.2) | v1.70.2 | MIT OR Apache-2.0 |
| [itertools](https://crates.io/crates/itertools/0.14.0) | v0.14.0 | MIT OR Apache-2.0 |
| [itoa](https://crates.io/crates/itoa/1.0.19) | v1.0.19 | MIT OR Apache-2.0 |
| [jiff-core](https://crates.io/crates/jiff-core/0.1.8) | v0.1.8 | Unlicense OR MIT |
| [jiff-tzdb-platform](https://crates.io/crates/jiff-tzdb-platform/0.1.3) | v0.1.3 | Unlicense OR MIT |
| [jiff-tzdb](https://crates.io/crates/jiff-tzdb/0.1.10) | v0.1.10 | Unlicense OR MIT |
| [jiff](https://crates.io/crates/jiff/0.2.46) | v0.2.46 | Unlicense OR MIT |
| [keyboard-types](https://crates.io/crates/keyboard-types/0.8.3) | v0.8.3 | MIT OR Apache-2.0 |
| [kurbo](https://crates.io/crates/kurbo/0.13.1) | v0.13.1 | Apache-2.0 OR MIT |
| [lazy_static](https://crates.io/crates/lazy_static/1.5.1) | v1.5.1 | MIT OR Apache-2.0 |
| [lebe](https://crates.io/crates/lebe/0.5.3) | v0.5.3 | BSD-3-Clause |
| [libloading](https://crates.io/crates/libloading/0.8.9) | v0.8.9 | ISC |
| [libm](https://crates.io/crates/libm/0.2.16) | v0.2.16 | MIT |
| [litemap](https://crates.io/crates/litemap/0.8.3) | v0.8.3 | Unicode-3.0 |
| [litrs](https://crates.io/crates/litrs/1.1.0) | v1.1.0 | MIT OR Apache-2.0 |
| [lock_api](https://crates.io/crates/lock_api/0.4.14) | v0.4.14 | MIT OR Apache-2.0 |
| [log](https://crates.io/crates/log/0.4.35) | v0.4.35 | MIT OR Apache-2.0 |
| [lyon_geom](https://crates.io/crates/lyon_geom/1.0.20) | v1.0.20 | MIT OR Apache-2.0 |
| [lyon_path](https://crates.io/crates/lyon_path/1.0.19) | v1.0.19 | MIT OR Apache-2.0 |
| [macro_rules_attribute-proc_macro](https://crates.io/crates/macro_rules_attribute-proc_macro/0.2.3) | v0.2.3 | (proc-macro) Apache-2.0 OR MIT OR Zlib |
| [macro_rules_attribute](https://crates.io/crates/macro_rules_attribute/0.2.3) | v0.2.3 | Apache-2.0 OR MIT OR Zlib |
| [matchers](https://crates.io/crates/matchers/0.2.0) | v0.2.0 | MIT |
| [memchr](https://crates.io/crates/memchr/2.8.4) | v2.8.4 | Unlicense OR MIT |
| [memmap2](https://crates.io/crates/memmap2/0.9.12) | v0.9.12 | MIT OR Apache-2.0 |
| [minisign-verify](https://crates.io/crates/minisign-verify/0.3.2) | v0.3.2 | MIT |
| [miniz_oxide](https://crates.io/crates/miniz_oxide/0.8.9) | v0.8.9 | MIT OR Zlib OR Apache-2.0 |
| [miniz_oxide](https://crates.io/crates/miniz_oxide/0.9.1) | v0.9.1 | MIT OR Zlib OR Apache-2.0 |
| [mio](https://crates.io/crates/mio/1.2.5) | v1.2.5 | MIT |
| [moxcms](https://crates.io/crates/moxcms/0.8.1) | v0.8.1 | BSD-3-Clause OR Apache-2.0 |
| [muda](https://crates.io/crates/muda/0.22.2) | v0.22.2 | Apache-2.0 OR MIT |
| [multiversion-macros](https://crates.io/crates/multiversion-macros/0.8.1) | v0.8.1 | (proc-macro) MIT OR Apache-2.0 |
| [multiversion](https://crates.io/crates/multiversion/0.8.1) | v0.8.1 | MIT OR Apache-2.0 |
| [naga-types](https://crates.io/crates/naga-types/31.0.1) | v31.0.1 | MIT OR Apache-2.0 |
| [naga](https://crates.io/crates/naga/31.0.1) | v31.0.1 | MIT OR Apache-2.0 |
| [nu-ansi-term](https://crates.io/crates/nu-ansi-term/0.50.3) | v0.50.3 | MIT |
| [num-conv](https://crates.io/crates/num-conv/0.2.2) | v0.2.2 | MIT OR Apache-2.0 |
| [num-traits](https://crates.io/crates/num-traits/0.2.19) | v0.2.19 | MIT OR Apache-2.0 |
| [num_cpus](https://crates.io/crates/num_cpus/1.17.0) | v1.17.0 | MIT OR Apache-2.0 |
| [once_cell](https://crates.io/crates/once_cell/1.21.4) | v1.21.4 | MIT OR Apache-2.0 |
| [once_cell_polyfill](https://crates.io/crates/once_cell_polyfill/1.70.2) | v1.70.2 | MIT OR Apache-2.0 |
| [ordered-float](https://crates.io/crates/ordered-float/5.5.1) | v5.5.1 | MIT |
| [parking](https://crates.io/crates/parking/2.2.1) | v2.2.1 | Apache-2.0 OR MIT |
| [parking_lot](https://crates.io/crates/parking_lot/0.12.5) | v0.12.5 | MIT OR Apache-2.0 |
| [parking_lot_core](https://crates.io/crates/parking_lot_core/0.9.12) | v0.9.12 | MIT OR Apache-2.0 |
| [pastey](https://crates.io/crates/pastey/0.2.3) | v0.2.3 | (proc-macro) MIT OR Apache-2.0 |
| [percent-encoding](https://crates.io/crates/percent-encoding/2.3.2) | v2.3.2 | MIT OR Apache-2.0 |
| [pico-args](https://crates.io/crates/pico-args/0.5.0) | v0.5.0 | MIT |
| [pin-project-internal](https://crates.io/crates/pin-project-internal/1.2.0) | v1.2.0 | (proc-macro) Apache-2.0 OR MIT |
| [pin-project-lite](https://crates.io/crates/pin-project-lite/0.2.19) | v0.2.19 | Apache-2.0 OR MIT |
| [pin-project](https://crates.io/crates/pin-project/1.2.0) | v1.2.0 | Apache-2.0 OR MIT |
| [png](https://crates.io/crates/png/0.18.1) | v0.18.1 | MIT OR Apache-2.0 |
| [pollster](https://crates.io/crates/pollster/0.4.0) | v0.4.0 | Apache-2.0/MIT |
| [polycool](https://crates.io/crates/polycool/0.4.0) | v0.4.0 | MIT OR Apache-2.0 |
| [potential_utf](https://crates.io/crates/potential_utf/0.1.6) | v0.1.6 | Unicode-3.0 |
| [powerfmt](https://crates.io/crates/powerfmt/0.2.1) | v0.2.1 | MIT OR Apache-2.0 |
| [ppv-lite86](https://crates.io/crates/ppv-lite86/0.2.21) | v0.2.21 | MIT OR Apache-2.0 |
| [presser](https://crates.io/crates/presser/0.3.1) | v0.3.1 | MIT OR Apache-2.0 |
| [proc-macro2](https://crates.io/crates/proc-macro2/1.0.107) | v1.0.107 | MIT OR Apache-2.0 |
| [profiling-procmacros](https://crates.io/crates/profiling-procmacros/1.0.18) | v1.0.18 | (proc-macro) MIT OR Apache-2.0 |
| [profiling](https://crates.io/crates/profiling/1.0.18) | v1.0.18 | MIT OR Apache-2.0 |
| [pxfm](https://crates.io/crates/pxfm/0.1.30) | v0.1.30 | BSD-3-Clause OR Apache-2.0 |
| [qoi](https://crates.io/crates/qoi/0.4.1) | v0.4.1 | MIT/Apache-2.0 |
| [quick-error](https://crates.io/crates/quick-error/2.0.1) | v2.0.1 | MIT/Apache-2.0 |
| [quote](https://crates.io/crates/quote/1.0.47) | v1.0.47 | MIT OR Apache-2.0 |
| [rand](https://crates.io/crates/rand/0.9.5) | v0.9.5 | MIT OR Apache-2.0 |
| [rand_chacha](https://crates.io/crates/rand_chacha/0.9.0) | v0.9.0 | MIT OR Apache-2.0 |
| [rand_core](https://crates.io/crates/rand_core/0.9.5) | v0.9.5 | MIT OR Apache-2.0 |
| [range-alloc](https://crates.io/crates/range-alloc/0.1.5) | v0.1.5 | MIT OR Apache-2.0 |
| [raw-window-handle](https://crates.io/crates/raw-window-handle/0.6.2) | v0.6.2 | MIT OR Apache-2.0 OR Zlib |
| [rayon-core](https://crates.io/crates/rayon-core/1.13.0) | v1.13.0 | MIT OR Apache-2.0 |
| [rayon](https://crates.io/crates/rayon/1.12.0) | v1.12.0 | MIT OR Apache-2.0 |
| [read-fonts](https://crates.io/crates/read-fonts/0.41.0) | v0.41.0 | MIT OR Apache-2.0 |
| [ref-cast-impl](https://crates.io/crates/ref-cast-impl/1.0.27) | v1.0.27 | (proc-macro) MIT OR Apache-2.0 |
| [ref-cast](https://crates.io/crates/ref-cast/1.0.27) | v1.0.27 | MIT OR Apache-2.0 |
| [regex-automata](https://crates.io/crates/regex-automata/0.4.19) | v0.4.19 | MIT OR Apache-2.0 |
| [regex-syntax](https://crates.io/crates/regex-syntax/0.8.12) | v0.8.12 | MIT OR Apache-2.0 |
| [regex](https://crates.io/crates/regex/1.13.2) | v1.13.2 | MIT OR Apache-2.0 |
| [renderdoc-sys](https://crates.io/crates/renderdoc-sys/1.1.0) | v1.1.0 | MIT OR Apache-2.0 |
| [resvg](https://crates.io/crates/resvg/0.49.0) | v0.49.0 | Apache-2.0 OR MIT |
| [rgb](https://crates.io/crates/rgb/0.8.53) | v0.8.53 | MIT |
| [roxmltree](https://crates.io/crates/roxmltree/0.21.2) | v0.21.2 | MIT OR Apache-2.0 |
| [rustc-demangle](https://crates.io/crates/rustc-demangle/0.1.28) | v0.1.28 | MIT/Apache-2.0 |
| [rustc-hash](https://crates.io/crates/rustc-hash/1.1.0) | v1.1.0 | Apache-2.0/MIT |
| [rustc-hash](https://crates.io/crates/rustc-hash/2.1.4) | v2.1.4 | Apache-2.0 OR MIT |
| [ryu](https://crates.io/crates/ryu/1.0.23) | v1.0.23 | Apache-2.0 OR BSL-1.0 |
| [schemars](https://crates.io/crates/schemars/1.2.3) | v1.2.3 | MIT |
| [schemars_derive](https://crates.io/crates/schemars_derive/1.2.3) | v1.2.3 | (proc-macro) MIT |
| [scopeguard](https://crates.io/crates/scopeguard/1.2.0) | v1.2.0 | MIT OR Apache-2.0 |
| [seahash](https://crates.io/crates/seahash/4.1.0) | v4.1.0 | MIT |
| [serde](https://crates.io/crates/serde/1.0.229) | v1.0.229 | MIT OR Apache-2.0 |
| [serde_core](https://crates.io/crates/serde_core/1.0.229) | v1.0.229 | MIT OR Apache-2.0 |
| [serde_derive](https://crates.io/crates/serde_derive/1.0.229) | v1.0.229 | (proc-macro) MIT OR Apache-2.0 |
| [serde_derive_internals](https://crates.io/crates/serde_derive_internals/0.30.0) | v0.30.0 | MIT OR Apache-2.0 |
| [serde_json](https://crates.io/crates/serde_json/1.0.157) | v1.0.157 | MIT OR Apache-2.0 |
| [serde_urlencoded](https://crates.io/crates/serde_urlencoded/0.7.1) | v0.7.1 | MIT/Apache-2.0 |
| [sha1](https://crates.io/crates/sha1/0.10.7) | v0.10.7 | MIT OR Apache-2.0 |
| [sha1_smol](https://crates.io/crates/sha1_smol/1.0.1) | v1.0.1 | BSD-3-Clause |
| [sha2](https://crates.io/crates/sha2/0.10.9) | v0.10.9 | MIT OR Apache-2.0 |
| [sharded-slab](https://crates.io/crates/sharded-slab/0.1.7) | v0.1.7 | MIT |
| [simd-adler32](https://crates.io/crates/simd-adler32/0.3.10) | v0.3.10 | MIT |
| [simplecss](https://crates.io/crates/simplecss/0.2.2) | v0.2.2 | Apache-2.0 OR MIT |
| [siphasher](https://crates.io/crates/siphasher/1.0.4) | v1.0.4 | MIT OR Apache-2.0 |
| [skrifa](https://crates.io/crates/skrifa/0.44.0) | v0.44.0 | MIT OR Apache-2.0 |
| [slab](https://crates.io/crates/slab/0.4.12) | v0.4.12 | MIT |
| [slotmap](https://crates.io/crates/slotmap/1.1.1) | v1.1.1 | Zlib |
| [smallvec](https://crates.io/crates/smallvec/1.16.6) | v1.16.6 | MIT OR Apache-2.0 |
| [smol_str](https://crates.io/crates/smol_str/0.3.7) | v0.3.7 | MIT OR Apache-2.0 |
| [socket2](https://crates.io/crates/socket2/0.6.5) | v0.6.5 | MIT OR Apache-2.0 |
| [spin](https://crates.io/crates/spin/0.10.1) | v0.10.1 | MIT |
| [spin](https://crates.io/crates/spin/0.9.9) | v0.9.9 | MIT |
| [spirv](https://crates.io/crates/spirv/0.4.0+sdk-1.4.341.0) | v0.4.0+sdk-1.4.341.0 | Apache-2.0 |
| [stable_deref_trait](https://crates.io/crates/stable_deref_trait/1.2.1) | v1.2.1 | MIT OR Apache-2.0 |
| [static_assertions](https://crates.io/crates/static_assertions/1.1.0) | v1.1.0 | MIT OR Apache-2.0 |
| [strict-num](https://crates.io/crates/strict-num/0.1.1) | v0.1.1 | MIT |
| [strsim](https://crates.io/crates/strsim/0.11.1) | v0.11.1 | MIT |
| [strum](https://crates.io/crates/strum/0.28.0) | v0.28.0 | MIT |
| [strum_macros](https://crates.io/crates/strum_macros/0.28.0) | v0.28.0 | (proc-macro) MIT |
| [subtle](https://crates.io/crates/subtle/2.6.1) | v2.6.1 | BSD-3-Clause |
| [svg_fmt](https://crates.io/crates/svg_fmt/0.4.5) | v0.4.5 | MIT/Apache-2.0 |
| [svgtypes](https://crates.io/crates/svgtypes/0.16.2) | v0.16.2 | Apache-2.0 OR MIT |
| [symlink](https://crates.io/crates/symlink/0.1.0) | v0.1.0 | MIT/Apache-2.0 |
| [syn](https://crates.io/crates/syn/2.0.119) | v2.0.119 | MIT OR Apache-2.0 |
| [syn](https://crates.io/crates/syn/3.0.10) | v3.0.10 | MIT OR Apache-2.0 |
| [synstructure](https://crates.io/crates/synstructure/0.14.0) | v0.14.0 | MIT |
| [taffy](https://crates.io/crates/taffy/0.16.1) | v0.16.1 | MIT |
| [target-features](https://crates.io/crates/target-features/0.1.6) | v0.1.6 | MIT OR Apache-2.0 |
| [thiserror-impl](https://crates.io/crates/thiserror-impl/2.0.21) | v2.0.21 | (proc-macro) MIT OR Apache-2.0 |
| [thiserror](https://crates.io/crates/thiserror/2.0.21) | v2.0.21 | MIT OR Apache-2.0 |
| [thread_local](https://crates.io/crates/thread_local/1.1.10) | v1.1.10 | MIT OR Apache-2.0 |
| [tiff](https://crates.io/crates/tiff/0.11.3) | v0.11.3 | MIT |
| [time-core](https://crates.io/crates/time-core/0.1.9) | v0.1.9 | MIT OR Apache-2.0 |
| [time](https://crates.io/crates/time/0.3.55) | v0.3.55 | MIT OR Apache-2.0 |
| [tiny-skia-path](https://crates.io/crates/tiny-skia-path/0.12.0) | v0.12.0 | BSD-3-Clause |
| [tiny-skia](https://crates.io/crates/tiny-skia/0.12.0) | v0.12.0 | BSD-3-Clause |
| [tinystr](https://crates.io/crates/tinystr/0.8.5) | v0.8.5 | Unicode-3.0 |
| [tinyvec](https://crates.io/crates/tinyvec/1.13.3) | v1.13.3 | Zlib OR Apache-2.0 OR MIT |
| [tokio-macros](https://crates.io/crates/tokio-macros/2.7.2) | v2.7.2 | (proc-macro) MIT |
| [tokio-tungstenite](https://crates.io/crates/tokio-tungstenite/0.26.2) | v0.26.2 | MIT |
| [tokio](https://crates.io/crates/tokio/1.54.1) | v1.54.1 | MIT |
| [tracing-appender](https://crates.io/crates/tracing-appender/0.2.5) | v0.2.5 | MIT |
| [tracing-attributes](https://crates.io/crates/tracing-attributes/0.1.31) | v0.1.31 | (proc-macro) MIT |
| [tracing-core](https://crates.io/crates/tracing-core/0.1.36) | v0.1.36 | MIT |
| [tracing-log](https://crates.io/crates/tracing-log/0.2.0) | v0.2.0 | MIT |
| [tracing-subscriber](https://crates.io/crates/tracing-subscriber/0.3.23) | v0.3.23 | MIT |
| [tracing](https://crates.io/crates/tracing/0.1.44) | v0.1.44 | MIT |
| [tray-icon](https://crates.io/crates/tray-icon/0.27.0) | v0.27.0 | MIT OR Apache-2.0 |
| [ttf-parser](https://crates.io/crates/ttf-parser/0.25.1) | v0.25.1 | MIT OR Apache-2.0 |
| [tungstenite](https://crates.io/crates/tungstenite/0.26.2) | v0.26.2 | MIT OR Apache-2.0 |
| [typed-path](https://crates.io/crates/typed-path/0.12.4) | v0.12.4 | MIT OR Apache-2.0 |
| [typenum](https://crates.io/crates/typenum/1.20.1) | v1.20.1 | MIT OR Apache-2.0 |
| [unicode-bidi](https://crates.io/crates/unicode-bidi/0.3.18) | v0.3.18 | MIT OR Apache-2.0 |
| [unicode-ident](https://crates.io/crates/unicode-ident/1.0.27) | v1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| [unicode-script](https://crates.io/crates/unicode-script/0.5.9) | v0.5.9 | MIT OR Apache-2.0 |
| [unicode-segmentation](https://crates.io/crates/unicode-segmentation/1.13.3) | v1.13.3 | MIT OR Apache-2.0 |
| [unicode-vo](https://crates.io/crates/unicode-vo/0.1.0) | v0.1.0 | MIT/Apache-2.0 |
| [unicode-width](https://crates.io/crates/unicode-width/0.2.3) | v0.2.3 | MIT OR Apache-2.0 |
| [url](https://crates.io/crates/url/2.5.9) | v2.5.9 | MIT OR Apache-2.0 |
| [usvg](https://crates.io/crates/usvg/0.49.0) | v0.49.0 | Apache-2.0 OR MIT |
| [utf-8](https://crates.io/crates/utf-8/0.7.6) | v0.7.6 | MIT OR Apache-2.0 |
| [utf8_iter](https://crates.io/crates/utf8_iter/1.1.0) | v1.1.0 | Apache-2.0 OR MIT |
| [utf8parse](https://crates.io/crates/utf8parse/0.2.2) | v0.2.2 | Apache-2.0 OR MIT |
| [utf_types](https://crates.io/crates/utf_types/1.0.0) | v1.0.0 | Apache-2.0 OR MIT |
| [uuid](https://crates.io/crates/uuid/1.29.3) | v1.29.3 | Apache-2.0 OR MIT |
| [waker-fn](https://crates.io/crates/waker-fn/1.2.0) | v1.2.0 | Apache-2.0 OR MIT |
| [web-time](https://crates.io/crates/web-time/1.1.0) | v1.1.0 | MIT OR Apache-2.0 |
| [weezl](https://crates.io/crates/weezl/0.1.12) | v0.1.12 | MIT OR Apache-2.0 |
| [wgpu-core-deps-windows](https://crates.io/crates/wgpu-core-deps-windows/31.0.1) | v31.0.1 | MIT OR Apache-2.0 |
| [wgpu-core](https://crates.io/crates/wgpu-core/31.0.1) | v31.0.1 | MIT OR Apache-2.0 |
| [wgpu-hal](https://crates.io/crates/wgpu-hal/31.0.1) | v31.0.1 | MIT OR Apache-2.0 |
| [wgpu-naga-bridge](https://crates.io/crates/wgpu-naga-bridge/31.0.1) | v31.0.1 | MIT OR Apache-2.0 |
| [wgpu-sync](https://crates.io/crates/wgpu-sync/31.0.1) | v31.0.1 | MIT OR Apache-2.0 |
| [wgpu-types](https://crates.io/crates/wgpu-types/31.0.1) | v31.0.1 | MIT OR Apache-2.0 |
| [wgpu](https://crates.io/crates/wgpu/31.0.1) | v31.0.1 | MIT OR Apache-2.0 |
| [which](https://crates.io/crates/which/8.0.7) | v8.0.7 | MIT |
| [windows-collections](https://crates.io/crates/windows-collections/0.3.2) | v0.3.2 | MIT OR Apache-2.0 |
| [windows-core](https://crates.io/crates/windows-core/0.58.0) | v0.58.0 | MIT OR Apache-2.0 |
| [windows-core](https://crates.io/crates/windows-core/0.62.2) | v0.62.2 | MIT OR Apache-2.0 |
| [windows-future](https://crates.io/crates/windows-future/0.3.2) | v0.3.2 | MIT OR Apache-2.0 |
| [windows-implement](https://crates.io/crates/windows-implement/0.58.0) | v0.58.0 | (proc-macro) MIT OR Apache-2.0 |
| [windows-implement](https://crates.io/crates/windows-implement/0.60.2) | v0.60.2 | (proc-macro) MIT OR Apache-2.0 |
| [windows-interface](https://crates.io/crates/windows-interface/0.58.0) | v0.58.0 | (proc-macro) MIT OR Apache-2.0 |
| [windows-interface](https://crates.io/crates/windows-interface/0.59.3) | v0.59.3 | (proc-macro) MIT OR Apache-2.0 |
| [windows-link](https://crates.io/crates/windows-link/0.101.0) | v0.101.0 | MIT OR Apache-2.0 |
| [windows-link](https://crates.io/crates/windows-link/0.2.1) | v0.2.1 | MIT OR Apache-2.0 |
| [windows-numerics](https://crates.io/crates/windows-numerics/0.3.1) | v0.3.1 | MIT OR Apache-2.0 |
| [windows-registry](https://crates.io/crates/windows-registry/0.6.1) | v0.6.1 | MIT OR Apache-2.0 |
| [windows-result](https://crates.io/crates/windows-result/0.2.0) | v0.2.0 | MIT OR Apache-2.0 |
| [windows-result](https://crates.io/crates/windows-result/0.4.1) | v0.4.1 | MIT OR Apache-2.0 |
| [windows-strings](https://crates.io/crates/windows-strings/0.1.0) | v0.1.0 | MIT OR Apache-2.0 |
| [windows-strings](https://crates.io/crates/windows-strings/0.5.1) | v0.5.1 | MIT OR Apache-2.0 |
| [windows-sys](https://crates.io/crates/windows-sys/0.101.0) | v0.101.0 | MIT OR Apache-2.0 |
| [windows-sys](https://crates.io/crates/windows-sys/0.61.2) | v0.61.2 | MIT OR Apache-2.0 |
| [windows-targets](https://crates.io/crates/windows-targets/0.52.6) | v0.52.6 | MIT OR Apache-2.0 |
| [windows-threading](https://crates.io/crates/windows-threading/0.2.1) | v0.2.1 | MIT OR Apache-2.0 |
| [windows](https://crates.io/crates/windows/0.58.0) | v0.58.0 | MIT OR Apache-2.0 |
| [windows](https://crates.io/crates/windows/0.62.2) | v0.62.2 | MIT OR Apache-2.0 |
| [windows_x86_64_msvc](https://crates.io/crates/windows_x86_64_msvc/0.52.6) | v0.52.6 | MIT OR Apache-2.0 |
| [writeable](https://crates.io/crates/writeable/0.6.4) | v0.6.4 | Unicode-3.0 |
| [xmlwriter](https://crates.io/crates/xmlwriter/0.1.0) | v0.1.0 | MIT |
| [yoke-derive](https://crates.io/crates/yoke-derive/0.8.4) | v0.8.4 | (proc-macro) Unicode-3.0 |
| [yoke](https://crates.io/crates/yoke/0.8.4) | v0.8.4 | Unicode-3.0 |
| [zerocopy-derive](https://crates.io/crates/zerocopy-derive/0.8.66) | v0.8.66 | (proc-macro) BSD-2-Clause OR Apache-2.0 OR MIT |
| [zerocopy](https://crates.io/crates/zerocopy/0.8.66) | v0.8.66 | BSD-2-Clause OR Apache-2.0 OR MIT |
| [zerofrom-derive](https://crates.io/crates/zerofrom-derive/0.1.8) | v0.1.8 | (proc-macro) Unicode-3.0 |
| [zerofrom](https://crates.io/crates/zerofrom/0.1.8) | v0.1.8 | Unicode-3.0 |
| [zerotrie](https://crates.io/crates/zerotrie/0.2.5) | v0.2.5 | Unicode-3.0 |
| [zerovec-derive](https://crates.io/crates/zerovec-derive/0.11.7) | v0.11.7 | (proc-macro) Unicode-3.0 |
| [zerovec](https://crates.io/crates/zerovec/0.11.9) | v0.11.9 | Unicode-3.0 |
| [zip](https://crates.io/crates/zip/9.0.5) | v9.0.5 | MIT |
| [zlib-rs](https://crates.io/crates/zlib-rs/0.6.9) | v0.6.9 | Zlib |
| [zmij](https://crates.io/crates/zmij/1.0.23) | v1.0.23 | MIT |
| [zopfli](https://crates.io/crates/zopfli/0.8.4) | v0.8.4 | Apache-2.0 |
| [zune-core](https://crates.io/crates/zune-core/0.5.4) | v0.5.4 | MIT OR Apache-2.0 OR Zlib |
| [zune-inflate](https://crates.io/crates/zune-inflate/0.2.54) | v0.2.54 | MIT OR Apache-2.0 OR Zlib |
| [zune-jpeg](https://crates.io/crates/zune-jpeg/0.5.15) | v0.5.15 | MIT OR Apache-2.0 OR Zlib |
