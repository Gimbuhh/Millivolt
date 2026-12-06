# Third-Party Notices

This repository references or packages the following third-party software and data.
Per `AGENTS.md` Hard Rule H10, all third-party licenses and attributions are tracked here.

## simple-nvidia-undervolt (v1.0.10)

- **Repository:** https://github.com/vuplea/simple-nvidia-undervolt
- **License:** MIT License
- **Copyright:** Copyright (c) 2026 vuplea
- **Usage in Millivolt:**
  - Invoked as a pinned, SHA-256-verified external sidecar binary (`simple-nvidia-undervolt.exe`, not committed to this repository).
  - The built-in vetted preset catalog in `crates/shared/src/presets.rs` is derived from upstream `profiles/profiles.json` (`v1.0.10`).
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
