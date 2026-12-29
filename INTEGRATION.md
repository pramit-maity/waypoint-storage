# Host integration

## Ownership and trust

Keep one Storage instance per open profile in the trusted browser process. Serialize access with a single owner task or a mutex. The library and CLI deliberately give the native host authority over all sites, including HttpOnly cookies. Do not connect this interface directly to JavaScript, an untrusted renderer or a network port. The component makes no network requests.

Add a path dependency to the host project.

```toml
[dependencies]
waypoint-storage = { path = "../browser-storage" }
```

[The Rust example](examples/embed.rs) uses a private profile. Use Storage::open(path, password_bytes) with a dedicated profile file for persistent data. This signature changed in v2. Storage::migrate_v1(source, destination, password_bytes) copies an old profile to a new file. Use Storage::private for an in-memory profile and drop it when its last private window closes. Storage::apply returns a Reply containing results and Web Storage changes. A host should supply a validated Batch, dispatch changes to other eligible documents only after commit and avoid echoing them to the originator. Storage::apply_at accepts an explicit Unix time in seconds for deterministic testing.

### Connecting to other components later

| Caller | Host responsibilities |
|---|---|
| Network loader | Derive request URL, top-level site, credentials policy and SameSite context for every hop. Pass each eligible Set-Cookie separately. Use the dedicated HTTP cache only for eligible anonymous requests. |
| Navigation and shell | Choose the profile and unique tab ID. Copy session state only when appropriate for the opener. Close tabs, offer site clearing and discard private profiles. |
| Runtime | Derive origins from trusted document state. Map web APIs to allowed commands. Force script mode for document.cookie. Apply sandbox and secure-context checks, deliver events and implement the JavaScript promise and transaction lifecycles. |
| Worker host | Persist validated scope and script URLs. Retrieve them by longest matching scope. Manage script contents, updates, installation, activation and process lifetime separately. |

## Protocol

The CLI reads UTF-8 line-delimited JSON. One line is one batch. Each response contains a results array in operation order and a changes array and an evicted array of storage keys, or an error string. A command error rolls the batch back. A policy refusal represented by false, such as a rejected cookie, is an ordinary result. The broker continues reading after malformed lines and exits unsuccessfully if any line failed. End the input stream to close the process.

A batch needs url and ops. Optional top defaults to the same URL. Optional tab defaults to 0. Storage keys combine the schemeful top-level site and the normalized HTTP(S) origin, including any non-default port. The tab ID additionally scopes session data. An IP address uses the complete host. The public suffix list is bundled through psl. File, data and credential-bearing origins are rejected. A simplified secure-context check is enforced for files, named caches and worker registrations. The host must check the full ancestor chain.

```json
{"url":"https://widget.example/","top":"https://shop.example/","tab":17,"ops":[{"op":"local","action":{"get":"theme"}},{"op":"estimate"}]}
```

### Operation examples

Each example below is a member of ops. The same action shape works for local and session.

```json
[
  {"op":"local","action":{"set":["theme","night"]}},
  {"op":"session","action":{"get":"cart"}},
  {"op":"local","action":{"key":0}},
  {"op":"local","action":"length"},
  {"op":"local","action":"keys"},
  {"op":"local","action":{"remove":"theme"}},
  {"op":"local","action":"clear"},
  {"op":"cookie_set","line":"language=bn; Secure; Path=/; Max-Age=600","script":false},
  {"op":"cookies","script":true},
  {"op":"cookies","cross_site":true,"navigation":true}
]
```

For cookies, url is the request URL. Set cross_site for a cross-site initiator. Set navigation only for a safe top-level navigation. For a new top-level navigation, top denotes the destination site. The implementation blocks unpartitioned third-party cookies, requires Secure and SameSite=None for embedded cross-site partitioned writes and enforces prefix, domain, path, expiry and HttpOnly restrictions. Explicit session cookies remain in memory. Persistent lifetimes are capped at 400 days. There are limits of 3,000 cookies, 180 per domain and partition, and 4,096 bytes per header. Date parsing accepts HTTP dates. Legacy parsing, browser preference exceptions, Storage Access grants and eviction heuristics remain incomplete.

### Indexed record operations

