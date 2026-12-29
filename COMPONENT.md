# Waypoint Storage 0.4.0

Component 12 is a standalone Rust library and command-line app. It has its own embedded Boa JavaScript context for structured cloning. The other eleven browser components are unchanged. This build includes source, a locked dependency graph, an unsigned Windows x64 executable, test fixtures and local verification logs.

## What changed

| Area | New work | Where to start |
|---|---|---|
| Structured cloning | Transfer MessagePorts and queued messages, clone ImageData, DOMPoint and DOMRect, read and slice Blob and File data | [Live ports](src/structured/ports.rs) and [pixel data](src/structured/pixels.rs) |
| IndexedDB | Native JavaScript factory, open and upgrade events, key ranges, cursors, index queries and cancelable errors | [Event binding](src/structured/idb.rs) and [worker](src/scheduler.rs) |
| External files | Opt-in encrypted permissions, reopen after restart, file identity checks, revocation, directory listing and chunked I/O | [Permission broker](src/external/persistent.rs) |
| HTTP | Multipart 206 input, atomic fragment assembly, six cache modes and stricter revalidation | [Cache policy](src/cache.rs) and [byte ranges](src/cache/representation.rs) |

Review the [scope and remaining gaps](INTEGRATION.md#v4-host-apis) before embedding the library. Use test data. This is a development build, with no production security audit.

## Start here on Windows 11

Extract the archive into a fresh folder. Open the extracted browser-storage folder in RSCode or PowerShell. In a terminal in that folder, run

```powershell
.\waypoint-storage.exe --self-test
```

Look for the host OS, twelve PASS lines and 127 / 127 baseline cases. This test creates a temporary encrypted profile, exercises the executable across processes and cleans up its test files. No personal profile, browser installation, Rust installation or network connection is needed. The host self-test was run on Linux. The Windows executable and Windows tests were cross-compiled and still need native runtime verification.

```powershell
.\waypoint-storage.exe --demo
.\waypoint-storage.exe --check | ConvertFrom-Json | Select-Object passed,total
```

The demo shows what survives a restart. The check commands run built-in probes. The browser comparisons use a separate fixture described in the verification report.

The two JavaScript suites run 43 original clone checks and 38 new checks. To see their individual totals, run both commands.

```powershell
.\waypoint-storage.exe --check-v3 | ConvertFrom-Json | Select-Object passed,total
.\waypoint-storage.exe --check-v4 | ConvertFrom-Json | Select-Object passed,total
```

On Windows, the optional `--pick-file` command opens a read-only picker for the local demonstration origin `https://demo.invalid`. Select a small disposable file. The command reads at most 32 MiB plus a size check, prints the byte count, and drops the handle. It never sends the file anywhere.

## Encrypted profiles

Use a new profile or a backup copy for testing. V4 keeps the encrypted container and adds graph types and encrypted permission records. Older clients may reject new records. Avoid switching a live profile between versions.


Disk profiles require a secret of 12 to 4,096 UTF-8 bytes. Use a unique strong passphrase. The prompt hides input. You will need that passphrase each time you open the profile. There is no password recovery. Keep the profile in a user-only local directory. Use disposable data while evaluating this build.

To try saving and reopening test data, use these commands in an interactive terminal. Enter the same passphrase on both runs.

```powershell
$testFile = Join-Path $env:TEMP ("waypoint-" + [guid]::NewGuid() + ".redb")
Get-Content .\examples\write.jsonl | .\waypoint-storage.exe --profile $testFile
Get-Content .\examples\read.jsonl | .\waypoint-storage.exe --profile $testFile
Get-Content .\examples\read.jsonl | .\waypoint-storage.exe --private
$testFile
```

The second process recovers the theme, cookie, worker registration and cached menu. The cart is null because it belonged to the previous process's tab session. An unrelated site and private mode should see no saved values. The last line prints the test database location. The test file remains until you delete it.

### Copy a v1 profile

Close the old application and back up its database first. Substitute your actual source filename and choose a destination that does not exist. The conversion uses a read-only v1 connection and refuses to overwrite a destination.

```powershell
.\waypoint-storage.exe --migrate .\old-profile.redb .\encrypted-profile.redb
```

Keep the original until you verify the copy. **The original v1 file and its backups remain plaintext.** Opening a v1 file directly with v4 returns VersionError. The two formats cannot be used interchangeably.

### Integration and limits

[The host guide](INTEGRATION.md) covers origin and tab scope, new Rust and JSON commands, eviction, encrypted profiles and the HTTP transport callback. Only a trusted host should construct these commands. No production security audit has been performed. Encryption does not protect unlocked memory, exported JSON, a compromised host, or an attacker restoring a previously valid database. File sizes and write patterns can remain visible.

[Verification results](validation/RESULTS.md) distinguish host tests from selected browser comparisons. [All comparison values](validation/COMPARISON.md) and [dependency notices](NOTICES.txt) are included.

## Build from source

Rust 1.100.1 was used with Cargo.lock. An uncached build needs registry access. The storage engine, CLI, reference server and Rust tests use Rust. The browser comparison page uses JavaScript to invoke the installed browsers' APIs.

```powershell
cargo build --release --locked
cargo test --locked
cargo test --release --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo run --locked --example embed
```

For a native Windows build, use the installed Rust MSVC toolchain. The resulting executable is in target\release. The supplied executable was built with the Windows GNU target.
