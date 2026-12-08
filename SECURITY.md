# Security notes

fex is a test project written entirely by AI assistants. This file records the threat model and the self-review done so far. **It is not a substitute for an independent human security review**, which is recommended before relying on fex with untrusted servers or archives.

## What fex treats as untrusted

- **Remote servers (SFTP, FTP/FTPS, S3)**: file names, sizes, dates and file contents.
- **Archives** (zip, tar, 7z, rar): entry names, permissions, links and contents.
- **Images** for thumbnails and Quick Look: content, which can be crafted to crash or exhaust memory in decoders.
- **Other applications** on the session bus that call `org.freedesktop.FileManager1`.

## Protections

| Risk | Protection |
|---|---|
| Server sends names like `../../.bashrc` or `a/b` to write outside the target folder | Remote listings drop names that are empty, `.`, `..`, or that contain `/` or NUL, before they reach the UI or any operation (`remote::safe_name`). |
| Archive entries escaping the destination (zip-slip, absolute paths, `..`) | Rejected per entry. Extraction goes to a private temporary folder and is published with an exclusive rename. |
| Writing through a symlink planted by an archive | Symlinks are created only after all regular files are written. |
| setuid/setgid/sticky bits from archives | Dropped: extracted files get at most `0777`. |
| Overwriting existing data | Never, locally or remotely. Copies are published with exclusive renames, SFTP uses `O_EXCL`, and S3 uses `If-None-Match: *`. **FTP exception**: FTP has no exclusive create, so a name is checked right before publishing and another client could write the same name in that instant. |
| Man-in-the-middle on SFTP | Host keys are checked against `~/.ssh/known_hosts`. Unknown hosts show their SHA256 fingerprint and are stored only if the user accepts. A changed key is refused without a prompt. |
| Credentials over plain FTP | FTPS is used first, with certificate verification. Plain FTP only connects after an explicit confirmation, which is stored for that connection, and only when the server says it has no TLS. A TLS failure such as an invalid certificate never falls back to plain FTP. |
| Key passphrase sent to a server | With a chosen key (`auth = key`), its passphrase stays local. If the server rejects the key, fex does not retry with the passphrase as a password. |
| FTP passive mode used to reach other hosts | Data connections go to the control connection's address, not to the address the server announces (NAT workaround). |
| Stored passwords and keys | SFTP/FTP passwords and S3 secret keys and session tokens are kept in the system keychain (Secret Service or macOS Keychain), not in fex's files. S3 secrets in files from earlier versions are moved to the keychain on load, and removed from the file only once the keychain write succeeded. Entries of deleted or renamed connections are removed. In memory they are plain strings until the app exits; they are not zeroed. |
| Opening remote files | They are downloaded to the cache with mode `0644`, without the execute bit, and opened with the default application. On macOS, everything downloaded from SFTP, FTP or S3 gets the `com.apple.quarantine` attribute, as a browser download does, so Gatekeeper checks it. Files extracted from a quarantined archive inherit the attribute. |
| Decompression bombs in thumbnails and Quick Look | Files over 64 MiB are skipped. Images are decoded with limits: 12 000 px per side and 192 MiB of memory. Quick Look reads the dimensions from the header before showing an image, and SVGs over 4 MiB are not rendered. |
| Decompression bombs in archives | Every byte written is counted, not the sizes the headers declare, which can lie. Extraction stops and leaves nothing behind once it would use the destination's free space minus a reserve: 10 % of what is free, between 64 MiB and 1 GiB. At most 1 000 000 entries are extracted, so millions of empty files cannot exhaust inodes. RAR is checked beforehand against the sizes it declares (`unrar lt`), because `unrar` writes the files itself. |
| `FileManager1` requests from other local apps | The only effect is opening windows at folders, at most 8 per request. fex never takes the bus name from another file manager. |
| Changing permissions of a file swapped for a symlink | Properties never edits a symlink's permissions, and `chmod` uses `AT_SYMLINK_NOFOLLOW`. If a file is replaced by a link (for example to `~/.ssh/id_ed25519`) while the dialog is open, the change fails instead of reaching the link's target. |
| Vulnerable dependencies | `cargo audit` runs in CI on every pull request. The exceptions and their reasons are in `.cargo/audit.toml`. |
| CI supply chain and signing secrets | GitHub Actions are pinned to commit SHAs. The macOS signing step only runs on `main`, never on pull requests, whose code has just run on the same machine. The certificate file and the temporary keychain are deleted when the step ends. |
| Telemetry leaving the machine | Telemetry is a local file (mode `0600`) with no network code. The home folder is replaced by `~`, but file names in error messages are kept. It can be turned off with `telemetry = false` in `prefs` or `FEX_TELEMETRY=0`. |

