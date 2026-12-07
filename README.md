<img src="assets/icon.svg" width="64" height="64" alt="">

# Pinion

Pinion is a Rust desktop download manager powered by aria2. Add HTTP, HTTPS, and FTP links, magnet links, or local `.torrent` files. The queue shows progress, speed, and estimated time remaining, with controls to pause, resume, retry, and remove downloads.

## Run from source

Install Rust 1.89 or newer and put `aria2c` on your `PATH`. The desktop window uses OpenGL.

```sh
cargo run --locked
```

If aria2 is installed in a different location, set `PINION_ARIA2` to the executable path before launching Pinion. On Arch Linux and CachyOS, the package is `aria2`.

## Use Pinion

1. Select **Add downloads** (Ctrl+N, or Cmd+N on macOS). Paste one link or local `.torrent` path per line, or drag `.torrent` files into the window.
2. Set the destination for the batch, then select **Add to queue**. Change the default destination or simultaneous download limit in **Settings**.
3. Select a row to inspect the transfer and see its available actions. Removing an entry keeps its files on disk.

Pinion manages a local aria2 process and shuts it down when you close the app. It restores unfinished and paused jobs on launch and keeps the most recent 500 finished entries. Torrents stop seeding once the download finishes.

## Verification

With `aria2c` on `PATH` or `PINION_ARIA2` set, run the integration test against a loopback HTTP server and a local torrent fixture.

```sh
cargo test --locked -- --include-ignored
```

See [PLAN.md](PLAN.md) for the first release scope and implementation plan.
