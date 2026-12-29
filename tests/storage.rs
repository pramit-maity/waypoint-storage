#![forbid(unsafe_code)]
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
};
use waypoint_storage::{Batch, Error, Limits, Storage};
const URL: &str = "https://store.example.org/cart/items";
const NOW: u64 = 2_000_000_000;
fn job(url: &str, top: Option<&str>, tab: u64, ops: Value) -> Batch {
    Batch {
        url: url.into(),
        top: top.map(str::to_owned),
        tab,
        ops: serde_json::from_value(ops).unwrap(),
    }
}
fn run(s: &mut Storage, ops: Value) -> Vec<Value> {
    s.apply_at(job(URL, None, 0, ops), NOW).unwrap().results
}
fn one(s: &mut Storage, url: &str, top: Option<&str>, op: Value) -> Value {
    s.apply_at(job(url, top, 0, json!([op])), NOW)
        .unwrap()
        .results
        .remove(0)
}
fn local(v: &str) -> Value {
    json!({"op":"local","action":{"set":["key",v]}})
}
fn read() -> Value {
    json!({"op":"local","action":{"get":"key"}})
}
fn session(v: &str) -> Value {
    json!({"op":"session","action":{"set":["key",v]}})
}
fn read_s() -> Value {
    json!({"op":"session","action":{"get":"key"}})
}
fn cookie(v: &str) -> Value {
    json!({"op":"cookie_set","line":v})
}
fn cookies() -> Value {
    json!({"op":"cookies"})
}
fn db(v: Value) -> Value {
    json!({"op":"db","name":"library","action":v})
}
fn init() -> Value {
    db(
        json!({"upgrade":{"version":1,"stores":[{"name":"users","auto":true,"indexes":[{"name":"name","path":"user.name","unique":true}]}]}}),
    )
}
fn add(n: &str) -> Value {
    db(json!({"put":{"store":"users","value":{"user":{"name":n}}}}))
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static SERIAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "test-wp-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        Self(p.join("profile.redb"))
    }
    fn open(&self) -> Storage {
        Storage::open(&self.0, b"test only secret").unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_dir(self.0.parent().unwrap());
    }
}
#[test]
fn committed_data_survives_process_kill() {
    let p = Temp::new();
    let mut child = Command::new(env!("CARGO_BIN_EXE_waypoint-storage"))
        .arg("--profile")
        .arg(&p.0)
        .arg("--password-stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let b = job(
        URL,
        None,
        0,
        json!([local("committed"), session("volatile"), init(), add("A")]),
    );
    writeln!(
        child.stdin.as_mut().unwrap(),
        "test only secret\n{}",
        json!(b)
    )
    .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap()["results"][3],
        1
    );
    assert_eq!(
        run(&mut p.open(), json!([read(), read_s(), add("B")])),
        vec![json!("committed"), Value::Null, json!(2)]
    );
}
#[test]
fn restart_preserves_only_durable_data() {
    let p = Temp::new();
    {
        let mut s = p.open();
        run(
            &mut s,
            json!([
                local("yes"),
                session("tempSessionMarker"),
                cookie("persist=1; Max-Age=100; Secure"),
                cookie("s=tempCookieMarker"),
                init(),
                add("A")
            ]),
        );
    }
    let raw = fs::read(&p.0).unwrap();
    for pattern in ["tempSessionMarker", "tempCookieMarker"] {
        assert!(!raw.windows(pattern.len()).any(|w| w == pattern.as_bytes()))
    }
    let mut s = p.open();
    assert_eq!(
        run(&mut s, json!([read(), read_s(), cookies(), add("B")])),
        vec![json!("yes"), Value::Null, json!("persist=1"), json!(2)]
    );
    assert_eq!(
        s.apply_at(job(URL, None, 0, json!([cookies()])), NOW + 100)
            .unwrap()
            .results[0],
        ""
    );
}
#[test]
fn private_profile_is_disposable() {
    let p = Temp::new();
    let mut disk = p.open();
    run(&mut disk, json!([local("public")]));
    {
        let mut s = Storage::private().unwrap();
        assert!(s.inventory().private);
        assert_eq!(
            run(&mut s, json!([read(), local("private")]))[0],
            Value::Null
        );
    }
    assert_eq!(run(&mut disk, json!([read()]))[0], "public");
    assert_eq!(
        run(&mut Storage::private().unwrap(), json!([read()]))[0],
        Value::Null
    );
}
#[test]
fn second_writer_cannot_open_same_profile() {
    let p = Temp::new();
    let first = p.open();
    assert!(Storage::open(&p.0, b"test only secret").is_err());
    drop(first);
    let _s = p.open();
}
#[test]
fn invalid_file_does_not_get_replaced() {
    let p = Temp::new();
    let data = b"not a storage profile";
    fs::write(&p.0, data).unwrap();
    assert!(Storage::open(&p.0, b"test only secret").is_err());
    assert_eq!(fs::read(&p.0).unwrap(), data);
}
#[test]
fn canonical_origin_and_port_boundaries() {
    let mut s = Storage::private().unwrap();
    run(&mut s, json!([local("yes")]));
    assert_eq!(
        one(
            &mut s,
            "https://STORE.EXAMPLE.org:443/other#p",
            None,
            read()
        ),
        "yes"
    );
    for other in [
        "http://store.example.org",
        "https://store.example.org:444",
        "https://example.org",
        "https://a.store.example.org",
        "https://store.example.org.invalid",
    ] {
        assert_eq!(one(&mut s, other, None, read()), Value::Null)
    }
    one(&mut s, "https://bücher.example", None, local("A"));
    assert_eq!(
        one(&mut s, "https://xn--bcher-kva.example", None, read()),
        "A"
    );
}
#[test]
fn reject_non_web_origins_and_credentials() {
    let mut s = Storage::private().unwrap();
    for bad in [
        "file:///home/a",
        "data:text/plain,hello",
        "null",
        "https://user:pass@example.org",
        "ftp://example.com",
        "https://example.org.",
    ] {
        assert!(s.apply(job(bad, None, 0, json!([local("x")]))).is_err())
    }
    assert_eq!(s.inventory().bytes, 0)
}
#[test]
fn partition_by_schemeful_site_including_private_suffixes() {
    let mut s = Storage::private().unwrap();
    one(&mut s, URL, Some("https://a.publisher.co.uk"), local("A"));
    assert_eq!(
        one(&mut s, URL, Some("https://b.publisher.co.uk:8443"), read()),
        "A"
    );
    for top in ["https://other.co.uk", "http://publisher.co.uk", URL] {
        assert_eq!(one(&mut s, URL, Some(top), read()), Value::Null)
    }
    one(&mut s, URL, Some("https://one.github.io"), local("x"));
    assert_eq!(
        one(&mut s, URL, Some("https://two.github.io"), read()),
        Value::Null
    );
}
#[test]
fn tab_copy_is_independent_but_local_is_shared() {
    let mut s = Storage::private().unwrap();
    run(&mut s, json!([local("a"), session("A")]));
    s.clone_tab(0, 2).unwrap();
    assert!(s.clone_tab(0, 2).is_err());
    let r = s
        .apply(job(
            URL,
            None,
            2,
            json!([read_s(), session("B"), local("b")]),
        ))
        .unwrap();
    assert_eq!(r.results[0], "A");
    assert_eq!(
        run(&mut s, json!([read_s(), read()])),
        vec![json!("A"), json!("b")]
    );
    s.close_tab(0);
    assert_eq!(run(&mut s, json!([read_s()]))[0], Value::Null);
}
#[test]
fn change_records_suppress_no_ops() {
    let mut s = Storage::private().unwrap();
    let r=s.apply(job(URL,None,0,json!([local("x"),local("x"),local("y"),session("x"),{"op":"local","action":"clear"},{"op":"local","action":"clear"}]))).unwrap();
    assert_eq!(r.changes.len(), 4);
    assert_eq!(r.changes[1].old.as_deref(), Some("x"));
    assert!(r.changes[2].session);
    assert!(r.changes[3].key.is_none())
}
#[test]
fn quota_uses_utf16_and_rolls_back() {
    let mut s = Storage::private().unwrap();
    s.set_limits(Limits {
        web: 10,
        ..Limits::default()
    });
    run(&mut s, json!([local("🍵")]));
    assert!(matches!(
        s.apply(job(URL, None, 0, json!([session("xx"), local("🍵x")]))),
        Err(Error::Quota)
    ));
    assert_eq!(
        run(&mut s, json!([read_s(), read()])),
        vec![Value::Null, json!("🍵")]
    )
}
#[test]
fn profile_and_partition_caps_are_atomic() {
    for limits in [
        Limits {
            profile: 50,
            ..Limits::default()
        },
        Limits {
            partition: 50,
            ..Limits::default()
        },
        Limits {
            sessions: 4,
            ..Limits::default()
        },
    ] {
        let mut s = Storage::private().unwrap();
        s.set_limits(limits);
        assert!(matches!(
            s.apply(job(
                URL,
                None,
                0,
                json!([cookie("k=1; Max-Age=900"), local("x"), session("y")])
            )),
            Err(Error::Quota)
        ));
        assert_eq!(s.inventory().bytes, 0);
        assert_eq!(s.inventory().cookies, 0);
        assert_eq!(s.inventory().session_bytes, 0)
    }
}
#[test]
fn constraint_conflict_rolls_back_every_store() {
    let p = Temp::new();
    let mut s = p.open();
    run(&mut s, json!([init(), add("A"), local("before")]));
    let b = job(
        URL,
        None,
        0,
        json!([
            session("draft"),
            local("after"),
            cookie("secret=1; Max-Age=500"),
            add("B"),
            add("A")
        ]),
    );
    assert!(matches!(s.apply_at(b, NOW), Err(Error::Constraint)));
    assert!(run(&mut s, json!([read_s()]))[0].is_null());
    drop(s);
    assert_eq!(
        run(&mut p.open(), json!([read(), cookies(), add("C")])),
        vec![json!("before"), json!(""), json!(2)]
    )
}
#[test]
fn schema_upgrade_refuses_duplicate_unique_values() {
    let mut s = Storage::private().unwrap();
    let v = db(json!({"upgrade":{"version":1,"stores":[{"name":"users","auto":true}]}}));
    run(&mut s, json!([v, add("A"), add("A")]));
    let mut u = init();
    u["action"]["upgrade"]["version"] = json!(2);
    assert!(matches!(
        s.apply(job(URL, None, 0, json!([u]))),
        Err(Error::Constraint)
    ));
    assert_eq!(run(&mut s, json!([{"op":"databases"}]))[0][0]["version"], 1);
    let upgrade = db(json!({"upgrade":{"version":2,"drop_stores":["users"]}}));
    run(&mut s, json!([upgrade]));
    assert!(matches!(
        s.apply(job(URL, None, 0, json!([init()]))),
        Err(Error::Version)
    ));
}
#[test]
fn partition_clear_and_whole_profile_clear() {
    let p = Temp::new();
    let mut s = p.open();
    let second = "https://news.example.net";
    for site in [URL, second] {
        s.apply_at(
            job(
                site,
                None,
                0,
                json!([local("x"), session("a"), cookie("a=1; Max-Age=200")]),
            ),
            NOW,
        )
        .unwrap();
    }
    one(&mut s, second, Some(URL), local("embedded"));
    s.clear(Some("https://other.example.org")).unwrap();
    assert_eq!(
        run(&mut s, json!([read(), read_s(), cookies()])),
        vec![Value::Null, Value::Null, json!("")]
    );
    assert_eq!(one(&mut s, second, Some(URL), read()), Value::Null);
    drop(s);
    let mut s = p.open();
    assert_eq!(one(&mut s, second, None, read()), "x");
    assert_eq!(one(&mut s, second, None, cookies()), "a=1");
    s.clear(None).unwrap();
    drop(s);
    assert_eq!(p.open().inventory().bytes, 0)
}
#[test]
fn host_cookie_scope_prefixes_and_public_suffixes() {
    let mut s = Storage::private().unwrap();
    for bad in [
        "x=y; Domain=org",
        "x=y; Domain=evil.org",
        "__Secure-id=x",
        "__Host-id=x; Secure",
        "__Host-id=x; Secure; Path=/; Domain=example.org",
        "__Http-id=x; Secure",
        "a=b\r\nz=1",
    ] {
        assert_eq!(one(&mut s, URL, None, cookie(bad)), false, "{bad}")
    }
    let r = run(
        &mut s,
        json!([
            cookie("lang=en; Domain=example.org; Path=/"),
            cookie("v=2; Secure"),
            cookie("__Host-cookie=yes; Secure; Path=/"),
            cookies()
        ]),
    );
    assert_eq!(r[3], "v=2; lang=en; __Host-cookie=yes");
    assert_eq!(
        one(&mut s, "https://static.example.org/cart/x", None, cookies()),
        "lang=en"
    );
    assert_eq!(
        one(&mut s, "https://store.example.org/carton", None, cookies()),
        "lang=en; __Host-cookie=yes"
    )
}
#[test]
fn script_and_insecure_requests_cannot_modify_protected_cookie() {
    let mut s = Storage::private().unwrap();
    let r = run(
        &mut s,
        json!([cookie("id=secret; HttpOnly; Secure"),{"op":"cookie_set","line":"id=replaced","script":true},{"op":"cookies","script":true}]),
    );
    assert_eq!(r, vec![json!(true), json!(false), json!("")]);
    let plain = "http://store.example.org/cart/x";
    assert_eq!(one(&mut s, plain, None, cookie("id=other")), false);
    assert_eq!(one(&mut s, plain, None, cookies()), "");
    assert_eq!(one(&mut s, URL, None, cookies()), "id=secret")
}
#[test]
fn cross_site_navigation_and_partitioned_cookies() {
    let mut s = Storage::private().unwrap();
    let out = run(
        &mut s,
        json!([cookie("s=1; SameSite=Strict"),cookie("l=1"),cookie("n=1; SameSite=None; Secure"),{"op":"cookies","cross_site":true},{"op":"cookies","cross_site":true,"navigation":true}]),
    );
    assert_eq!(out[3], "n=1");
    assert_eq!(out[4], "l=1; n=1");
    let a = Some("https://newspaper.example");
    assert_eq!(
        one(&mut s, URL, a, cookie("t=1; Secure; SameSite=None")),
        false
    );
    assert_eq!(
        one(
            &mut s,
            URL,
            a,
            cookie("p=1; Secure; SameSite=None; Partitioned")
        ),
        true
    );
    assert_eq!(one(&mut s, URL, a, cookies()), "p=1");
    assert_eq!(
        one(&mut s, URL, Some("https://elsewhere.example"), cookies()),
        ""
    )
}

