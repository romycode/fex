**English** · [Español](README.es.md)

# fex — file manager (Rust + GPUI)

> [!WARNING]
> **Test project developed 100% by AI.** The code, icons, tests and this documentation were written by AI assistants following a person's instructions. Version 0.2.0-beta.1 is being validated for daily use.

Platforms: **Linux (Wayland and X11)** and **macOS on Apple Silicon (arm64)**. The startup target on Linux is **< 200 ms from exec to the first frame**.

GPUI comes from Zed `main`, pinned to commit `d2a4fb6`. It uses wgpu on Linux and Metal on macOS.

## What it does

- **Command palette** (`Ctrl+K` / `⌘K`): find and run any available action, shown with its shortcut.
- Virtualized list (`uniform_list`): only visible rows are painted; it handles 100k+ entries.
- The window paints first and the listing arrives afterwards (`background_spawn`).
- Listing does not call `stat`: it uses `d_type` via `file_type()`. Size and date arrive in a second pass in the background.
- Results from stale navigations are discarded using a generation counter.
- When going up a level, the directory you came from stays selected.
- Opens files with the system's default application and tells you if they cannot be opened. **Open With…** asks for the application through the freedesktop portal (Linux).
- **Back and Forward** (`Alt+←`/`Alt+→`, `⌘[`/`⌘]` on macOS, or the mouse side buttons), with the row you left selected when you come back.
- **Search in folder** (`Ctrl+F` or `/`): the cursor jumps to the first entry that starts with what you typed, or that contains it; `↑`/`↓` step through the matches, `Enter` stays there and `Esc` returns to where you were.
- **Properties** (`Ctrl+I`): type, total size and contents of folders (walked on its own thread, without following symlinks, and stopped when the dialog closes), dates, permissions and owner.
- **Open Terminal Here** (`F4`): uses `$TERMINAL`, `xdg-terminal-exec` or the first known terminal that is installed; on macOS, Terminal.
- **Search in subfolders** (`Ctrl+Shift+F`): searches by name under the current folder as you type (all words, case-insensitive). Walks breadth-first, without following symlinks or leaving the disk, on its own thread. `Enter` opens the folder or goes to the file with it selected. At most 2,000 results.
- **Drag and drop**: rows onto folders in the list or the sidebar, files from other applications into fex and from fex into other applications. On the same disk it moves and across disks it copies; `Ctrl` forces copy and `Shift` forces move (`⌥` and `⌘` on macOS).
- **Trash** in the sidebar: lists what is in it (name, original folder, when), restores without overwriting and empties with a double confirmation. On macOS it opens `~/.Trash`.
- **Eject drives** with the button on removable drives (USB, cards, or drives mounted by the desktop under `/media` and `/run/media`; internal drives do not show it). It tries `gio mount -e`, then `udisksctl`, `fusermount -u` if it is FUSE, and `umount`; `diskutil eject` on macOS. Each attempt has a time limit (60 s for `gio`, which may ask for permission; 20 s for the rest). It does not eject while a file operation is running, and if you are inside the drive it first goes back to your home folder. It never forces: with open files it fails and says so.
- **Copy Path** (`Ctrl+Alt+C`) of the selection, or of the current folder from the menu on an empty area.
- **Text fields with mouse support**: click places the cursor, drag selects, double click takes the word, triple click everything and `Shift`+click extends. With an IME, the text being composed is underlined and candidates appear below the text. Long texts scroll so the cursor is always visible.
- **Free space** of the current disk in the status bar; updated after every operation.
- **Tabs** (`Ctrl+T`, close with `Ctrl+W` or middle click, switch with `Ctrl+Tab` / `Ctrl+PageDown`) and **Open in New Tab** for folders. A background tab keeps its view and refreshes when you come back to it.
- **Split view** (`F3`): two panes side by side. `Tab` switches pane, `Shift+F5` / `Shift+F6` copy or move the selection to the other pane, and dropping files on it pastes there. The other pane refreshes after each operation.
- **New window** (`Ctrl+N`).
- **Several operations at once**, each with its own progress and cancel. The footer adds them up; click it to see the list and stop any one.
- **Quick Look** (`Space`): images, the start of text files (64 KB) or the item's details. While it is open, `↑`/`↓` move to the next item.
- **Icon view** (`Ctrl+2`; list view `Ctrl+1`) and **thumbnails** of images in both views. Thumbnails are made in the background, three at a time, and stored in the standard freedesktop cache (`~/.cache/thumbnails`), so they are shared with Nautilus, Dolphin and others and redone when the file changes.
- **Rename several** (`F2` with several selected): replace text, number with a template (`Holidays {n}`, keeping the extension) or change case, with a live preview. It refuses to apply if any new name clashes, so nothing is overwritten and a single undo restores every name.
- **Permissions** in Properties: read/write/execute checkboxes for owner, group and others, applied at once.
- **Network and devices** (Linux, through GVFS): type `smb://server/share`, `dav://…`, `mtp://…` and the like in the path bar (`Ctrl+L`) to mount it and go in. Mounted shares, phones and cameras appear in the sidebar and can be ejected. Everything goes through GVFS's local folder, so copy, undo and the rest work as on local disks. On macOS, `smb://` and `afp://` are mounted with the system dialog, and `~/Library/CloudStorage` (iCloud, Google Drive, Dropbox, OneDrive…) is listed in the sidebar.
- **Desktop integration**: `fex FILE` or `fex file:///…` opens the folder with the file selected. On Linux fex serves `org.freedesktop.FileManager1` (what Firefox, Chromium and others use for "Show in folder") when no other file manager already does, and **Use as Default File Manager** in the palette runs `xdg-mime`. **Open With…** also works on macOS (pick the application).
- **Stays in your home folder** by default: `/`, `/etc` and other system folders are off limits. Going up stops at your home folder, the breadcrumbs start there and the path bar refuses anything outside it, including via `..` or a symlink (the real path is checked). External drives (`/media`, `/run/media`, `/mnt`; `/Volumes` on macOS), GVFS network mounts and SFTP/FTP and S3 servers stay reachable. If fex starts outside (launched from another folder or through “Show in folder”), it opens your home folder and says so. Turn it off with **Stay in home folder** in the palette, or `home_only = false` in `prefs`.
- **Remembers your preferences** between sessions: hidden files, sort order, theme, language (only if you changed it; otherwise it is detected from the system) and window size or whether it was maximized. They are saved in `~/.config/fex/prefs` (`~/Library/Application Support/fex/prefs` on macOS). `--light`, `--dark` and `--lang=` apply only to that session and do not change what is saved.
- Light and dark theme. In Auto mode it follows the system appearance and switches live. It can be forced with `--light`/`--dark` or with the button.
- Sidebar with the user's usual directories, and clickable breadcrumbs.
- **Pinned folders** in the sidebar. Pin the current folder with the pin button or with `Ctrl+D`. Pins are saved between sessions.
- **Drives** shows the mounted volumes reachable from the file manager and refreshes the list automatically.
- Languages: Spanish, Catalan and English. Detected from `LC_ALL`/`LC_MESSAGES`/`LANG`/`LANGUAGE`; forced with `--lang=ca|es|en` or switched live with `i` or the footer button. They are static tables in `src/i18n.rs`, with no startup cost.
- **Automatic refresh** with `notify`, 150 ms debounce and at most ~2.5 refreshes/s. Keeps selection and scroll. If the current directory is deleted, it goes up to the first ancestor that exists.
- **File operations**, all in the background without blocking the UI:
  - copy, cut and paste, recursively too. Symlinks are copied as symlinks. Across different file systems, move = copy + delete.
  - if a name already exists at the destination it asks: **replace** (the existing item goes to the trash; undo restores it), **skip**, **keep both** (renames to `x (2).txt`) or, for a folder onto a folder, **merge**: combines the contents and duplicate files are replaced (the old ones go to the trash). When moving, the source folder is removed only if it ends up empty. Undo brings everything back. On S3 it always renames.
  - copies to a temporary directory and publishes the complete result with an exclusive rename. Taken names produce another name, even with concurrent copies.
  - preserves non-UTF-8 names, permissions, modification time and extended attributes of files and directories.
  - when moving across disks it checks the source before deleting it. If the deletion fails, it reports the complete copy and the source path.
  - shows bytes copied, total, percentage with a bar and time remaining (the total is computed before starting; with an S3 source, bytes only), and a persistent summary of errors. Lets you retry the failed items whose destination has still not been published.
  - processes one file operation at a time, on its own thread, and waits for it to finish before allowing the window to close.
  - can be cancelled from the window footer or the palette. Half-copied data is discarded and what is pending is left for retry.
  - system trash via freedesktop on Linux and Foundation on macOS.
  - permanent deletion with confirmation. Does not follow symlinks.
  - inline rename: selects the name without the extension, like Nautilus.
  - new folder and new empty file (`Ctrl+Alt+N`), which go straight into rename mode.
  - **compress** the selection into a zip (`x.zip`, or `Archive.zip` if there are several) and **extract here** zip, tar, tar.gz, tar.xz, tar.zst, tar.bz2, 7z, single `.gz`/`.xz`/`.zst`/`.bz2` files, and rar if `unrar` is installed (context menu or palette). Preserves permissions, dates and symlinks. The zip is written to a temporary file and the extracted content to a temporary folder, and they are published whole, under another name if theirs is taken. If the zip has a single root folder it is extracted as is. Rejects entries that escape the destination (`../`), strips setuid/setgid and creates symlinks last. Encrypted zips are not supported.
  - duplicate (`Ctrl+Shift+D`): copies the selection into the same folder, as `x (copy).txt`.