```json
[
  {"op":"db","name":"shop","action":{"upgrade":{"version":1,"stores":[{"name":"orders","auto":true,"key_path":"id","indexes":[{"name":"by_ref","path":"ref","unique":true}]}]}}},
  {"op":"db","name":"shop","action":{"put":{"store":"orders","value":{"ref":"A1","total":20},"add_only":true}}},
  {"op":"db","name":"shop","action":{"scan":{"store":"orders","index":"by_ref","range":{"lower":"A","upper":"B","upper_open":true},"limit":25}}},
  {"op":"db","name":"shop","action":{"get":{"store":"orders","key":1}}},
  {"op":"databases"}
]
```

Use a larger version for schema changes. Supply complete index definitions for each changed store, with optional multi and unique flags. Use drop_stores to drop named stores. Put accepts an external key for out-of-line keys. Other actions include count, delete, clear and delete_db. Range boundaries default to closed. Scan supports reverse and unique. It returns key, primary and value for each row. Supported keys include numbers, strings, arrays, dates as {"$date":1234} and binary as {"$binary":"AQI="}. Dates use milliseconds since the Unix epoch.

Key paths may be dotted strings or arrays of strings. Compound key paths cannot use auto-generation or multiEntry. The query action takes the scan parameters and a select field of keys, values, records, first, first_key or count. Offset and limit apply to returned rows. Count covers the full filtered set. Inspect returns a found flag to distinguish a missing record from a saved JSON null. Delete_range removes primary keys in a range. Update requires an existing record and preserves its primary key.

A transaction declares its store scope. An out-of-scope request, failed uniqueness constraint, explicit abort, or write in read_only mode rolls back the enclosing batch. Schema changes use upgrade separately. Existing stores can add or remove indexes. Use schema to read the version and definitions.

```json
{"op":"db","name":"shop","action":{"transaction":{"stores":["orders"],"read_only":true,"requests":[{"query":{"store":"orders","index":"by_ref","select":"keys","limit":20}},{"inspect":{"store":"orders","key":1}}]}}}
```

Put_clone accepts a graph with a numeric root and an array of tagged nodes. Links are zero-based indices. For an out-of-line store, this can preserve shared objects, cycles, map entries, sets, date and integer tags, buffers, typed-array slices, Blob bytes and file metadata. Reads return a $clone envelope. Use the native Boa bridge below for live values. JSON input itself never executes JavaScript. See [the graph types](src/graph.rs) and [the graph round trip](tests/v2.rs).

```json
{"op":"db","name":"shop","action":{"put_clone":{"store":"misc","key":1,"graph":{"root":0,"nodes":[{"object":{"self":0,"data":1}},{"array_buffer":"AQI="}]}}}}
```

The example requires an out-of-line misc store. The Rust APIs below support live cloning, scheduling and upgrade notifications. Secondary ordering is built in memory. Profile large datasets before embedding this design.

### Caches, virtual files and worker metadata

```json
[
  {"op":"cache","action":{"put":{"name":"offline","request":{"url":"/menu"},"response":{"body":"Tea"}}}},
  {"op":"cache","action":{"match":{"name":"offline","request":{"url":"/menu"}}}},
  {"op":"http","action":{"store":{"request":{"url":"/news"},"response":{"body":"News","headers":{"Cache-Control":"max-age=60","ETag":"v1"}}}}},
  {"op":"http","action":{"lookup":{"url":"/news"}}},
  {"op":"file","action":{"write":{"path":"icons/a.bin","base64":"AQI="}}},
  {"op":"file","action":{"read":"icons/a.bin"}},
  {"op":"worker","action":{"register":{"scope":"/","script":"/worker.js"}}},
  {"op":"worker","action":{"lookup":"/menu"}}
]
```

Cache Storage supports open, has, names, delete, keys, put, match and remove. Match and remove accept options named ignore_search, ignore_method and ignore_vary. Omit the name on match to search in cache creation order. Response body is text unless base64 is true. The host supplies filtered responses and applies CORS. Streaming, opaque responses and live cache handles are outside this implementation.

### HTTP revalidation

Storage::fetch_get(page, top, request, send) implements a synchronous anonymous same-origin GET through a caller-provided Rust transport. See [the loopback example](tests/revalidation.rs). The host must enforce redirects, network policy, response filtering and size bounds. This helper verifies stale entries synchronously even if asynchronous refresh would be allowed.

For an event-driven loader, use the HTTP operations directly.