fn http(a: Value) -> Value {
    json!({"op":"http","action":a})
}
fn lookup() -> Value {
    http(json!({"lookup":{"url":"/tea","headers":{"Accept-Language":"bn"}}}))
}
fn save(headers: Value) -> Value {
    http(
        json!({"store":{"request":{"url":"/tea","headers":{"Accept-Language":"bn"}},"response":{"body":"tea","headers":headers}}}),
    )
}
#[test]
fn http_age_expiry_vary_and_invalidation() {
    let p = Temp::new();
    let put = save(
        json!({"Cache-Control":"private, max-age=60","Age":"12","ETag":"\"v2\"","Vary":"Accept-Language"}),
    );
    assert_eq!(run(&mut p.open(), json!([put]))[0], true);
    let mut s = p.open();
    let by_time = |s: &mut Storage, t| {
        s.apply_at(job(URL, None, 0, json!([lookup()])), NOW + t)
            .unwrap()
            .results
            .remove(0)
    };
    assert_eq!(by_time(&mut s, 47)["response"]["body"], "tea");
    let stale = by_time(&mut s, 48);
    assert_eq!(stale["state"], "stale");
    assert_eq!(stale["etag"], "\"v2\"");
    assert!(stale.get("response").is_none());
    let other = http(json!({"lookup":{"url":"/tea","headers":{"Accept-Language":"en"}}}));
    let results = run(
        &mut s,
        json!([other, http(json!({"invalidate":"/tea"})), lookup()]),
    );
    assert_eq!(results[0]["state"], "miss");
    assert_eq!(results[1], 1);
    assert_eq!(results[2]["state"], "miss")
}
#[test]
fn http_no_store_no_cache_and_credential_rules() {
    let mut s = Storage::private().unwrap();
    for h in [
        json!({"Cache-Control":"no-store"}),
        json!({"Set-Cookie":"x=1"}),
        json!({"Vary":"*"}),
    ] {
        assert_eq!(run(&mut s, json!([save(h)]))[0], false);
    }
    for h in ["Authorization", "Cookie", "Range"] {
        let mut a = save(json!({"Cache-Control":"max-age=120"}));
        a["action"]["store"]["request"]["headers"][h] = json!("sensitive");
        assert_eq!(run(&mut s, json!([a]))[0], false)
    }
    let out = run(
        &mut s,
        json!([
            save(json!({"Cache-Control":"no-cache, max-age=100"})),
            lookup()
        ]),
    );
    assert_eq!(out[1]["state"], "stale");
    let cross = http(json!({"lookup":{"url":"https://elsewhere.invalid/data"}}));
    assert!(matches!(
        s.apply(job(URL, None, 0, json!([cross]))),
        Err(Error::Security)
    ))
}
#[test]
fn binary_cache_never_returns_cookie_headers() {
    let p = Temp::new();
    let put = json!({"op":"cache","action":{"put":{"name":"img","request":{"url":"/asset"},"response":{"base64":true,"body":"AAH+/w==","headers":{"Set-Cookie":"secret=1","Content-Type":"image/png"}}}}});
    run(&mut p.open(), json!([put]));
    let q = json!({"op":"cache","action":{"match":{"request":{"url":"/asset#foo"}}}});
    let mut s = p.open();
    let v = one(&mut s, URL, None, q.clone());
    assert_eq!(v["body"], "AAH+/w==");
    assert_eq!(v["headers"], json!({"content-type":"image/png"}));
    assert!(one(&mut s, URL, Some("https://elsewhere.com"), q).is_null())
}
#[test]
fn worker_scope_lookup_survives_restart() {
    let p = Temp::new();
    let reg = |scope: &str, script: &str| json!({"op":"worker","action":{"register":{"scope":scope,"script":script}}});
    run(
        &mut p.open(),
        json!([reg("/", "/sw.js"), reg("/cart/", "/cart/shop.js")]),
    );
    let mut s = p.open();
    let query = json!({"op":"worker","action":{"lookup":"/cart/123"}});
    let rows = run(
        &mut s,
        json!([query,{"op":"worker","action":{"unregister":"/cart/"}},query]),
    );
    assert_eq!(rows[0]["script"], "https://store.example.org/cart/shop.js");
    assert_eq!(rows[2]["script"], "https://store.example.org/sw.js");
    for op in [
        reg("/", "/cart/sw.js"),
        reg("/", "https://other.example/sw.js"),
        reg("/cart%2F", "/worker.js"),
    ] {
        assert!(matches!(
            s.apply(job(URL, None, 0, json!([op]))),
            Err(Error::Security)
        ))
    }
}
#[test]
fn virtual_files_reject_unsafe_names_and_invalid_data() {
    let mut s = Storage::private().unwrap();
    let write = |p: &str, b: &str| json!({"op":"file","action":{"write":{"path":p,"base64":b}}});
    for bad in [
        "../settings",
        "/etc/file",
        "a\\file",
        "a//b",
        "a/./b",
        "x\0file",
        "",
    ] {
        assert!(
            s.apply(job(URL, None, 0, json!([write(bad, "AQ==")])))
                .is_err()
        )
    }
    assert!(
        s.apply(job(URL, None, 0, json!([write("x", "not-base64")])))
            .is_err()
    );
    run(&mut s, json!([write("a/b", "AQ==")]));
    assert!(matches!(
        s.apply(job(URL, None, 0, json!([write("a", "AQ==")]))),
        Err(Error::State)
    ))
}
#[test]
fn trust_required_for_worker_cache_and_files() {
    let mut s = Storage::private().unwrap();
    for op in [
        json!({"op":"file","action":"list"}),
        json!({"op":"cache","action":"names"}),
        json!({"op":"worker","action":"list"}),
    ] {
        assert!(matches!(
            s.apply(job("http://example.org", None, 0, json!([op]))),
            Err(Error::Security)
        ));
        assert!(matches!(
            s.apply(job(URL, Some("http://example.org"), 0, json!([op]))),
            Err(Error::Security)
        ));
        let result = one(&mut s, "http://localhost:8888", None, op);
        assert!(result == json!([]) || result == json!({}));
    }
}
#[test]
fn cli_recovers_after_invalid_batch() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_waypoint-storage"))
        .arg("--private")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "invalid").unwrap();
    writeln!(
        input,
        "{}",
        json!(job(URL, None, 0, json!([local("hello"), read()])))
    )
    .unwrap();
    drop(input);
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    let lines: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert!(lines[0].get("error").is_some());
    assert_eq!(lines[1]["results"][1], "hello")
}
#[test]
fn comparison_suite_and_demo() {
    let check = Command::new(env!("CARGO_BIN_EXE_waypoint-storage"))
        .arg("--check")
        .output()
        .unwrap();
    let out: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert!(check.status.success());
    assert_eq!(out["total"], 127);
    assert_eq!(out["passed"], 127);
    assert!(
        Command::new(env!("CARGO_BIN_EXE_waypoint-storage"))
            .arg("--demo")
            .output()
            .unwrap()
            .status
            .success()
    );
}