- **System clipboard**: copying leaves the paths as text. Pasting accepts paths and `file://` URIs, Nautilus/GNOME entries on Linux and files copied from Finder on macOS.
- **Undo (Ctrl+Z)** and **redo** (`Ctrl+Shift+Z` / `Ctrl+Y`), with a 50-step stack. Redo covers copy, move, rename and trash; any new action clears the redo stack. It checks the identity and metadata of the affected tree before reverting copy, move, rename and folder creation:
  - trash → restores from the trash.
  - move/cut → puts it back where it was.
  - rename → restores the previous name.
  - copy → sends the copies to the trash (does not delete them).
  - new folder → removes it if it is still as it was when created or named. Creating and naming count as a single step.
  - new file → removes it if it is still empty and unchanged. Creating and naming are also a single step.
  - duplicate → like copy.
  - It never overwrites: if the original location is taken, it warns and does nothing. Permanent deletion cannot be undone.
- Path entry with `Ctrl+L` / `⌘L`, supporting absolute and relative paths, `~` and `~/`.
- Sort by name, size or date by clicking the headers. Keeps folders first and the current selection.
- Multiple selection (Ctrl/Shift + click, Shift + arrows, Ctrl+A) and context menu.
- Custom SVG icons in `assets/icons/`, embedded in the binary with `include_bytes!` and tinted with the theme color.