1. Use lookup with the original request. Handle fresh, stale_allowed, gateway_timeout and miss. The latter requires a network fetch followed by store.
2. For stale and stale_while_revalidate, save the validation_id. Merge the supplied conditional headers into the outgoing request. Only stale_while_revalidate allows returning its cached body during this refresh.
3. Pass revalidate the original request, saved validation_id and network response. A matching 304 merges allowed metadata and reuses the stored body. A 200 replaces the cached representation if eligible. If the state is retry, fetch the full representation without conditions. If it is network, deliver the actual network response. If an old validation ID was rejected, perform a new lookup.
4. Pass failed the original request and validation_id on transport failure. Use a stale response only when the result is stale_if_error. A failed or expired validation never authorizes arbitrary reuse.
5. After an unsafe request, pass the request and response to invalidate_after. A successful result invalidates matching target, Location and Content-Location URLs on the same origin. Invalidate also accepts an explicit URL.

The policy handles Age, Date, Expires, max-age, min-fresh, no-cache, no-store, only-if-cached, max-stale, must-revalidate, Vary, entity tags, Last-Modified and bounded stale extensions. The Last-Modified heuristic is capped at a day. Ambiguous 304s fall back to a full request. The default private cache accepts same-origin anonymous requests. The v4 host APIs below add account partitions, conditional responses, partial data and HEAD handling.

### Origin-private files

All bytes stay in the encrypted profile or private memory. No host filesystem paths are exposed. A slash separates path components. Dot segments, absolute paths, empty segments and backslashes are rejected. Write replaces a file. Mkdir supports parents. Entries takes a directory path or an empty string for the root. Stat reports file size or directory kind. Copy and move operate on trees and require a free destination. Remove accepts recursive. The v1 list, delete and read commands remain available.

```json
[
 {"op":"file","action":{"mkdir":{"path":"notes","parents":true}}},
 {"op":"file","action":{"open":{"path":"notes/today","create":true}}}
]
```

Use the returned handle in subsequent commands in the same process, origin, top-level site and tab. The first handle in a new session is 1.

```json
[
 {"op":"file","action":{"access":{"handle":1,"action":{"write":{"at":4,"base64":"AQI="}}}}},
 {"op":"file","action":{"access":{"handle":1,"action":{"read":{"at":0,"length":6}}}}},
 {"op":"file","action":{"access":{"handle":1,"action":{"truncate":2}}}},
 {"op":"file","action":{"access":{"handle":1,"action":"close"}}}
]
```

Omit at to use the cursor. Extension zero-fills gaps. Size returns the byte length. Flush participates in the enclosing atomic commit. Close or close_tab releases handles. Shared read_only handles cannot write. A read-write access handle is exclusive against other access handles and mutations. Handles expire when the owning process ends. The maximum is 256 handles and a 24 MiB raw extent, further limited by the encoded bucket quota. This is a virtual origin-private filesystem. The external broker described below is separate. A trusted browser host manages its permission and tab lifecycle.

Worker actions include register, lookup, list and unregister. Only validated registration metadata is retained. Only same-origin script and scope URLs within the default script directory are allowed.

### Host administration

These are separate lines sent directly to the CLI by the host. The final two operations erase data.

```jsonl
{"admin":"inventory"}
{"admin":"clone_tab","from":1,"to":2}
{"admin":"close_tab","tab":2}
{"admin":"clear_site","top":"https://shop.example/"}
{"admin":"clear_all"}
```

Site clearing removes partitions under the selected top-level site, matching tab data and cookies owned by that domain or partitioned under that site. Cookie domain clearing also affects matching domains on the other scheme. Other sites' embedded origin partitions under different top-level keys are retained. Deletion is logical. Database pages, backups and operating-system swap may retain data. Private mode uses an in-memory database with no profile path.

### Limits and persistence

Default logical limits are 5 MiB for each Web Storage area, 32 MiB per encoded origin bucket, 256 MiB for durable profile rows and 64 MiB for tab storage including estimated overhead. Local and session keys and values count UTF-16 bytes. Estimate excludes cookies and reports tab usage separately. Storage::set_limits customizes these limits. A batch accepts up to 512 commands and 32 MiB of encoded input. File and cache bodies are buffered. Quotas do not cap filesystem allocation, process memory or database overhead.

