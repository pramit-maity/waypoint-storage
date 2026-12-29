# Case-by-case comparison

Both runs produced the same results. Each row contains a JSON result or the boolean outcome of a specific assertion. The separate raw pixel diagnostic below the table is outside the count. See RESULTS.md for the test scope.

| No. | Area | Case | Waypoint | Chromium | Firefox |
|---:|---|---|---|---|---|
| 1 | localStorage | Starts empty | `0` | `0` | `0` |
| 2 | localStorage | Missing entry | `null` | `null` | `null` |
| 3 | localStorage | Exact Unicode | `"চা 🍵"` | `"চা 🍵"` | `"চা 🍵"` |
| 4 | localStorage | One key by position | `"tea"` | `"tea"` | `"tea"` |
| 5 | localStorage | Overwrite preserves length | `1` | `1` | `1` |
| 6 | localStorage | Overwritten value | `"20"` | `"20"` | `"20"` |
| 7 | localStorage | Empty key and value | `""` | `""` | `""` |
| 8 | localStorage | Prototype property as key | `"safe"` | `"safe"` | `"safe"` |
| 9 | localStorage | Case-sensitive names | `null` | `null` | `null` |
| 10 | localStorage | Missing removal is a no-op | `3` | `3` | `3` |
| 11 | localStorage | Remove an existing key | `null` | `null` | `null` |
| 12 | localStorage | Out-of-range key | `null` | `null` | `null` |
| 13 | localStorage | Clear all keys | `0` | `0` | `0` |
| 14 | sessionStorage | Starts empty | `0` | `0` | `0` |
| 15 | sessionStorage | Missing entry | `null` | `null` | `null` |
| 16 | sessionStorage | Exact Unicode | `"চা 🍵"` | `"চা 🍵"` | `"চা 🍵"` |
| 17 | sessionStorage | One key by position | `"tea"` | `"tea"` | `"tea"` |
| 18 | sessionStorage | Overwrite preserves length | `1` | `1` | `1` |
| 19 | sessionStorage | Overwritten value | `"20"` | `"20"` | `"20"` |
| 20 | sessionStorage | Empty key and value | `""` | `""` | `""` |
| 21 | sessionStorage | Prototype property as key | `"safe"` | `"safe"` | `"safe"` |
| 22 | sessionStorage | Case-sensitive names | `null` | `null` | `null` |
| 23 | sessionStorage | Missing removal is a no-op | `3` | `3` | `3` |
| 24 | sessionStorage | Remove an existing key | `null` | `null` | `null` |
| 25 | sessionStorage | Out-of-range key | `null` | `null` | `null` |
| 26 | sessionStorage | Clear all keys | `0` | `0` | `0` |
| 27 | Cookies | Host-only cookie | `"lang=en"` | `"lang=en"` | `"lang=en"` |
| 28 | Cookies | Unrelated domain rejected | `"lang=en"` | `"lang=en"` | `"lang=en"` |
| 29 | Cookies | HttpOnly via script rejected | `"lang=en"` | `"lang=en"` | `"lang=en"` |
| 30 | Cookies | Other path hidden | `"lang=en"` | `"lang=en"` | `"lang=en"` |
| 31 | Cookies | SameSite None needs Secure | `"lang=en"` | `"lang=en"` | `"lang=en"` |
| 32 | Cookies | Replace value | `"lang=bn"` | `"lang=bn"` | `"lang=bn"` |
| 33 | Cookies | Delete by Max-Age | `""` | `""` | `""` |
| 34 | Cookies | Expires in the past | `""` | `""` | `""` |
| 35 | Cookies | Max-Age overrides Expires | `"fresh=1"` | `"fresh=1"` | `"fresh=1"` |
| 36 | Cookies | Negative lifetime | `""` | `""` | `""` |
| 37 | IndexedDB | Create versioned stores | `1` | `1` | `1` |
| 38 | IndexedDB | Initial inline key | `1` | `1` | `1` |
| 39 | IndexedDB | Next generated key | `2` | `2` | `2` |
| 40 | IndexedDB | Unique index rejects duplicate | `{"error":"ConstraintError"}` | `{"error":"ConstraintError"}` | `{"error":"ConstraintError"}` |
| 41 | IndexedDB | Failed write preserves generator | `3` | `3` | `3` |
| 42 | IndexedDB | Explicit high key | `10` | `10` | `10` |
| 43 | IndexedDB | Generator advances after high key | `11` | `11` | `11` |
| 44 | IndexedDB | Primary key lookup | `{"id":1,"name":"Amy","tags":["a","a","c"]}` | `{"id":1,"name":"Amy","tags":["a","a","c"]}` | `{"id":1,"name":"Amy","tags":["a","a","c"]}` |
| 45 | IndexedDB | Missing primary key | `null` | `null` | `null` |
| 46 | IndexedDB | Count successful writes | `5` | `5` | `5` |
| 47 | IndexedDB | Unique index lookup | `3` | `3` | `3` |
| 48 | IndexedDB | Multientry de-duplication | `2` | `2` | `2` |
| 49 | IndexedDB | Open range start | `3` | `3` | `3` |
| 50 | IndexedDB | Reverse cursor | `11` | `11` | `11` |
| 51 | IndexedDB | Empty open range rejected | `{"error":"DataError"}` | `{"error":"DataError"}` | `{"error":"DataError"}` |
| 52 | IndexedDB | External key rejected on inline store | `{"error":"DataError"}` | `{"error":"DataError"}` | `{"error":"DataError"}` |
| 53 | IndexedDB | Delete an order | `null` | `null` | `null` |
| 54 | IndexedDB | Count after deletion | `4` | `4` | `4` |
| 55 | IndexedDB | Clear records | `null` | `null` | `null` |
| 56 | IndexedDB | Clear preserves generator | `12` | `12` | `12` |
| 57 | IndexedDB | Read array key | `"array"` | `"array"` | `"array"` |
| 58 | IndexedDB | Read number key | `"number"` | `"number"` | `"number"` |
| 59 | IndexedDB | Read date key | `"date"` | `"date"` | `"date"` |
| 60 | IndexedDB | Read binary key | `"binary"` | `"binary"` | `"binary"` |
| 61 | IndexedDB | Read text key | `"text"` | `"text"` | `"text"` |
| 62 | IndexedDB | Key order 1 | `"number"` | `"number"` | `"number"` |
| 63 | IndexedDB | Key order 2 | `"date"` | `"date"` | `"date"` |
| 64 | IndexedDB | Key order 3 | `"text"` | `"text"` | `"text"` |
| 65 | IndexedDB | Key order 4 | `"binary"` | `"binary"` | `"binary"` |
| 66 | IndexedDB | Key order 5 | `"array"` | `"array"` | `"array"` |
| 67 | Cache Storage | Missing cache | `false` | `false` | `false` |
| 68 | Cache Storage | Open named cache | `null` | `null` | `null` |
| 69 | Cache Storage | Known cache name | `["items"]` | `["items"]` | `["items"]` |
| 70 | Cache Storage | Put GET with Vary | `null` | `null` | `null` |
| 71 | Cache Storage | Vary mismatched | `null` | `null` | `null` |
| 72 | Cache Storage | Fragment ignored | `"Tea"` | `"Tea"` | `"Tea"` |
| 73 | Cache Storage | Query required | `null` | `null` | `null` |
| 74 | Cache Storage | Ignore query and Vary | `"Tea"` | `"Tea"` | `"Tea"` |
| 75 | Cache Storage | POST has no default match | `null` | `null` | `null` |
| 76 | Cache Storage | Ignore method | `"Tea"` | `"Tea"` | `"Tea"` |
| 77 | Cache Storage | Partial response rejected | `{"error":"TypeError"}` | `{"error":"TypeError"}` | `{"error":"TypeError"}` |
| 78 | Cache Storage | POST rejected | `{"error":"TypeError"}` | `{"error":"TypeError"}` | `{"error":"TypeError"}` |
| 79 | Cache Storage | Wildcard Vary rejected | `{"error":"TypeError"}` | `{"error":"TypeError"}` | `{"error":"TypeError"}` |
| 80 | Cache Storage | Store 404 response | `null` | `null` | `null` |
| 81 | Cache Storage | Search across caches | `404` | `404` | `404` |
| 82 | Cache Storage | Delete existing response | `true` | `true` | `true` |
| 83 | Cache Storage | Delete absent response | `false` | `false` | `false` |
| 84 | Cache Storage | Delete cache | `true` | `true` | `true` |
| 85 | Cache Storage | Removed cache stays absent | `false` | `false` | `false` |
| 86 | Origin-private files | Absent file | `{"error":"NotFoundError"}` | `{"error":"NotFoundError"}` | `{"error":"NotFoundError"}` |
| 87 | Origin-private files | Write bytes | `null` | `null` | `null` |
| 88 | Origin-private files | Binary round trip | `"AAH+/w=="` | `"AAH+/w=="` | `"AAH+/w=="` |
| 89 | Origin-private files | Truncate file | `null` | `null` | `null` |
| 90 | Origin-private files | Shorter contents | `"AQ=="` | `"AQ=="` | `"AQ=="` |
| 91 | Origin-private files | Root enumeration | `["hello.bin"]` | `["hello.bin"]` | `["hello.bin"]` |
| 92 | IndexedDB v2 | Upgrade with compound key path | `2` | `2` | `2` |
| 93 | IndexedDB v2 | Compound insertion 3 | `["Bob",3]` | `["Bob",3]` | `["Bob",3]` |
| 94 | IndexedDB v2 | Compound insertion 2 | `["Amy",2]` | `["Amy",2]` | `["Amy",2]` |
| 95 | IndexedDB v2 | Compound insertion 1 | `["Amy",1]` | `["Amy",1]` | `["Amy",1]` |
| 96 | IndexedDB v2 | Compound insertion 4 | `{"error":"ConstraintError"}` | `{"error":"ConstraintError"}` | `{"error":"ConstraintError"}` |
| 97 | IndexedDB v2 | Compound primary keys | `[["Amy",1],["Amy",2],["Bob",3]]` | `[["Amy",1],["Amy",2],["Bob",3]]` | `[["Amy",1],["Amy",2],["Bob",3]]` |
| 98 | IndexedDB v2 | Bounded getAll | `[{"author":"Amy","id":1,"title":"A"}]` | `[{"author":"Amy","id":1,"title":"A"}]` | `[{"author":"Amy","id":1,"title":"A"}]` |
| 99 | IndexedDB v2 | Get key by compound index | `["Bob",3]` | `["Bob",3]` | `["Bob",3]` |
| 100 | IndexedDB v2 | Index count | `2` | `2` | `2` |
| 101 | IndexedDB v2 | Unique reverse cursor first record | `["Bob",3]` | `["Bob",3]` | `["Bob",3]` |
| 102 | IndexedDB v2 | Cursor offset | `["Amy",2]` | `["Amy",2]` | `["Amy",2]` |
| 103 | IndexedDB v2 | Cursor update | `["Amy",1]` | `["Amy",1]` | `["Amy",1]` |
| 104 | IndexedDB v2 | Reject a changed cursor key | `{"error":"DataError"}` | `{"error":"DataError"}` | `{"error":"DataError"}` |
| 105 | IndexedDB v2 | Updated secondary index | `{"author":"Amy","id":1,"title":"D"}` | `{"author":"Amy","id":1,"title":"D"}` | `{"author":"Amy","id":1,"title":"D"}` |
| 106 | IndexedDB v2 | Read-only write denied | `{"error":"ReadOnlyError"}` | `{"error":"ReadOnlyError"}` | `{"error":"ReadOnlyError"}` |
| 107 | IndexedDB v2 | Transaction store scope | `{"error":"NotFoundError"}` | `{"error":"NotFoundError"}` | `{"error":"NotFoundError"}` |
| 108 | IndexedDB v2 | Delete key range | `null` | `null` | `null` |
| 109 | IndexedDB v2 | Check remaining keys | `[["Bob",3]]` | `[["Bob",3]]` | `[["Bob",3]]` |
| 110 | Origin-private files v2 | Make directory | `null` | `null` | `null` |
| 111 | Origin-private files v2 | Directory kind | `"directory"` | `"directory"` | `"directory"` |
| 112 | Origin-private files v2 | Write a nested file | `null` | `null` | `null` |
| 113 | Origin-private files v2 | Nested file size | `3` | `3` | `3` |
| 114 | Origin-private files v2 | Directory listing | `{"entry":"file"}` | `{"entry":"file"}` | `{"entry":"file"}` |
| 115 | Origin-private files v2 | Nonempty directory removal denied | `{"error":"InvalidModificationError"}` | `{"error":"InvalidModificationError"}` | `{"error":"InvalidModificationError"}` |
| 116 | Origin-private files v2 | Recursive removal | `null` | `null` | `null` |
| 117 | Origin-private files v2 | Confirm removed directory | `{"error":"NotFoundError"}` | `{"error":"NotFoundError"}` | `{"error":"NotFoundError"}` |
| 118 | Origin-private files v2 | Open sync access handle | `1` | `1` | `1` |
| 119 | Origin-private files v2 | Sparse write | `2` | `2` | `2` |
| 120 | Origin-private files v2 | Length after sparse write | `6` | `6` | `6` |
| 121 | Origin-private files v2 | Sparse zero fill | `"AQAAAAID"` | `"AQAAAAID"` | `"AQAAAAID"` |
| 122 | Origin-private files v2 | Read at specific offset | `"AAI="` | `"AAI="` | `"AAI="` |
| 123 | Origin-private files v2 | Truncate to two bytes | `null` | `null` | `null` |
| 124 | Origin-private files v2 | Flush changes | `null` | `null` | `null` |
| 125 | Origin-private files v2 | File size after truncate | `2` | `2` | `2` |
| 126 | Origin-private files v2 | Close the file | `null` | `null` | `null` |
| 127 | Origin-private files v2 | Read contents after close | `"AQA="` | `"AQA="` | `"AQA="` |
| 128 | clone | cycles | `true` | `true` | `true` |
| 129 | clone | diamond | `true` | `true` | `true` |
| 130 | clone | primitives | `true` | `true` | `true` |
| 131 | clone | sparse | `true` | `true` | `true` |
| 132 | clone | utf16 | `true` | `true` | `true` |
| 133 | clone | numbers | `true` | `true` | `true` |
| 134 | clone | bigint | `true` | `true` | `true` |
| 135 | clone | regexp | `true` | `true` | `true` |
| 136 | clone | date | `true` | `true` | `true` |
| 137 | clone | invalid date | `true` | `true` | `true` |
| 138 | clone | map cycle | `true` | `true` | `true` |
| 139 | clone | set cycle | `true` | `true` | `true` |
| 140 | clone | clamped | `true` | `true` | `true` |
| 141 | clone | aliased views | `true` | `true` | `true` |
| 142 | clone | array types | `true` | `true` | `true` |
| 143 | clone | boxed | `true` | `true` | `true` |
| 144 | clone | error cause | `true` | `true` | `true` |
| 145 | clone | prototype | `true` | `true` | `true` |
| 146 | clone | proto data | `true` | `true` | `true` |
| 147 | clone | getters | `true` | `true` | `true` |
| 148 | clone | getter throws | `true` | `true` | `true` |
| 149 | clone | omit hidden | `true` | `true` | `true` |
| 150 | clone | transfer | `true` | `true` | `true` |
| 151 | clone | transfer unreachable | `true` | `true` | `true` |
| 152 | clone | duplicate transfer | `true` | `true` | `true` |
| 153 | clone | invalid transfer rollback | `true` | `true` | `true` |
| 154 | clone | detached | `true` | `true` | `true` |
| 155 | clone | file | `true` | `true` | `true` |
| 156 | clone | blob | `true` | `true` | `true` |
| 157 | clone | dom exception | `true` | `true` | `true` |
| 158 | clone | clone error class | `true` | `true` | `true` |
| 159 | clone | iterable transfer | `true` | `true` | `true` |
| 160 | clone | resizable array buffer | `true` | `true` | `true` |
| 161 | clone | float16 | `true` | `true` | `true` |
| 162 | clone | circular error | `true` | `true` | `true` |
| 163 | clone | builtin prototype | `true` | `true` | `true` |
| 164 | clone | reject Symbol() | `true` | `true` | `true` |
| 165 | clone | reject ()=>1 | `true` | `true` | `true` |
| 166 | clone | reject new WeakMap() | `true` | `true` | `true` |
| 167 | clone | reject new WeakSet() | `true` | `true` | `true` |
| 168 | clone | reject new Proxy({},{}) | `true` | `true` | `true` |
| 169 | clone | reject Promise.resolve(0) | `true` | `true` | `true` |
| 170 | clone | reject Object(Symbol()) | `true` | `true` | `true` |
| 171 | MessageChannel | transfer preserves port aliases | `true` | `true` | `true` |
| 172 | MessageChannel | queued before transfer | `true` | `true` | `true` |
| 173 | MessageChannel | port without transfer | `true` | `true` | `true` |
| 174 | MessageChannel | port duplicate rollback | `true` | `true` | `true` |
| 175 | MessageChannel | detached port rejection | `true` | `true` | `true` |
| 176 | MessageChannel | message transfers port | `true` | `true` | `true` |
| 177 | MessageChannel | message transfers bytes | `true` | `true` | `true` |
| 178 | MessageChannel | port post snapshots data | `true` | `true` | `true` |
| 179 | IDB events | open upgrade and completion order | `true` | `true` | `true` |
| 180 | IDB events | cancelable request failure | `true` | `true` | `true` |
| 181 | IDB events | uncanceled request abort | `true` | `true` | `true` |
| 182 | IDB events | abort outstanding requests | `true` | `true` | `true` |
| 183 | IDB events | cyclic structured request snapshot | `true` | `true` | `true` |
| 184 | IDB events | upgrade waits for connection | `true` | `true` | `true` |
| 185 | IDB events | version downgrade | `true` | `true` | `true` |
| 186 | IDB events | delete database | `true` | `true` | `true` |
| 187 | IDB events | keys and ranges | `true` | `true` | `true` |
| 188 | IDB events | live cursor delete and advance | `true` | `true` | `true` |
| 189 | IDB events | generated key and unique index | `true` | `true` | `true` |
| 190 | IDB events | multiEntry reverse unique cursor | `true` | `true` | `true` |
| 191 | IDB events | transaction ordering | `true` | `true` | `true` |
| 192 | IDB events | upgrade abort rolls back | `true` | `true` | `true` |
| 193 | Web values | image pixels and independent backing | `true` | `true` | `true` |
| 194 | Web values | image offset and color space | `true` | `true` | `false` |
| 195 | Web values | geometry values | `true` | `true` | `true` |
| 196 | Web values | blob negative slice | `true` | `true` | `true` |
| 197 | Web values | file bytes | `true` | `true` | `true` |
| 198 | Web values | mixed transfer rollback | `true` | `true` | `true` |
| 199 | IDB events | cursor update | `true` | `true` | `true` |
| 200 | IDB events | readonly error | `true` | `true` | `true` |
| 201 | IDB events | invalid key error | `true` | `true` | `true` |
| 202 | IDB events | request event listeners | `true` | `true` | `true` |
| 203 | IDB events | failed add leaves generator unchanged | `true` | `true` | `true` |
| 204 | IDB events | indexed graph after mutation | `true` | `true` | `true` |
| 205 | IDB events | database inventory | `true` | `true` | `true` |
| 206 | IDB events | connection version change | `true` | `true` | `true` |
| 207 | IDB events | compound index | `true` | `true` | `true` |
| 208 | IDB events | persisting port prohibited | `true` | `true` | `true` |

## Display P3 diagnostic

| Engine | Stage | Dimensions | First byte | Color space | View offset |
|---|---|---|---:|---|---:|
| Waypoint | Source | 1 × 2 | 9 | display-p3 | 4 |
| Waypoint | Clone | 1 × 2 | 9 | display-p3 | 4 |
| Chromium | Source | 1 × 2 | 9 | display-p3 | 4 |
| Chromium | Clone | 1 × 2 | 9 | display-p3 | 0 |
| Firefox | Source | 1 × 2 | 9 | undefined | 4 |
| Firefox | Clone | 1 × 2 | 9 | undefined | 4 |