Shortcuts on Linux:

| Key | Action |
|---|---|
| `↑` `↓` / `j` `k` | move |
| `PgUp` `PgDn` `Home`/`g` `End` | jump |
| `⏎` `→` `l` / double click | open |
| `⌫` `←` `h` | go up |
| `.` | show/hide hidden files |
| `t` | theme: Auto → Light → Dark |
| `i` | language: ES → CA → EN |
| `Alt+↑` | go up |
| `Ctrl+C` `Ctrl+X` `Ctrl+V` | copy / cut / paste |
| `Ctrl+Z` | undo (up to 50 steps) |
| `Ctrl+Shift+Z` / `Ctrl+Y` | redo |
| `Ctrl+Shift+F` | search in subfolders |
| `Ctrl+A` · `Shift+↑↓` · Ctrl/Shift+click | select |
| `F2` | rename (`⏎` confirms, `Esc` cancels) |
| `Supr` | move to trash |
| `Shift+Supr` | delete permanently (asks for confirmation) |
| `Ctrl+Shift+N` | new folder |
| `F5` / `Ctrl+R` | refresh |
| `Ctrl+H` / `.` | hidden files |
| `Ctrl+D` | pin or unpin the current folder |
| `Ctrl+L` | type a path (`Enter` opens, `Esc` cancels) |
| `Alt+←` `Alt+→` · mouse side buttons | back / forward |
| `Ctrl+F` / `/` | search in folder |
| `Ctrl+Alt+N` | new file |
| `Ctrl+Shift+D` | duplicate |
| `Ctrl+Alt+C` | copy path |
| `Ctrl+I` / `Alt+⏎` | properties |
| `F4` | open terminal here |
| `Ctrl+T` · `Ctrl+W` · `Ctrl+Tab` | new tab · close tab · next tab |
| `Ctrl+N` | new window |
| `F3` · `Tab` | split view · switch pane |
| `Shift+F5` · `Shift+F6` | copy · move to the other pane |
| `Space` | Quick Look |
| `Ctrl+1` · `Ctrl+2` | list view · icon view |
| `F2` with several selected | rename several |
| right click | context menu |
| `Esc` | close menu / clear selection |
| `Ctrl+K` / `Ctrl+Shift+P` | command palette |
| `q` / `Ctrl+Q` | quit |

