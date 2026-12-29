#![forbid(unsafe_code)]
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use waypoint_storage::{Batch, Error, Limits, Storage};
const SECRET: &[u8] = b"disposable profile passphrase";
const A: &str = "https://a.example/";
const B: &str = "https://b.example/";
const C: &str = "https://c.example/";
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("wp2-test-{:016x}", getrandom::u64().unwrap()));
        fs::create_dir(&dir).unwrap();
        Self(dir.join("data.redb"))
    }
    fn open(&self) -> Storage {
        Storage::open(&self.0, SECRET).unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_dir(self.0.parent().unwrap());
    }
}
fn job(u: &str, tab: u64, ops: Value) -> Batch {
    let mut req = Batch::new(u, serde_json::from_value(ops).unwrap());
    req.tab = tab;
    req
}
fn run(s: &mut Storage, u: &str, ops: Value) -> Vec<Value> {
    s.apply(job(u, 0, ops)).unwrap().results
}
fn write(v: &str) -> Value {
    json!({"op":"local","action":{"set":["k",v]}})
}
fn read() -> Value {
    json!({"op":"local","action":{"get":"k"}})
}
fn file(action: Value) -> Value {
    json!({"op":"file","action":action})
}
fn access(handle: u64, action: Value) -> Value {
    file(json!({"access":{"handle":handle,"action":action}}))
}
fn db(action: Value) -> Value {
    json!({"op":"db","name":"books","action":action})
}
fn put(v: Value) -> Value {
    db(json!({"put":{"store":"books","value":v}}))
}
fn init() -> Value {
    db(
        json!({"upgrade":{"version":1,"stores":[{"name":"books","key_path":["author","id"],"indexes":[{"name":"author","path":"author"},{"name":"unique","path":["author","title"],"unique":true}]},{"name":"misc"}]}}),
    )
}
#[test]
fn data_and_directory_hidden_and_wrong_password_fails() {
    let p = Temp::new();
    let site = "https://example-private-marker.test/";
    run(
        &mut p.open(),
        site,
        json!([write("plaintext-marker-0000"),{"op":"cookie_set","line":"session=long-unique-string; Secure; Max-Age=3600"}]),
    );
    let raw = fs::read(&p.0).unwrap();
    for x in [
        "plaintext-marker-0000",
        "example-private-marker",
        "long-unique-string",
        "disposable profile passphrase",
    ] {
        assert!(!raw.windows(x.len()).any(|w| w == x.as_bytes()))
    }
    assert!(matches!(
        Storage::open(&p.0, b"unrelated passphrase"),
        Err(Error::Authentication)
    ));
    assert_eq!(
        run(&mut p.open(), site, json!([read()]))[0],
        "plaintext-marker-0000"
    )
}
#[test]
fn short_secret_creates_no_file() {
    let p = Temp::new();
    assert!(matches!(Storage::open(&p.0, b""), Err(Error::Password)));
    assert!(!p.0.exists())
}
#[test]
fn migration_preserves_source_and_refuses_existing_destination() {
    use redb::{Database, TableDefinition};
    let old = Temp::new();
    let new = Temp::new();
    {
        let db = Database::create(&old.0).unwrap();
        let tx = db.begin_write().unwrap();
        {
            let mut table = tx
                .open_table(TableDefinition::<&str, &[u8]>::new(
                    "waypoint.browser.storage.v1",
                ))
                .unwrap();
            let bucket = json!({"local":[["k","from-v1"]],"databases":{},"files":{"book/entry":"AQ=="},"workers":{},"http":[],"caches":[]});
            table
                .insert(
                    "origin https://a.example https://a.example",
                    bucket.to_string().as_bytes(),
                )
                .unwrap();
        }
        tx.commit().unwrap();
    }
    let before = fs::read(&old.0).unwrap();
    Storage::migrate_v1(&old.0, &new.0, SECRET).unwrap();
    assert_eq!(fs::read(&old.0).unwrap(), before);
    assert!(Storage::migrate_v1(&old.0, &new.0, SECRET).is_err());
    let reply = run(
        &mut new.open(),
        A,
        json!([read(), file(json!({"entries":"book"}))]),
    );
    assert_eq!(reply[0], "from-v1");
    assert_eq!(reply[1]["entry"], "file");
    assert!(matches!(Storage::open(&old.0, SECRET), Err(Error::Version)))
}
#[test]
fn lru_touches_and_preserves_durable_pin() {
    let p = Temp::new();
    let mut s = p.open();
    run(&mut s, A, json!([write("A")]));
    run(&mut s, B, json!([write("B")]));
    run(&mut s, A, json!([read()]));
    let quota = s.inventory().bytes;
    drop(s);
    let mut s = p.open();
    s.set_limits(Limits {
        profile: quota,
        ..Limits::default()
    });
    let result = s.apply(job(C, 0, json!([write("C")]))).unwrap();
    assert_eq!(result.evicted.len(), 1);
    assert!(result.evicted[0].contains("b.example"));
    assert_eq!(run(&mut s, B, json!([read()]))[0], Value::Null);
    run(&mut s, A, json!([{"op":"persist","enabled":true}]));
    run(&mut s, C, json!([read()]));
    drop(s);
    let mut s = p.open();
    s.set_limits(Limits {
        profile: quota,
        ..Limits::default()
    });
    run(&mut s, B, json!([write("B")]));
    assert_eq!(
        run(&mut s, A, json!([read(),{"op":"persisted"}])),
        [json!("A"), json!(true)]
    );
    assert!(run(&mut s, C, json!([read()]))[0].is_null())
}
#[test]
fn oversized_batch_does_not_evict_anything() {
    let mut s = Storage::private().unwrap();
    run(&mut s, A, json!([write("A")]));
    let cap = s.inventory().bytes;
    s.set_limits(Limits {
        profile: cap,
        ..Limits::default()
    });
    assert!(matches!(
        s.apply(job(C, 0, json!([write("huge value")]))),
        Err(Error::Quota)
    ));
    assert_eq!(run(&mut s, A, json!([read()]))[0], "A")
}
#[test]
fn open_files_are_protected_from_eviction() {
    let mut s = Storage::private().unwrap();
    run(
        &mut s,
        A,
        json!([file(json!({"open":{"path":"data","create":true}}))]),
    );
    let cap = s.inventory().bytes + 4;
    s.set_limits(Limits {
        profile: cap,
        ..Limits::default()
    });
    assert!(matches!(
        s.apply(job(B, 0, json!([write("B")]))),
        Err(Error::Quota)
    ));
    s.close_tab(0);
    let change = s.apply(job(B, 0, json!([write("B")]))).unwrap();
    assert_eq!(change.evicted.len(), 1);
}
#[test]
fn independent_handles_atomic_offsets_and_tab_cleanup() {
    let mut s = Storage::private().unwrap();
    let r = run(
        &mut s,
        A,
        json!([
            file(json!({"mkdir":{"path":"docs/notes","parents":true}})),
            file(json!({"open":{"path":"docs/notes/a","create":true}}))
        ]),
    );
    let h = r[1].as_u64().unwrap();
    for (host, tab) in [(B, 0), (A, 1)] {
        assert!(matches!(
            s.apply(job(host, tab, json!([access(h, json!("size"))]))),
            Err(Error::State)
        ))
    }
    let ops = json!([
        access(h, json!({"write":{"base64":"YWI="}})),
        access(h, json!({"write":{"at":4,"base64":"ZA=="}})),
        access(h, json!("size")),
        access(h, json!({"read":{"at":0,"length":10}}))
    ]);
    let results = run(&mut s, A, ops);
    assert_eq!(results, [json!(2), json!(1), json!(5), json!("YWIAAGQ=")]);
    let invalid = json!([
        access(h, json!({"truncate":1})),
        file(json!({"remove":{"path":"docs","recursive":true}}))
    ]);
    assert!(s.apply(job(A, 0, invalid)).is_err());
    assert_eq!(run(&mut s, A, json!([access(h, json!("size"))]))[0], 5);
    s.close_tab(0);
    let open = file(json!({"open":{"path":"docs/notes/a","read_only":true}}));
    let pair = run(&mut s, A, json!([open, open]));
    assert!(matches!(
        s.apply(job(
            A,
            0,
            json!([access(pair[0].as_u64().unwrap(), json!({"truncate":1}))])
        )),
        Err(Error::ReadOnly)
    ));
    s.clear(Some(A)).unwrap();
    assert!(
        s.apply(job(
            A,
            0,
            json!([access(pair[0].as_u64().unwrap(), json!("size"))])
        ))
        .is_err()
    )
}
#[test]
fn recursive_copy_move_and_directory_metadata_on_disk() {
    let p = Temp::new();
    run(
        &mut p.open(),
        A,
        json!([
            file(json!({"write":{"path":"a/b/c","base64":"AQ=="}})),
            file(json!({"copy":{"from":"a","to":"d"}})),
            file(json!({"move":{"from":"a","to":"e"}})),
            file(json!({"remove":{"path":"d","recursive":true}}))
        ]),
    );
    let mut s = p.open();
    assert_eq!(
        run(&mut s, A, json!([file(json!("list"))]))[0],
        json!(["e/b/c"])
    );
    assert!(
        s.apply(job(
            A,
            0,
            json!([file(json!({"move":{"from":"e","to":"e/b/sub"}}))])
        ))
        .is_err()
    );
    assert!(matches!(
        s.apply(job(A, 0, json!([file(json!({"remove":{"path":"e"}}))]))),
        Err(Error::InvalidModification)
    ))
}
#[test]
fn compound_indices_and_stable_unique_order() {
    let mut s = Storage::private().unwrap();
    run(
        &mut s,
        A,
        json!([
            init(),
            put(json!({"id":2,"author":"A","title":"Two"})),
            put(json!({"id":1,"author":"A","title":"One"}))
        ]),
    );
    let conflict = put(json!({"id":9,"author":"A","title":"One"}));
    assert!(matches!(
        s.apply(job(A, 0, json!([conflict]))),
        Err(Error::Constraint)
    ));
    let keys = db(
        json!({"query":{"store":"books","index":"author","reverse":true,"unique":true,"select":"keys"}}),
    );
    let find = db(
        json!({"query":{"store":"books","index":"unique","range":{"lower":["A","Two"]},"select":"first_key"}}),
    );
    assert_eq!(
        run(&mut s, A, json!([keys, find])),
        [json!([["A", 1]]), json!(["A", 2])]
    );
    let update = db(
        json!({"update":{"store":"books","key":["A",1],"value":{"author":"A","id":7,"title":"X"}}}),
    );
    assert!(matches!(
        s.apply(job(A, 0, json!([update]))),
        Err(Error::Data)
    ));
}
#[test]
fn explicit_transaction_abort_and_scope_enforcement() {
    let mut s = Storage::private().unwrap();
    run(&mut s, A, json!([init()]));
    let tx = |ro: bool, second: Value| {
        db(
            json!({"transaction":{"stores":["misc"],"read_only":ro,"requests":[{"put":{"store":"misc","key":11,"value":null}},second]}}),
        )
    };
    assert!(matches!(
        s.apply(job(A, 0, json!([tx(true, json!("abort"))]))),
        Err(Error::ReadOnly)
    ));
    assert!(matches!(
        s.apply(job(A, 0, json!([tx(false, json!("abort"))]))),
        Err(Error::Abort)
    ));
    assert!(matches!(
        s.apply(job(
            A,
            0,
            json!([tx(false, json!({"clear":{"store":"books"}}))])
        )),
        Err(Error::Missing)
    ));
    let inspect = json!({"inspect":{"store":"misc","key":11}});
    let out = run(&mut s, A, json!([db(inspect.clone()), tx(false, inspect)]));
    assert_eq!(out[0], json!({"found":false}));
    assert_eq!(out[1][1], json!({"found":true,"value":null}));
}
#[test]
fn structured_graph_keeps_cycles_blobs_and_shared_buffers() {
    let p = Temp::new();
    let g = json!({"root":0,"nodes":[{"object":{"self":0,"first":1,"alias":1,"bytes":2,"file":3}},{"array_buffer":"AQI="},{"typed_array":{"buffer":1,"offset":0,"length":2,"kind":"Uint8Array"}},{"blob":{"mime":"image/png","base64":"AQI="}}]});
    let cmd = |v: Value| db(json!({"put_clone":{"store":"misc","key":1,"graph":v}}));
    run(&mut p.open(), A, json!([init(), cmd(g.clone())]));
    let mut s = p.open();
    let bad = cmd(json!({"root":0,"nodes":[{"array":[1]}]}));
    assert!(matches!(
        s.apply(job(A, 0, json!([bad]))),
        Err(Error::Clone)
    ));
    let get = db(json!({"get":{"store":"misc","key":1}}));
    assert_eq!(run(&mut s, A, json!([get]))[0]["$clone"], g)
}

#[test]
fn user_data_reclaims_replaceable_http_cache_first() {
    let mut s = Storage::private().unwrap();
    run(
        &mut s,
        A,
        json!([{"op":"http","action":{"store":{"request":{"url":"/item"},"response":{"body":"x".repeat(500)}}}}]),
    );
    let limit = s.inventory().bytes;
    s.set_limits(Limits {
        partition: limit,
        profile: limit,
        ..Limits::default()
    });
    run(&mut s, A, json!([write("saved value")]));
    let values = run(
        &mut s,
        A,
        json!([read(),{"op":"http","action":{"lookup":{"url":"/item"}}}]),
    );
    assert_eq!(values[0], "saved value");
    assert_eq!(values[1]["state"], "miss");
}
