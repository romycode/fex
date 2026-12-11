# Packaging

| Directory | Contents |
|---|---|
| [`icons/`](icons/) | App icon: `fex.svg` (source, used on Linux) and `fex.icns` (macOS, generated from the SVG). |
| [`linux/`](linux/) | `.desktop` entry and `install.sh` for the Linux tarball built by `scripts/package.sh`. |
| [`macos/`](macos/) | `Info.plist` for `Fex.app`, used by `scripts/package.sh`. |
| [`flatpak/`](flatpak/) | Flatpak manifest (`io.github.romycode.fex`) that builds from source. See its README. |
| [`aur/`](aur/) | `PKGBUILD` for `fex-git` on Arch Linux, built from the git repository. |
| [`homebrew/`](homebrew/) | Homebrew Cask template for the macOS arm64 zip from GitHub releases. |

The Flatpak, AUR and Homebrew files are templates and have not been published yet.

To regenerate `icons/fex.icns` after editing `icons/fex.svg`:

```sh
rsvg-convert -w 1024 -h 1024 packaging/icons/fex.svg -o /tmp/fex.png
python3 -c "from PIL import Image; Image.open('/tmp/fex.png').save('packaging/icons/fex.icns')"
```