On macOS, `⌘` replaces `Ctrl` in shortcuts and when toggling selection with a click. Hidden files are toggled with `⇧⌘.`. To move to the trash use `⌘⌫`, and for permanent deletion `⇧⌘⌫`.

## Amazon S3

### Connections

The **Amazon S3** section of the sidebar lists the saved connections. `+` adds one and the pencil edits it. Each connection chooses its credentials:

- **system**: the standard AWS chain (environment variables, `~/.aws/credentials`, SSO…), with an optional profile. This is the `AWS` connection that exists by default.
- **own keys**: access key, secret key and, if needed, session token.

And, as options for any connection:

- **host (endpoint)**: an S3-compatible server (the official AWS emulator, MinIO, R2…). Empty = AWS.
- **region**: if not set, the profile's region or `us-east-1`.
- **path-style paths** (`host/bucket/key`): needed by almost all compatible servers and when the host is an IP.
- **CA certificate**: an additional PEM to trust, for servers with their own certificate.

They are saved in `~/.config/fex/s3` (Linux) or `~/Library/Application Support/fex/s3` (macOS), with `0600` permissions. The **secret key** and the session token go to the system keychain (entry `fex-s3://<name>`); the file only keeps the access key ID. Files from earlier versions that still contain `secret_key` are moved to the keychain the first time fex loads them. If there is no keychain, the secret stays in the file, as before, and fex says so. The file can also be edited by hand; a `secret_key` line written by hand is moved to the keychain the same way:

```text
[AWS]
profile = default

[Emulator]
endpoint = https://127.0.0.1:9297
region = us-east-1
access_key = AKIA…
path_style = true
ca_file = ~/path/to/ca.pem
```

### Operations

Inside a bucket the same actions work as locally:

- **copy, cut and paste** between local and S3 in either direction, and between buckets of the same profile (server-to-server copy, without going through your machine). Folders are copied whole.
- **rename, new folder and delete.** S3 has no trash: `Supr` asks for confirmation and deletes permanently.
- **download** (`Ctrl+D` / `⌘D`) files or folders to a chosen local folder.
- **undo** copies, moves within S3, renames and new folders. Moving between local and S3 cannot be undone.
- **cancel** from the window footer, as locally.

Guarantees, the same as locally:

