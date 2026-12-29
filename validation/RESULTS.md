# Waypoint Storage 0.4.0 verification

The runtime checks used Linux x86-64, Rust 1.100.1, the same Cargo.lock, two build profiles and different test concurrency. The Windows x64 package was cross-compiled. Native execution and Windows file-picker behavior remain unverified.

| Check | Debug, 1 test thread | Release, 4 test threads |
|---|---:|---:|
| Rust tests | 79 passed | 79 passed |
| Executable self-test | 12 / 12 | 12 / 12 |
| Disposable profile demo | 4 / 4 | 4 / 4 |
| Baseline command checks | 127 / 127 | 127 / 127 |
| Original live JavaScript clone cases | 43 / 43 | 43 / 43 |
| New JavaScript cases | 38 / 38 | 38 / 38 |
| Matching results with Chromium 156.0.8078.79 | 208 / 208 | 208 / 208 |
| Matching results with Firefox 153.5.1esr | 207 / 208 | 207 / 208 |

These groups overlap. Counts cover selected fixtures and cannot establish universal compatibility. [The comparison table](COMPARISON.md) lists all results. [Debug](debug/) and [release](release/) folders contain raw values, test logs and executable output. The logs use relative build paths and omit Cargo lock-wait lines.

## Difference worth checking

The Display P3 ImageData case checks a pixel, dimensions and color-space metadata. All three engines preserved the tested pixel and dimensions. Waypoint and Chromium retained display-p3. Firefox reported an undefined colorSpace both before and after cloning. The original assertion stays in the test set. A separate diagnostic recorded a view offset of 4 after cloning in Firefox and Waypoint, and 0 in Chromium. That offset was outside the 208 assertions. No color-conversion accuracy, HDR or monitor output claims follow from a metadata comparison.

## What the comparison measures

The 127 baseline cases compare Waypoint commands with corresponding browser API operations. They include 13 localStorage, 13 sessionStorage, 10 cookie, 48 IndexedDB, 19 Cache Storage and 24 origin-private file operations.

The 43 clone scripts and 38 v4 scripts run in a Boa context with native Rust bindings and in both reference browsers. The v4 fixtures cover message queues and port transfer, buffer detachment, recoverable and fatal request errors, upgrade blocking, version notifications, cursor mutation, range queries, key generation, multiEntry and compound indexes, snapshot isolation, ImageData, geometry and Blob/File values. See [the exact v4 scripts](../tests/web4.json).

The comparison checks case order, name, area and JSON result across both runs. Chromium and Firefox used fresh profiles and a local loopback page. The headless environment used reduced sandbox settings for the isolated local test. It did not load arbitrary websites or personal browser profiles.

## What was tested separately

The 79 Rust tests include 67 earlier tests and 12 additions. [The new tests](../tests/v4.rs) cover encrypted durable permission recovery, consent and private-profile rejection, changes of origin, file replacement, site clearing, chunk reads and writes, revocation, multipart response assembly, binary parts, malformed endings, atomic rejection, cache-only misses, reload, bypass, conditional validation and changed representation metadata. One executable test also checks the web4 suite.

The HTTP cache uses synthetic inputs and an existing [local network validation test](../tests/revalidation.rs). Browser Cache Storage is a different API. File-grant tests exercise actual disposable files and directories on Linux. Origin-private file comparisons do not validate the host file chooser. These tests cannot establish full RFC compliance, general JS engine equivalence, cross-process isolation or production security.

## Windows and static checks

[Windows build log](windows.log) includes test binary compilation and executable imports. [The SHA-256 checksum](SHA256SUMS) identifies the supplied unsigned executable. Unix-only link tests are platform gated. There was no native Windows host here. Run the self-test on a Windows machine before relying on this build. Formatting and Clippy were checked with warnings denied for Clippy.

## Reproduce

From the extracted source folder, use the locked dependencies.

```powershell
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --test-threads=1
cargo test --release --locked -- --test-threads=4
cargo run --release --locked -- --self-test
cargo run --release --locked -- --check
cargo run --release --locked -- --check-v3
cargo run --release --locked -- --check-v4
cargo run --release --locked --example reference
```

Open the printed loopback URL in a disposable browser profile. The one-shot server prints one JSON report and exits. Restart it for each browser. Use a normal browser sandbox. Compare each browser's cases, extra and v4 arrays against the cases arrays in storage.json, clone.json and web4.json respectively, using only area, name and result. Inspect imageProbe separately.

## Reference material

- [HTML structured serialization](https://html.spec.whatwg.org/multipage/structured-data.html) and [web messaging](https://html.spec.whatwg.org/multipage/web-messaging.html)
- [Indexed Database API](https://w3c.github.io/IndexedDB/)
- [File System Access](https://wicg.github.io/file-system-access/) and [File System Standard](https://fs.spec.whatwg.org/)
- [RFC 9110, HTTP semantics](https://www.rfc-editor.org/rfc/rfc9110.html) and [RFC 9111, caching](https://www.rfc-editor.org/rfc/rfc9111.html)
- [Boa 0.22.0](https://docs.rs/boa_engine/0.22.0/boa_engine/) and [cap-std](https://docs.rs/cap-std/3.4.6/cap_std/)

See [host APIs and remaining limits](../INTEGRATION.md#v4-host-apis) for the integration boundary.