A redb transaction commits the modified origin bucket and persistent cookies together. Tab storage, session cookies and change records become visible after a successful commit. The design favors correctness and isolation for small profiles. Each transaction decodes an origin bucket, so high-throughput browser integration needs further profiling.  Use a trusted private directory, keep test profiles separate and back up a closed profile before upgrades.


## Encryption, migration and eviction

Persistent profiles use RustCrypto Argon2id v1.3 with 19,456 KiB of memory, two passes, one lane and a random 16-byte salt. XChaCha20-Poly1305 protects both the directory and each record. Each encryption uses a fresh 24-byte nonce. The record number is authenticated as associated data. Replacement records receive fresh numeric slots. The public salt, file structure, approximate sizes and update patterns remain observable. The system cannot detect restoring an entire older valid file. Protect backups independently. Only the browser host should retain the secret. Neither terminal output nor command history is an appropriate place for it.

For a trusted process using pipes, add --password-stdin after --profile FILE or --migrate OLD NEW. The first UTF-8 line is the password, followed by the ordinary JSON commands. Do not place a real password in a script, command line, argument or diagnostic log. The interactive prompt is the default. Private mode generates a disposable memory-only key.

Profile limits measure encoded plaintext payload sizes and key lengths. Under pressure, user-data writes can discard replaceable HTTP responses in the current partition, stale first. If a growing profile exceeds its budget, the engine chooses other least-recently-used buckets, excluding the active partition, persistent partitions, scheduled transactions, open file handles and the cookie jar. The entire eviction plan and the incoming write commit together. A failed plan discards no data. Last access and persistence preferences survive restarts. Session values remain tied to tab lifetime.

The host must authorize persistent storage before sending {"op":"persist","enabled":true}. Query it with {"op":"persisted"}. Private profiles decline persistence. An explicit clear still applies to persistent storage. Eviction is based on configured quotas, with no OS disk-pressure observer or interactive browser permission UI.

## V4 host APIs

### Live values and database requests

Create a dedicated Boa context for a trusted document boundary. Call `structured::install(&mut context)` before page code runs. It installs structuredClone, MessageChannel, MessagePort, Blob, File, DOMException, ImageData, DOMPoint and DOMRect bindings. Use a fresh context when a document navigates. Handle JS errors and run the Boa job queue in the browser's event loop. The CLI executes only its built-in probes.

`structured::serialize` produces an owned graph that may cross threads. `structured::deserialize` rebuilds values in an initialized destination context. Links preserve identity and cycles. Keys and strings in plain objects retain raw UTF-16 units. Supported values include numbers with negative zero and NaN, BigInts, boxed primitives, sparse arrays, dates, regular expressions, errors with causes, maps, sets, views, typed arrays including Float16Array, fixed and resizable ArrayBuffers, Blob and File bytes, and DOMException. Uncloneable values such as functions, symbols, proxies and weak collections produce DataCloneError. ArrayBuffer and live MessagePort transfers detach the source after successful graph construction and validation. Queued port messages follow the endpoint to the receiver. Port postMessage copies data immediately, and delivery uses the Boa job queue. Port bindings are local to the context. Persisting a port raises DataCloneError. Persistence copies data without detachment.

To use the asynchronous store, create an out-of-line object store, give its Storage instance to `Scheduler::new`, and call `structured::async_store::bind(&mut context, scheduler.clone(), scope, "shop", "items")`. The trusted host supplies the origin, top-level site, tab ID, database and store. Do not reuse a bound context across unrelated documents. The following JavaScript illustrates the three Promise helpers.

```js
const original = { bytes: new Uint8Array([5, 9]) }
original.self = original
const pending = waypointPut("demo", original)
original.bytes[0] = 0
await pending
const copy = await waypointGet("demo")
console.assert(copy !== original && copy.self === copy && copy.bytes[0] === 5)
await waypointDelete("demo")
```

See [the encrypted round trip](tests/v3.rs) for the complete host setup, shutdown, reopen and new-realm read. Use the helpers with dedicated graph records. A missing key resolves to undefined. String keys use the store's UTF-8 key format. A lone surrogate is supported in a cloned value but rejected as a database key.

