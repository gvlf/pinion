# Pinion implementation plan

Pinion is a Rust desktop download manager. It starts and manages an aria2 process and uses its JSON-RPC API to control transfers.

## First release

- Add one URL or a batch of HTTP, HTTPS, and FTP URLs, magnet links, or local `.torrent` files. Choose a destination for each batch.
- Find downloads by name and filter the queue by status. See progress, transferred size, speed, and ETA. Inspect a download’s files, error, and save location.
- Pause, resume, and remove downloads. Retry failed downloads and open a downloaded file or its folder. Removing an entry keeps files on disk.
- Remember the default download folder, concurrency limit, and download history. Restore unfinished jobs through aria2’s saved session.
- Show a recovery action if the local aria2 executable or RPC connection is unavailable.

## Build order

1. Define the transfer model, persistent storage, and worker commands. Start aria2 with authenticated RPC on a loopback port and give it a private session file.
2. Connect queue polling and transfer actions to the worker. Save settings, transfer history, and unfinished jobs across restarts.
3. Build the egui desktop window, transfer list, details, add dialog, and settings. Keep disk, process, and network operations off the UI thread.
4. Verify the app builds and opens. Exercise a local HTTP transfer, pause and resume, restart recovery, failed transfer retry, and removal with real aria2.

The first release used an installed `aria2c` executable.

## Portable releases and updates

1. Publish standalone Windows and Linux x86-64 Pinion binaries from tagged GitHub Actions builds. The release also carries one aria2 binary per platform, the pinned aria2 source, and SHA-256 checksums.
2. On the first launch of a packaged build, download the matching aria2 binary into Pinion’s user data directory. Verify the size and SHA-256 digest from GitHub before installing it. Reuse an existing installation when offline.
3. Check GitHub for newer Pinion and aria2 versions at launch and from Settings. Ask before either update. Stage the new aria2 beside the running version so it applies at the next launch without interrupting transfers. Replace the portable Pinion binary only when the user chooses to install its update.
4. Verify actual Windows and Linux binaries, Linux GUI provisioning, interrupted and invalid downloads, and session recovery.

## What to build next

| Priority | Feature | Why it belongs in Pinion |
| --- | --- | --- |
| 1 | Clipboard capture and browser handoff | Passing a link from where it was found is the most frequent action. |
| 2 | Queue priorities, pause all, and speed limits | Give users control when several large transfers compete for bandwidth. |
| 3 | Completion notifications and optional tray mode | Keep long transfers visible without leaving the main window open. |
| 4 | Per-download options | Add checksums, mirrors, and connection limits without changing global defaults. |
| Later | Signed Windows installer and Linux desktop packages | Improve installation and desktop integration once the portable releases are established. |