- **It never overwrites.** Writes use `If-None-Match: *`: if the destination already exists, S3 rejects them and fex picks another name ("x (2).txt").
- **It never deletes or moves something that has changed.** Deletions and source copies use the ETag that was read (`If-Match`). If another process modified the object in the meantime, the operation stops and reports it.
- **No half-copied folders.** If it fails partway through a folder, whatever had already been copied from it is deleted. Downloads are assembled in a temporary location and published whole.
- Large files are uploaded in parts (multipart upload), and so are copies larger than 5 GB.

Required IAM permissions: `s3:ListBucket`, `s3:GetObject`, `s3:PutObject`, `s3:DeleteObject` and `s3:AbortMultipartUpload`. S3-compatible services (MinIO, R2…) must support conditional writes (`If-None-Match`); otherwise writes fail instead of overwriting.

## SFTP and FTP servers

The **Servers** section of the sidebar lists your servers: the ones you add with `+` and the `Host` entries from `~/.ssh/config` (without wildcards), which appear on their own. Inside, the same actions work as locally and on S3: copy, cut and paste in either direction (also between two servers), rename, new folder, delete (permanent, with confirmation: there is no trash), download, undo, progress and cancel. Double-clicking a file downloads it to the cache and opens it with the system application; it is a copy, and changes do not go back to the server.

**SFTP** (`russh`, pure Rust):

- Authentication, in order: ssh-agent, the connection's key or the ones in `~/.ssh` (`id_ed25519`, `id_ecdsa`, `id_rsa`) and, if needed, a password. An encrypted key asks for its passphrase.
- The server fingerprint is checked against `~/.ssh/known_hosts`. If the server is new, its SHA256 fingerprint is shown and it is only recorded if you accept it. If the key has changed, the connection is refused without asking.

**FTP** (`suppaftp`):

- FTPS (explicit TLS) first, verifying the certificate against the system's certificates or a custom CA certificate (`ca_file`, for NAS devices with their own certificate).
- If the server does not support TLS, it asks before connecting unencrypted, and remembers the answer for that connection.
- Supports anonymous access.

**Passwords** are kept in the system keychain (Secret Service/GNOME Keyring or KWallet on Linux, Keychain on macOS), never in files:

- Each one is saved as `sftp://user@host:port` or `ftp://…`. They can be viewed and deleted with Seahorse, KWalletManager or Keychain Access.
- **Remember in the system keychain** is checked by default in the password dialog and in the form. If you uncheck it, the password is valid only for this session and any previously saved one is deleted.
- If you change a server's host, user or port, the saved password is moved to the new entry; the old one is deleted only once the new one has been saved.
- If there is no keychain, it is asked for every time.

**Guarantees:** it never overwrites. SFTP creates files with `O_EXCL` and its `rename` does not overwrite. FTP has no exclusive creation: it checks that the name is free right before, which leaves a minimal window if another client writes that same name at the same time. Uploads are written under a hidden temporary name (`.fex-upload-…`) and published at the end, and downloads are assembled in a temporary folder. Undo only deletes what it created if it is unchanged (type, size and date).

Connections are saved in `~/.config/fex/servers` (`~/Library/Application Support/fex/servers` on macOS), without passwords:

```text
[nas]
protocol = sftp
host = nas.local
user = ana
auth = key            # auto (agent and keys in ~/.ssh), key or password
key = ~/.ssh/id_nas
path = /volume1/fotos

[web]
protocol = ftp
host = ftp.example.com
user = ana
auth = password       # or anonymous
plain_ftp = true      # allow unencrypted FTP if the server does not support FTPS
ca_file = ~/nas.pem   # FTPS with a custom certificate
```

## Custom shortcuts

Shortcuts are changed in a text file: `~/.config/fex/keymap` on Linux (respects `XDG_CONFIG_HOME`) and `~/Library/Application Support/fex/keymap` on macOS. The easiest way is to open it from the palette with **Edit keyboard shortcuts**: the first time, it is created with every command commented out. You can also see the template with `fex --list-commands`.

