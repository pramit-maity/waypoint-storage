![Waypoint Profile storage · component 12 · 0.5.0 · Profile change → Encrypted store → Saved state](media/route.svg)

[Waypoint Browser](https://github.com/pramit-maity/waypoint-browser)  ·  [Where this fits](https://github.com/pramit-maity/waypoint-browser/tree/main/components/browser-storage)  ·  [Source](src/profile.rs)  ·  [Why Rust](#why-rust)  ·  [Try it](#try-it)  ·  [Contribute](CONTRIBUTING.md)  ·  [License](LICENSE)

# Profile storage

**Keep bookmarks, history and preferences.** Bookmark a page and reopen the browser. The host restores the bookmark from its encrypted profile. Windows DPAPI protects the local profile key. A private window keeps its browsing state in memory.

## Why Rust

**What if a caller abandons a transaction midway through a write?**

[The scheduler](src/scheduler.rs) returns a ticket while a transaction waits. Waiting consumes that ticket and yields a transaction. Committing or aborting takes ownership of the transaction, so Rust prevents the caller from finishing it twice.

If the live lease is dropped early, it sends an abort request to the worker. [The profile service](src/profile.rs) separately owns the storage handles and session state.

### Why it matters

Ordinary early returns have a cleanup path. The transaction API rules out accidental reuse after commit, while the host controls which profile data reaches disk.

## Try it

From this repository’s root, use Rust 1.100.1 with Cargo and the platform build tools. The first build needs registry access.

```sh
cargo run --locked --bin waypoint-storage -- --demo
```

Compare the operations in `examples/write.jsonl` and `examples/read.jsonl`. Use temporary test data and leave your everyday profile untouched.

Run the library tests with `cargo test --locked --lib`.

## Limits in 0.5.0

The desktop enables a narrower profile interface than the standalone structured clone, IndexedDB, filesystem and HTTP cache tests. Sites cannot access that whole suite. Files saved as downloads survive a private session.

## Read the code

Start with [`src/profile.rs`](src/profile.rs) and [`src/scheduler.rs`](src/scheduler.rs). The [original component guide](COMPONENT.md) preserves earlier examples and verification notes. Its references to bundled executables and previous version numbers describe the earlier distribution. This repository contains source.

## Contributing

Contributions are welcome. Drop a transaction with a pending write and start a second transaction on the same store. Check that the second caller sees no partial update.

[Contribution guide](CONTRIBUTING.md) · [Report an issue](https://github.com/pramit-maity/waypoint-storage/issues) · [License](LICENSE)

**MIT license** · The existing [Storage license](LICENSE) permits use, modification, distribution and sale subject to its notice requirements. Include the copyright and permission notices with copies or substantial portions. Separate licenses continue to govern third-party material.

See this component in the [Waypoint 0.5.0 source tree](https://github.com/pramit-maity/waypoint-browser/tree/main/components/browser-storage).

[← Web runtime](https://github.com/pramit-maity/waypoint-runtime)  ·  [All twelve components](https://github.com/pramit-maity/waypoint-browser#components)  ·  [Network loader →](https://github.com/pramit-maity/waypoint-loader)