The graph has a 100,000-node cap, a traversal depth limit of 192, a 24 MiB buffer limit and a 32 MiB serialized budget before profile overhead. Blob and File are in-memory representations with text and arrayBuffer readers. Blob supports slice, bytes, text and arrayBuffer. The pixel binding handles 8-bit RGBA data with sRGB or Display P3 metadata. Geometry bindings cover mutable point and rectangle fields. Streams, OffscreenCanvas, GPU and media objects, CryptoKey, shared memory, cross-worker channels and platform handles need additional providers. Error stacks, custom built-in accessors, proxies, length tracking on resized views, cross-realm edge cases and full Web IDL behavior are outside the verified subset. A dedicated process sandbox and resource limits are still needed before running untrusted pages.

### Scheduling

`Scheduler::begin` queues immediately. Await the ticket with `wait()`. Overlapping readers can run together. Earlier overlapping writes block later readers and writers. Disjoint scopes can progress independently. A single profile worker executes requests and durable commits. Each transaction reads its own staged changes. A commit replays only the write log onto the current partition so a disjoint commit survives. A failed request, explicit abort or dropped lease discards uncommitted data. Check the commit result for quota or persistence errors. A submitted commit may finish after a caller stops waiting.

Use `connect` to hold an open connection lease. A version change waits for active transactions and connections on the same database and partition. Await `version_change()` on the connection and release it when ready. A blocked ticket exposes `blocked()`. Drop a pending ticket to cancel it. Shut down after releasing every lease to recover the Storage instance. Route other direct profile work through the owner. Use Scheduler::apply for other batches during active leases. It rejects raw database operations to prevent bypassing locks. Permission-management methods requiring mutable Storage still need the profile owner back.

There are at most 256 active plus queued leases in the worker and 512 requests per transaction. The host must bound submission and memory use. Each transaction snapshots a database and scans build ordering in memory. The Rust API exposes explicit lifetimes. The Promise helpers commit one request at a time. For the browser-facing IndexedDB API use the factory below. Keep request handling, rendering and storage work on appropriate threads.

### IndexedDB in JavaScript

After installing the live-value bindings, call `structured::idb::install(&mut context, scheduler.clone(), scope)`. Use one fresh context per trusted document. Scope is a Batch with no commands, populated by the trusted browser. The caller drives Boa jobs. See the executable's check_v4 function for a working host and [web4.json](tests/web4.json) for reproducible scripts.

The native Rust factory exposes indexedDB.open, deleteDatabase, databases and cmp, plus IDBKeyRange constructors. The event path supports request success and error handlers, listener registration and removal, propagation, preventDefault and stopPropagation, and transaction complete and abort handlers. An uncanceled request failure aborts staged work. A canceled failure restores the request savepoint. The callback can issue follow-up requests. The host queues a Promise checkpoint before testing for auto-commit.

Version changes send versionchange to open connections in this context. A close during the handler releases the connection. Outstanding connections receive a blocked notification on the open request. Closing the last connection resumes the queue. The version change commits schema and data together. Object stores accept graph values and support inline, compound and generated keys. The index and cursor adapters support unique and multiEntry indexes, key limits, next and previous directions, advance, continue, update and delete. The Rust scheduler serializes durable writes.

The direct JS bindings are a subset of the Web IDL interfaces. Connection notifications operate within one context. A browser with multiple runtimes must coordinate connection ownership across them. Cursor movement rescans records and returns a new wrapper. Arbitrary microtask nesting, task-source ordering, request-property descriptors, cursor identity, complete type conversion and the full IndexedDB Web Platform Tests remain unverified. Large projection and savepoint costs merit profiling. The Promise adapter remains available separately.

### External file permissions

Create one `external::Broker` per browser profile. The host must derive secure document identity, validate a real user gesture, restrict sensitive directories and confirm the requested mode. Windows hosts can call `pick` for a native file or directory chooser. Write access requests a second confirmation. Hosts with their own UI may pass the approved absolute path to `grant_file` or `grant_folder`. These functions are privileged. A boolean supplied by page code is never valid evidence of a user gesture.

A token is bound to the origin, top-level site and tab. Use `query` for Granted, Prompt or Denied. A read-only token cannot be elevated in place. Prompt again for a fresh grant. For direct file access pass an empty component slice. For a directory pass separate names such as `&["notes", "draft.txt"]`. Directory access uses a capability handle and no-follow child opens. Unix checks reject multiply linked children. Creating a new child is allowed with write permission. To overwrite an existing file the user selects it directly. Calls buffer at most 32 MiB of file data.

