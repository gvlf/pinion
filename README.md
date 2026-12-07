<img src="assets/icon.svg" width="64" height="64" alt="">

# Pinion

Pinion is a Rust desktop download manager powered by aria2. Add HTTP, HTTPS, and FTP links, magnet links, or local `.torrent` files. The queue shows progress, speed, and estimated time remaining, with controls to pause, resume, retry, and remove downloads.

## Download

Get the x86-64 build from [GitHub Releases](https://github.com/gvlf/pinion/releases/latest).

| System | File |
| --- | --- |
| Windows 10 or later | `pinion-windows-x86_64.exe` |
| Linux desktop with glibc 2.35 or later | `pinion-linux-x86_64` |

On Linux, mark the downloaded file executable with `chmod +x pinion-linux-x86_64` and run it. Put the portable executable in a folder you can write to so Pinion can install app updates.

On first launch, Pinion downloads and verifies the matching aria2 executable. Subsequent launches reuse it, including offline. Pinion checks for app and aria2 updates at launch and from **Settings**. Both upgrades require your approval. An aria2 upgrade takes effect after a restart, when Pinion can restore its queue.

## Run from source

Install Rust 1.89 or newer. The desktop window uses OpenGL. For development, put `aria2c` on your `PATH` or set `PINION_ARIA2` to the executable path.

```sh
cargo run --locked
```

To test the release updater from source, launch with `PINION_RELEASE_REPOSITORY=gvlf/pinion`. A `PINION_ARIA2` override keeps using that executable while testing Pinion updates.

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

Pushing a stable tag that matches the version in `Cargo.toml` triggers the release workflow. The release includes the corresponding aria2 source and SHA-256 checksums. See [PLAN.md](PLAN.md) for the implementation plan and feature roadmap.
