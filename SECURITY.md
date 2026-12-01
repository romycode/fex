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
| Credentials over plain FTP | FTPS is used first, with certificate verification. Plain FTP only connects after an explicit confirmation, which is stored for that connection. |
| FTP passive mode used to reach other hosts | Data connections go to the control connection's address, not to the address the server announces (NAT workaround). |
| Stored passwords | Kept in the system keychain (Secret Service or macOS Keychain), never in fex's files. In memory they are plain strings until the app exits; they are not zeroed. |
| Opening remote files | They are downloaded to the cache with mode `0644`, without the execute bit, and opened with the default application. |
| Decompression bombs in thumbnails | Files over 64 MiB are skipped. The `image` crate's default allocation limits apply. |
| Huge archives | No size limit. Progress is shown and extraction can be cancelled at any time, but a crafted archive can fill the disk until it is cancelled. |
| `FileManager1` requests from other local apps | The only effect is opening a window at a folder. fex never takes the bus name from another file manager. |

## Known gaps

- No independent review or fuzzing of the parsers. They come from third-party crates: `zip`, `tar`, `sevenz-rust2`, `suppaftp` listings and `russh`.
- No size limit when extracting archives.
- SSH host certificates, `ProxyJump` and `Match` blocks from `~/.ssh/config` are not supported.

## Reporting

Please open a GitHub issue. For anything sensitive, open an issue that asks for a private contact and leave out the details.