Call `revoke`, `close_tab` or `clear` on permission withdrawal, navigation or teardown. External changes affect real files independently of the encrypted profile. They are outside storage rollback. Direct replacement can leave partial data on an I/O failure. Optional durable grants and chunked access are described below. Full permission UI, atomic replacement, OS change tracking, hostile path races and Windows reparse-point behavior require further work or testing. No file grant can be created via JSON input.

### Remembering an external grant

Create a live grant through the broker first. Only after separate consent to remember that selection may the trusted UI call `broker.remember(&mut storage, &scope, handle, true)`. It returns an opaque ID. The encrypted profile stores the canonical path, mode, type, device, file ID and creation time when available. Private profiles refuse durable grants. The legacy importer rejects plaintext profiles containing permission records.

At the next visit use Storage::saved_permissions for this origin and Broker::restore with the selected ID. The broker opens an OS handle using the original access mode and checks identity before returning a fresh tab handle. A missing, changed or inaccessible selection can fail. A remembered choice does not extend OS rights. File identifiers can be recycled on some filesystems. An old backup can restore old decisions. Offer explicit review and revocation in the browser UI.

Broker::revoke removes a single live handle. Broker::forget removes the durable decision and associated handles in the same broker. Use one broker per profile and call Broker::clear_site to clear live and stored access together. Use close_tab when navigating away. No grant management is exposed through JSON or untrusted JavaScript.

Broker::entries lists direct children. Broker::read_at and write_at support selected-file operations up to 8 MiB per call. Repeat with explicit offsets for larger files. Each call checks permission. Writes can extend at EOF. They do not create sparse gaps. [The v4 tests](tests/v4.rs) exercise restart, replacement, private mode, clearing and chunk boundaries.

### HTTP representation cache

Pass wire-representation bytes in the response. Set base64 for binary bodies. Use `cache::headers` to combine supported repeated list fields and reject conflicting lengths and ambiguous singleton duplicates. Deliver Set-Cookie independently. The private cache handles quoted directives, a corrected response age via `store_timed` with Unix request_time in seconds, selected redirects and negative responses, Vary, stale extensions and conditional responses. Fresh GETs can satisfy HEAD. A HEAD update with matching validators and consistent length refreshes the existing GET body. A conflicting validator invalidates it.

Supported ranges include single, suffix, open-ended, unsatisfiable and multipart requests up to 16 spans. Range outputs use base64. Each stored 206 fragment requires a matching range and a strong entity tag. An incoming multipart body is staged as a unit and validated before the cache publishes any part. The cache checks length, matching overlaps, Vary, coding and total extent before assembly. Gaps never yield a complete cached body. A miss goes back to the transport.

Ordinary credentialed requests bypass the default cache. Trusted hosts can use the `account` wrapper for a separate private credential epoch. The value is an opaque 32-hex-character host identifier. Generate a new random identifier when the authenticated principal, cookies, authorization or privilege boundary changes. Never derive scope from a claimed page identity or store credentials in the identifier. Clear the old epoch at sign-out. If you cannot maintain that boundary, use the default bypass. Unsafe-method invalidation covers all epochs.

```json
{"op":"http","action":{"account":{"epoch":"0123456789abcdef0123456789abcdef","operation":{"lookup":{"url":"/inbox"}}}}}
```

The example epoch is test data. Keep account routing inside the host. Anonymous fetch_get uses its caller's transport. The cache does not implement a shared proxy, a complete Fetch pipeline, cross-origin response filtering, unbounded streaming, every cache extension, or all conditional and stale combinations. Some cases fall back to network. The tests cover selected behaviors, not an exhaustive RFC conformance suite.

Use Storage::fetch_with_mode for Default, NoStore, Reload, NoCache, ForceCache and OnlyIfCached. NoStore bypasses reading and saving. Reload bypasses reading and can update an entry. NoCache requests validation. ForceCache and OnlyIfCached allow stale entries where directives permit. OnlyIfCached returns status 504 on a miss and never invokes the transport. Existing explicit request constraints take priority.

Multipart input accepts up to 16 matching byte ranges. The parser reads each part by its declared extent, checks the closing boundary and total, and stages the changes before publishing. It rejects unsupported part fields, inconsistent media types, unrequested ranges, weak validators and encoded multipart bodies. Changed Vary fields or an incompatible Content-Encoding on a 304 force a full retry. The transport is still responsible for network access, redirect handling, request credentials, content decoding and cross-origin security policy.