```text
# command = shortcut, shortcut     (`mod` is Ctrl on Linux and ⌘ on macOS)
file.new_folder = mod-n
view.hidden     = linux:mod-h, mac:mod-shift-.
app.quit        =            # no shortcut
```

Your shortcuts replace the command's own and win if they clash with another command's. Lines with errors are ignored and reported in the status bar. After saving, use **Reload keyboard shortcuts** in the palette.

## Extending fex

Each action is a command declared once in `src/app/commands.rs`: the shortcut, context menu, toolbar and palette all come from there. Each backend declares its capabilities in `src/backend.rs`, and whatever it does not support disappears from the interface on its own. The details are in [ARCHITECTURE.md](ARCHITECTURE.md).

## Requirements

- Rust 1.98.1.
- Linux (Debian/Ubuntu):

  ```sh
  sudo apt install libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libwayland-dev libvulkan-dev \
    libfontconfig-dev libzstd-dev pkg-config clang cmake
  ```

- On Linux, a working Vulkan driver (`vulkaninfo --summary`).
- On macOS, Xcode selected and the Metal compiler available through `xcrun -f metal`.

## Building

```sh
cargo build --release
```

On an Apple Silicon Mac you can build and launch the arm64 binary with:

```sh
cargo build --release --locked --target aarch64-apple-darwin
./target/aarch64-apple-darwin/release/fex ~
```

## Installing the beta

From the repository, run `make install` to build and install Fex to `~/.local/bin/fex`. The installer detects Linux or macOS on Apple Silicon and builds in release mode for the machine's CPU (`target-cpu=native`, ThinLTO and a single codegen unit). On macOS you need an arm64 Rust toolchain. The binary may require instructions that are not available on other processors. You can change the destination with `make install BINDIR=/path/to/bin`.

Each platform's workflow produces a downloadable package as a run artifact. You can also build it with:

```sh
./scripts/package.sh
```