## Audit log

### 2026-12 self-audit (AI, not independent)

Scope: the whole repository at `07de113`, the dependency tree (`cargo audit`) and the CI workflows.

| # | Severity | Finding | Status |
|---|---|---|---|
| 1 | High | With plain FTP allowed for a connection, any TLS error, including an invalid certificate, fell back to plain FTP and sent the password in clear. An active man-in-the-middle could trigger it. | Fixed |
| 2 | Medium | SFTP with `auth = key`: if the server rejected the key, the key's passphrase was sent to the server as a password. | Fixed |
| 3 | Medium | Properties `chmod` followed symlinks. If the file was swapped for a link while the dialog was open, the link's target (for example a private key) got the new mode. | Fixed |
| 4 | Medium | Image bombs: a few-KB file declaring huge dimensions could make Quick Look or thumbnails allocate hundreds of MB, and up to three thumbnails decode at once. | Fixed |
| 5 | Medium | macOS: files downloaded from servers, and files extracted from downloaded archives, had no quarantine attribute, so Gatekeeper did not check them. | Fixed, not tested on macOS |
| 6 | Medium | CI: the signing step could run on pull requests from branches in the same repository, after their code had run. Actions were pinned to tags, and the certificate file was left on disk. | Fixed |
| 7 | Low | `url` 2.5.7 (RUSTSEC-2026-0592), plus unsound `tokio`, `rustix` and `heapless` versions in `Cargo.lock`. | Updated |
| 8 | Low | A `FileManager1` caller could open an unbounded number of windows. | Limited to 8 per request |
| 9 | Low | A zip symlink entry's target was read into memory with no size limit. | Limited to 4 KiB |
| 12 | Medium | Archive extraction had no size limit: a small archive could fill the disk until cancelled. | Fixed: limited to free space minus a reserve, and to 1 000 000 entries |
| 13 | Low | S3 secret keys were stored in the connections file (mode `0600`), not in the keychain. | Fixed: keychain, with automatic migration |
| 10 | Info | `quick-xml` advisories (RUSTSEC-2026-0194/0195). It is only used at build time, on trusted XML. | Accepted, see `.cargo/audit.toml` |
| 11 | Info | Unmaintained crates (`chrono`, `paste`, `rustybuzz`, `ttf-parser`, `zvariant`, …) come from GPUI, zbus and the AWS SDK. | Accepted, follows upstream |

Reviewed with no findings:
- archive path handling (zip, tar, 7z, single files);
- remote name filtering and download publishing, where duplicate or hostile names cannot write through symlinks because of `O_EXCL`;
- S3 key-to-path mapping;
- local copy, move, trash and delete, which do not follow symlinks;
- batch rename;
- process launching, which uses no shell, with paths passed as arguments;
- GVFS and macOS mounting arguments;
- keychain use;
- file permissions of stored connections (`0600`) and of the thumbnail cache (`0700` folder, `0600` files);
- the search index, which is kept in memory only.

## Known gaps

- No independent review or fuzzing of the parsers. They come from third-party crates: `zip`, `tar`, `sevenz-rust2`, `suppaftp` listings and `russh`.
- RAR size checks trust the archive's declared sizes, because `unrar` does the writing.
- Symlinks inside archives and downloaded server trees are recreated as they are, including absolute targets or targets that point outside the folder, as `tar` and `unzip` do. fex never writes through them, and copies and uploads keep them as links, but other programs that follow them may.
- RAR extraction relies on the installed `unrar`. Its path and symlink handling is unrar's: use a current version.
- If no system keychain is available, S3 secret keys stay in fex's config file `s3` (mode `0600`), like `~/.aws/credentials`, and fex shows a warning.
- Passwords are not zeroed in memory.
- Thumbnails of files on encrypted volumes or network shares are written to `~/.cache/thumbnails`, as other file managers do.
- `.desktop` files and scripts are opened with the system's default application. Downloaded copies have no execute bit, but local ones behave as in any file manager.
- SSH host certificates, `ProxyJump` and `Match` blocks from `~/.ssh/config` are not supported.

## Reporting

Please open a GitHub issue. For anything sensitive, open an issue that asks for a private contact and leave out the details.
