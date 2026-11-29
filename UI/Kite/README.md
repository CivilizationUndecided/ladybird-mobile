# kite-browser

The Metro-style phone frontend for this Ladybird fork, used by the kite phone shell.

- `browser/`: the `kite-browser` app (Rust). It drives the engine through the C API in
  `UI/Wayland/LadybirdBridge.h` (`libladybird-bridge.so`, built with
  `-DLADYBIRD_GUI_FRAMEWORK=Wayland`) and shows its frames as zero-copy shm layers.
- `metro-ui/`, `metro-tokens/`: the Metro widget toolkit and design tokens it is built with.

These crates are excluded from the root Cargo workspace and build on their own:

    cd UI/Kite/browser && cargo test            # host: unit tests, no engine needed
    cargo build --release --target aarch64-unknown-linux-gnu
                                                # phone: links Build/phone/lib/libladybird-bridge.so
                                                # (override with LADYBIRD_BUILD=<build dir>)

At run time the binary lives in Ladybird's prefix (`/opt/ladybird/bin`) and finds the bridge and
engine libraries in `../lib`. `browser/deploy.sh` is the author's phone install script and expects
the kite project layout (`apps/browser` next to `apps/ladybird`, `tools/ladybird-cross`).