- Linux produces `dist/fex-linux-x86_64.tar.gz` (or the machine's architecture). Extract the archive and run `./fex/install.sh`. It installs the binary in `~/.local/bin` and the launcher entry in the user's applications directory. The installer needs Python 3.
- macOS produces `dist/Fex-macos-arm64.zip`. Extract `Fex.app` and copy it to Applications. This beta's package is built without a Developer ID signature or notarization.

## Beta validation

The suite includes tests for concurrent copies, occupied destinations and broken links, errors in recursive copies, non-UTF-8 names, extended attributes, retries, and undo on modified files.

To validate daily use on a real machine, check navigation and sorting during refreshes, the clipboard with the system file manager, trash and undo, and copying a folder to an external drive. Also check a disk-full or disconnection failure and review the paths shown in the summary before retrying.

The metadata checks detect changes between the steps of an operation. Pending validation includes external modifications during recursive deletion, power loss and network file systems. A forced shutdown can leave a hidden temporary directory `.fex-copy-*` at the destination. Copies of symbolic links preserve the link, while their extended attributes are still pending.

## Local telemetry

fex records events in a JSONL file to debug daily use. **Nothing is sent over the network**: the file only leaves the machine if you share it.

- Linux: `~/.local/state/fex/telemetry.jsonl` (or `$XDG_STATE_HOME/fex/`). macOS: `~/Library/Logs/fex/telemetry.jsonl`. `fex --telemetry-path` prints the path.
- One line per event, with `ts` (Unix ms), `pid` and `ev`:
  - `session_start` and `session_end`: version, OS, Wayland or X11, desktop.
  - `startup`: time to app ready, window and first frame.
  - `command`: command id and how long it took on the UI thread. Cursor moves only when over 16 ms.
  - `list` and `list_error`: backend, entry count and duration. Refreshes only when over 100 ms or failing.
  - `job_start` and `job_end`: operation, items, bytes, duration, MB/s, cancellation and the kind of each error.
  - `error_notice`: every error the user sees, with the last command.
  - `ui_stall`: the UI thread was blocked for more than 150 ms, with the last command.
  - `panic`: message, file and line, thread and last command.
- The home folder is written as `~`, but file and folder names that appear in errors are kept. Check it before sharing.
- Past 8 MiB it moves to `telemetry.old.jsonl`, so it takes at most 16 MiB.
- Turn it off with `telemetry = false` in `prefs` or `FEX_TELEMETRY=0` (the variable wins).

## Measuring on Linux

```sh
# Internal timings (from main): app ready, window created, first frame
./target/release/fex ~

# Real cold start, including exec + .so loading + teardown
hyperfine --warmup 3 './target/release/fex --exit-after-first-frame ~'

# I/O only, no GUI (to compare directory sizes and file systems)
./target/release/fex --bench /usr/lib
```

`--exit-after-first-frame` (or `FEX_EXIT_AFTER_FIRST_FRAME=1`) closes the app after the first frame, so hyperfine measures the full startup.

What to look at:

- **`app ready`** includes platform initialization (Wayland connection and fonts). If it goes above ~40 ms, suspect fontconfig. The first time its cache is built it is slow.
- **`window created` → `first frame`** is mostly wgpu/Vulkan device creation and shader compilation. It is suspect no. 1 if you cannot get below 200 ms.
- The listing time is shown in the bottom bar. It should not affect the first frame.

More tools:

```sh
# Cost of each frame (draw + present), on stderr: scroll, then close it
ZED_MEASUREMENTS=1 ./target/release/fex DIR 2> frames.log

# OpenGL instead of Vulkan (hides the Vulkan driver)
VK_DRIVER_FILES=/nonexistent.json ./target/release/fex DIR

# No GPU: software OpenGL (llvmpipe)
VK_DRIVER_FILES=/nonexistent.json LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe ./target/release/fex DIR
```

### Reference results

Measured on 2026-11-30 on Linux (Wayland, CachyOS) with an AMD Renoir iGPU (Radeon Vega, RADV, Mesa 26.3) and 16 CPU threads, release binary. The 100,000-file folder was on tmpfs: on disk and with a cold cache, listing takes longer.

Startup (`--exit-after-first-frame`, 5–10 runs):

| Mode | App ready | First frame | exec → exit |
|---|---|---|---|
| iGPU Vulkan | ~18 ms | ~118 ms | ~150 ms |
| iGPU Vulkan, no shader cache | ~18 ms | ~160 ms | ~190 ms |
| iGPU OpenGL | ~18 ms | ~88 ms | ~132 ms |
| CPU (llvmpipe) | ~18 ms | ~90 ms | ~167 ms (2.6× more CPU) |

With 100,000 files the first frame does not change (~122 ms): the window paints before the listing arrives.

Listing (`--bench`): 4,171 entries in 5.5 ms (+5 ms of `stat`); 100,000 in 32–43 ms (+130 ms of `stat`, in the background).

Memory with the window open, idle:

| Mode | Folder | RSS | PSS | Anonymous |
|---|---|---|---|---|
| iGPU Vulkan | home (15) | 91 MB | 49 MB | 19 MB |
| iGPU Vulkan | 100,000 files | 111 MB | 69 MB | 38 MB |
| iGPU OpenGL | 100,000 files | 125 MB | 73 MB | 46 MB |
| CPU (llvmpipe) | 100,000 files | 189 MB | 140 MB | 89 MB |

Each entry costs about 200 B. When idle, CPU usage is zero (no polling or repaints).

Scrolling in the 100,000-file folder (`ZED_MEASUREMENTS`, wheel, scrollbar, `PgDn`, `Home`/`End`):

| Mode | Frames | Median | p95 | p99 | > 16.7 ms |
|---|---|---|---|---|---|
| iGPU Vulkan | 1,099 | 5.3 ms | 6.1 ms | 6.4 ms | 0 |
| iGPU OpenGL | 1,226 | 6.1 ms | 6.6 ms | 7.0 ms | 0 |
| CPU (llvmpipe) | 283 | 13.3 ms | 21.8 ms | 25.1 ms | 29 % |

Vulkan remains the default: OpenGL starts ~30 ms sooner, but paints each frame more slowly and uses more memory. Without a GPU, fex works, but scrolling is not smooth.

## Next step if it does not reach 200 ms

1. Check the driver's Vulkan pipeline cache (Mesa keeps it in `~/.cache/mesa_shader_cache`). Measure cold by deleting it and warm without deleting it.
2. Try `WGPU_BACKEND=gl` to compare with the Vulkan backend.
3. If it is still slow, use daemon mode: a resident process that opens windows on demand.

## Tests

```sh
cargo test --release
```

The unit tests cover file operations, undo, clipboard formats, UTF-8 text editing, i18n, drive detection and pinned-folder persistence. S3 writes are tested against an in-memory fake S3 (`src/s3/fake.rs`).

### SFTP and FTP against real servers

There are two integration tests that do not run by default. The SFTP one needs an `sshd` on `127.0.0.1:2222` that accepts the keys `client_ed25519` and `client_enc` (passphrase `frase-secreta`) from a directory, with a writable `data/` subfolder. The FTP one needs FTPS on `127.0.0.1:2121` with a certificate signed by `ca.pem`, unencrypted FTP on `:2122`, the user `fex`/`clave-ftp` and anonymous access, rooted at `data/` (for example, with `pyftpdlib`).

```sh
FEX_SFTP_TEST=/path/to/sshd FEX_FTP_TEST=/path/to/ftpd cargo test -- --ignored --test-threads=1 sftp_real ftp_real
```

### S3 against the official AWS emulator

There is an integration test against the [official AWS emulator](https://docs.aws.amazon.com/emulator/latest/userguide/getting-started-linux.html) (`aws-emulator`). It does not run by default. It checks end to end:

- TLS with the emulator's CA and path-style;
- own keys and system credentials;
- a 20 MiB multipart upload and that nothing is ever overwritten (`If-None-Match`);
- copying, moving, renaming, undoing and downloading folders;
- conditional deletes (`If-Match`).

```sh
# Install (Debian/Ubuntu; RPM and arm64 are in the guide) and start without telemetry
curl -fsSLo aws-emulator.deb https://downloads.aws.com/aws-emulator/packages/aws-emulator/LTS/latest/aws-emulator_amd64.deb
sudo apt-get install -y ./aws-emulator.deb
EMULATOR_TELEMETRY=off aws-emulator &

cargo test -- --ignored emulador
```

It reads the endpoint, keys and CA from `~/.aws/emulator/9297/` (another directory with `FEX_S3_EMULATOR_DIR`). To use the emulator from fex, create a connection with the same data: host `https://127.0.0.1:9297`, region `us-east-1`, the keys from `emulator_credentials`, path-style enabled and the `ca.pem` certificate.

## POC limitations

Not included yet:

- MIME-based icons (currently by extension); thumbnails only for images
- redo for new folders and files, for paste-with-replace and for S3
- resuming interrupted transfers
- an `org.freedesktop.FileManager1` activation file (the service only works while fex is running)
- copying between different S3 connections, and between S3 and an SFTP/FTP server
- editing remote files in place (a local copy is opened) and thumbnails or search inside servers
- SSH server certificates (host keys only) and `ProxyJump`/`Match` from `~/.ssh/config`
- content search
- creating 7z or tar archives (only zip)
- screen-reader testing: lists, tabs, dialogs, buttons and text fields expose roles, names and selection through AccessKit (AT-SPI / macOS AX), but nobody has tried it with Orca or VoiceOver yet

See [SECURITY.md](SECURITY.md) for the threat model and known gaps.

## License

MIT. See [LICENSE](LICENSE).
