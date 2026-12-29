![Waypoint Profile storage · component 12 · 0.5.0 · Profile change → Encrypted store → Saved state](media/route.svg)

[Waypoint Browser](https://github.com/pramit-maity/waypoint-browser)  ·  [Where this fits](https://github.com/pramit-maity/waypoint-browser/tree/v0.5.0/components/browser-storage)  ·  [Source](src/profile.rs)  ·  [Try it](#try-it)

# Profile storage

**Keep bookmarks, history and preferences.** Bookmark a page and reopen the browser. The host restores the bookmark from its encrypted profile. Windows DPAPI protects the local profile key. A private window keeps its browsing state in memory.

## Try it

From this repository’s root, use Rust 1.100.1 with Cargo and the platform build tools. The first build needs registry access.

```sh
cargo run --locked --bin waypoint-storage -- --demo
```

Compare the operations in `examples/write.jsonl` and `examples/read.jsonl`. Use temporary test data and leave your everyday profile untouched.

Run the library tests with `cargo test --locked --lib`.

## Why Rust here

The storage layer uses distinct types for profiles, transactions and queued jobs. Rust can limit which worker owns a write while callers wait for a result, and the shell can omit the optional JavaScript bindings.

## Limits in 0.5.0

The desktop enables a narrower profile interface than the standalone structured clone, IndexedDB, filesystem and HTTP cache tests. Sites cannot access that whole suite. Files saved as downloads survive a private session.

## Read the code

Start with [`src/profile.rs`](src/profile.rs) and [`src/scheduler.rs`](src/scheduler.rs). The [original component guide](COMPONENT.md) preserves earlier examples and verification notes. Its references to bundled executables and previous version numbers describe the earlier distribution. This repository contains source.

**AI-assisted development** · Waypoint used AI assistance for implementation, integration and documentation. This component is the `v0.5.0` snapshot of the matching folder in the browser repository.

[← Web runtime](https://github.com/pramit-maity/waypoint-runtime)  ·  [All twelve components](https://github.com/pramit-maity/waypoint-browser#components)  ·  [Network loader →](https://github.com/pramit-maity/waypoint-loader)
