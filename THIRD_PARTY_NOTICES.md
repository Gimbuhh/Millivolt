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
  - `PawnIO` driver: installed externally as an official signed Windows kernel driver (`PawnIO_setup.exe`).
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

## NSIS (v3.13) build tool only

- **Website:** https://nsis.sourceforge.io/
- **License:** zlib/libpng license (the installer stub and plug-ins; see https://nsis.sourceforge.io/License)
- **Usage in Millivolt:** Builds `Millivolt-Setup-v<version>.exe` from `installer/millivolt.nsi`. The NSIS stub, Modern UI and the bundled `nsExec` plug-in are part of every installer; the zlib license requires no attribution in the product but is recorded here.
