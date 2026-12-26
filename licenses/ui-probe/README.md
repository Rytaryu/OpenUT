# Windows artifact notices

The release workflow and UI probe CI job copy the license and notice files from the crates used by its locked Windows build. The package includes the OpenUT and OpenVR SDK notices and the Rust standard library copyright report and licenses from the pinned toolchain. The Windows build uses the Rust-native HIDAPI backend and loads Japanese fonts from the system at runtime.

These crates do not ship the relevant texts in their registry archives. The collector uses these copies for the pinned versions.

| Crates | Source |
| --- | --- |
| `accesskit` 0.25.2, `accesskit_consumer` 0.39.2, `accesskit_windows` 0.35.2, `accesskit_winit` 0.34.2 (Apache-2.0 only for winit) | [AccessKit, published source revision](https://github.com/AccessKit/accesskit/tree/f3026222559c7f5f46d8f25cb7404de68eb149f0) |
| `ecolor`, `eframe`, `egui`, `egui-winit`, `egui_glow`, `emath`, `epaint` 0.37.0 | [egui, 0.37.0 release](https://github.com/emilk/egui/tree/841a328ba2dd8f6996beb7189ebb7fc00e668a2a) |
| `profiling` 1.0.18 | [profiling, published source revision](https://github.com/aclysma/profiling/tree/8271551172eb6fa4cba47369aedd93790c623df9) |
| `gl_generator` 0.14.0 | [gl-rs, published source revision](https://github.com/rust-windowing/gl-rs/tree/ea503e8d5fb6d73c6030e6191ce738cd3bf3433e) |
| `khronos_api` 3.1.0 | [gl-rs, published source revision](https://github.com/rust-windowing/gl-rs/tree/f150967b1c44ae888e6676f93f639ebc82771bdc), including the notices from `api_egl/api/egl.xml` and `api/xml/wgl.xml` in the registry archive |
| `sigstore-bundle`, `sigstore-crypto`, `sigstore-merkle`, `sigstore-rekor`, `sigstore-trust-root`, `sigstore-tsa`, `sigstore-types`, `sigstore-verify` 0.18.0 | [sigstore-rust, published source revision](https://github.com/sigstore/sigstore-rust/tree/a8e4012003b7a8eb0de0f82ee6cf085723b1875f) |
| `cms` 0.2.3 | [RustCrypto formats, revision with the crate's license files](https://github.com/RustCrypto/formats/tree/5c1cd0e4565d18f5dec08143a086a9011a97f390/cms). The [published source revision](https://github.com/RustCrypto/formats/tree/5821a21553509dbd03eae593b0a1fad4e2083d4e/cms) states "Apache-2.0 OR MIT" but has no license files for this crate; upstream added them later |

The EGL and WGL bindings use Rust code generated with `gl_generator` and the Khronos XML. The collector preserves the W3C notice from `winit` 0.30.13's `src/keyboard.rs`, the Spin MIT text from `tracing-core`, and the libm and xi-unicode notices from `fontdue`. The Unicode data license in `unicode-properties` also covers the Unicode data used by `unicode-general-category`. The collector selects Apache-2.0 for the dual-licensed `self_cell` 1.3.0.
