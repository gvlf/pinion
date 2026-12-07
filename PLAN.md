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

The first release uses an installed `aria2c` executable. Packaging installers, browser integration, and connecting to remote aria2 servers are outside this release.
