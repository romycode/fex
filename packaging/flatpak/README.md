# Flatpak

`io.github.romycode.fex.yml` builds fex from the local checkout with the
Rust SDK extension.

## 1. Install the runtime and SDK

```sh
flatpak install --user flathub org.freedesktop.Platform//25.08 \
  org.freedesktop.Sdk//25.08 org.freedesktop.Sdk.Extension.rust-stable//25.08
```

## 2. Generate `cargo-sources.json`

Flatpak builds have no network access, so cargo dependencies must be listed
as sources. Use `flatpak-cargo-generator.py` from
[flatpak-builder-tools](https://github.com/flatpak/flatpak-builder-tools)
(it needs `aiohttp` and `toml`/`tomlkit`):

```sh
cd packaging/flatpak
python3 /path/to/flatpak-builder-tools/cargo/flatpak-cargo-generator.py \
  ../../Cargo.lock -o cargo-sources.json
```

Regenerate it whenever `Cargo.lock` changes.

## 3. Build and install

```sh
flatpak-builder --user --install --force-clean build-dir io.github.romycode.fex.yml
flatpak run io.github.romycode.fex
```

Notes:

- fex needs Rust 1.98.1 or newer; check that the `rust-stable` extension for
  the chosen runtime branch is recent enough.
- The build needs `clang` and `cmake` (some crates use them). If the SDK in
  use lacks them, add the matching `org.freedesktop.Sdk.Extension.llvm*`
  extension.
- There is no dedicated app icon yet; the manifest reuses
  `assets/icons/folder.svg`, as `scripts/package.sh` does.
