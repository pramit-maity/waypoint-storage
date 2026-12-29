#![forbid(unsafe_code)]
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use waypoint_storage::{
    Batch, Op, Storage,
    cache::{CacheMode, Request, Response, Source},
    external::{Access, Broker, Permission},
};
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("waypoint-{:x}", getrandom::u64().unwrap()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn profile(&self) -> Storage {
        Storage::open(self.0.join("test.redb"), b"disposable test secret").unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn scope() -> Batch {
    Batch::new("https://workspace.example/", vec![])
}
#[test]
fn persisted_permissions_are_encrypted_and_origin_bound() {
    let tmp = Temp::new();
    let p = tmp.0.join("persistent-label-x38.bin");
    fs::write(&p, b"abcdef").unwrap();
    let id = {
        let mut s = tmp.profile();
        let mut b = Broker::default();
        let h = b.grant_file(&scope(), &p, Access::ReadWrite, true).unwrap();
        assert!(b.remember(&mut s, &scope(), h, false).is_err());
        assert!(
            b.remember(&mut Storage::private().unwrap(), &scope(), h, true)
                .is_err()
        );
        b.remember(&mut s, &scope(), h, true).unwrap()
    };
    let bytes = fs::read(tmp.0.join("test.redb")).unwrap();
    assert!(!bytes.windows(id.len()).any(|w| w == id.as_bytes()));
    assert!(!bytes.windows(20).any(|w| w == b"persistent-label-x38"));
    let mut s = tmp.profile();
    let mut b = Broker::default();
    let other = Batch::new("https://elsewhere.example/", vec![]);
    assert!(s.saved_permissions(&other).unwrap().is_empty());
    assert!(b.restore(&mut s, &other, &id).is_err());
    let mut scope = scope();
    scope.tab = 7;
    assert_eq!(s.saved_permissions(&scope).unwrap()[0].id, id);
    let h = b.restore(&mut s, &scope, &id).unwrap();
    assert_eq!(b.read_at(&scope, h, 1, 3).unwrap(), b"bcd");
    b.write_at(&scope, h, 2, b"XYZ").unwrap();
    assert_eq!(b.read(&scope, h, &[]).unwrap(), b"abXYZf");
    assert!(b.forget(&mut s, &scope, &id).unwrap());
    assert_eq!(b.query(&scope, h, Access::Read), Permission::Denied);
    drop(s);
    assert!(b.restore(&mut tmp.profile(), &scope, &id).is_err());
}
#[test]
fn persistent_reference_rejects_replaced_file() {
    let tmp = Temp::new();
    let p = tmp.0.join("chosen");
    fs::write(&p, b"old").unwrap();
    let mut s = tmp.profile();
    let mut b = Broker::default();
    let h = b.grant_file(&scope(), &p, Access::Read, true).unwrap();
    let id = b.remember(&mut s, &scope(), h, true).unwrap();
    b.close_tab(0);
    fs::rename(&p, tmp.0.join("moved")).unwrap();
    fs::write(&p, b"replacement").unwrap();
    assert!(b.restore(&mut s, &scope(), &id).is_err())
}
#[test]
fn folder_reopen_and_clear_site() {
    let tmp = Temp::new();
    let p = tmp.0.join("chosen");
    fs::create_dir(&p).unwrap();
    fs::write(p.join("example"), b"old").unwrap();
    let mut s = tmp.profile();
    let mut b = Broker::default();
    let h = b.grant_folder(&scope(), &p, Access::Read, true).unwrap();
    let id = b.remember(&mut s, &scope(), h, true).unwrap();
    b.close_tab(0);
    drop(s);
    let mut s = tmp.profile();
    let h = b.restore(&mut s, &scope(), &id).unwrap();
    assert_eq!(
        b.entries(&scope(), h, &[]).unwrap(),
        vec![("example".into(), false)]
    );
    assert!(b.write(&scope(), h, &["new"], b"denied").is_err());
    b.clear_site(&mut s, Some(&scope().url)).unwrap();
    assert!(b.read(&scope(), h, &["example"]).is_err());
    assert!(b.restore(&mut s, &scope(), &id).is_err());
}
#[test]
fn reads_large_file_with_chunk_limit_and_revocation() {
    let tmp = Temp::new();
    let p = tmp.0.join("large");
    let file = fs::File::create(&p).unwrap();
    file.set_len(40 * 1024 * 1024).unwrap();
    drop(file);
    let mut b = Broker::default();
    let h = b.grant_file(&scope(), &p, Access::Read, true).unwrap();
    assert_eq!(b.read_at(&scope(), h, 39 * 1024 * 1024, 4).unwrap(), [0; 4]);
    assert!(b.read_at(&scope(), h, 0, 9 * 1024 * 1024).is_err());
    b.revoke(h);
    assert!(b.read_at(&scope(), h, 0, 1).is_err())
}
fn http(s: &mut Storage, a: Value) -> Value {
    let mut b = scope();
    b.ops.push(Op::Http {
        action: serde_json::from_value(a).unwrap(),
    });
    s.apply_at(b, 100).unwrap().results.remove(0)
}
fn multi(spans: &str, second: &str, end: &str) -> Value {
    let body = format!(
        "--fold\r\nContent-Range: bytes 0-2/6\r\nContent-Type: text/plain\r\n\r\nabc\r\n--fold\r\nContent-Range: bytes 3-5/6\r\nContent-Type: text/plain\r\n\r\n{second}\r\n--fold{end}"
    );
    json!({"store":{"request":{"url":"/","headers":{"range":spans}},"response":{"status":206,"headers":{"content-type":"multipart/byteranges; boundary=\"fold\"","cache-control":"max-age=90","etag":"\"A\""},"body":body}}})
}
#[test]
fn atomic_multipart_reassembly() {
    let mut s = Storage::private().unwrap();
    assert_eq!(http(&mut s, multi("bytes=0-2,3-5", "def", "--\r\n")), true);
    let r = http(&mut s, json!({"lookup":{"url":"/"}}));
    assert_eq!(r["response"]["status"], 200);
    assert_eq!(r["response"]["headers"]["content-type"], "text/plain");
    assert_eq!(
        STANDARD
            .decode(r["response"]["body"].as_str().unwrap())
            .unwrap(),
        b"abcdef"
    )
}
#[test]
fn bad_last_part_never_exposes_prefix() {
    for bad in [
        multi("bytes=0-2,3-5", "de", "--"),
        multi("bytes=0-2,3-5", "def", ""),
        multi("bytes=0-2,4-5", "def", "--"),
    ] {
        let mut s = Storage::private().unwrap();
        assert_eq!(http(&mut s, bad), false);
        assert_eq!(
            http(
                &mut s,
                json!({"lookup":{"url":"/","headers":{"range":"bytes=0-1"}}})
            )["state"],
            "miss"
        );
    }
}
#[test]
fn malformed_multipart_preserves_known_good_entry() {
    let mut s = Storage::private().unwrap();
    http(
        &mut s,
        json!({"store":{"request":{"url":"/"},"response":{"headers":{"cache-control":"max-age=70","etag":"\"old\""},"body":"old"}}}),
    );
    let bad = multi("bytes=0-2,3-5", "de", "--");
    assert_eq!(http(&mut s, bad), false);
    assert_eq!(
        http(&mut s, json!({"lookup":{"url":"/"}}))["response"]["body"],
        "old"
    )
}
#[test]
fn multipart_binary_roundtrip() {
    let mut s = Storage::private().unwrap();
    let bytes = [0, 255, 13, 10, 192, 128];
    let mut a = multi("bytes=0-2,3-5", "def", "--");
    let r = &mut a["store"]["response"];
    let mut body = r["body"].as_str().unwrap().as_bytes().to_vec();
    for (i, k) in [b"abc", b"def"].iter().enumerate() {
        let j = body.windows(3).position(|w| w == *k).unwrap();
        body[j..j + 3].copy_from_slice(&bytes[i * 3..i * 3 + 3]);
    }
    r["base64"] = json!(true);
    r["body"] = json!(STANDARD.encode(body));
    assert_eq!(http(&mut s, a), true);
    let out = http(&mut s, json!({"lookup":{"url":"/"}}));
    assert_eq!(
        STANDARD
            .decode(out["response"]["body"].as_str().unwrap())
            .unwrap(),
        bytes
    )
}
fn req() -> Request {
    serde_json::from_value(json!({"url":"/"})).unwrap()
}
fn resp(body: &str) -> Response {
    serde_json::from_value(
        json!({"body":body,"headers":{"etag":"\"tag\"","cache-control":"max-age=60"}}),
    )
    .unwrap()
}
#[test]
fn mode_only_if_cached_never_fetches() {
    let mut s = Storage::private().unwrap();
    let r = s
        .fetch_with_mode(&scope().url, None, req(), CacheMode::OnlyIfCached, |_| {
            panic!("unexpected transport")
        })
        .unwrap();
    assert_eq!(r.response.status, 504)
}
#[test]
fn reload_no_store_and_revalidation() {
    let mut s = Storage::private().unwrap();
    let page = scope().url;
    s.fetch_get(&page, None, req(), |_| Ok(resp("first")))
        .unwrap();
    let r = s
        .fetch_with_mode(&page, None, req(), CacheMode::NoStore, |_| {
            Ok(resp("bypass"))
        })
        .unwrap();
    assert_eq!(r.response.body, "bypass");
    assert_eq!(
        s.fetch_get(&page, None, req(), |_| panic!())
            .unwrap()
            .response
            .body,
        "first"
    );
    s.fetch_with_mode(&page, None, req(), CacheMode::Reload, |_| {
        Ok(resp("second"))
    })
    .unwrap();
    let r = s
        .fetch_with_mode(&page, None, req(), CacheMode::NoCache, |q| {
            assert_eq!(q.headers["if-none-match"], "\"tag\"");
            Ok(serde_json::from_value(json!({"status":304,"headers":{"etag":"\"tag\""}})).unwrap())
        })
        .unwrap();
    assert_eq!(r.source, Source::Validated);
    assert_eq!(r.response.body, "second");
}
#[test]
fn change_in_vary_or_encoding_requires_full_retry() {
    for (k, v) in [("vary", "Accept-Encoding"), ("content-encoding", "br")] {
        let mut s = Storage::private().unwrap();
        http(
            &mut s,
            json!({"store":{"request":{"url":"/"},"response":{"body":"data","headers":{"etag":"\"a\"","cache-control":"max-age=0"}}}}),
        );
        let entry = http(&mut s, json!({"lookup":{"url":"/"}}));
        let out = http(
            &mut s,
            json!({"revalidate":{"request":{"url":"/"},"validation_id":entry["validation_id"],"response":{"status":304,"headers":{"etag":"\"a\"",k:v}}}}),
        );
        assert_eq!(out["state"], "retry");
    }
}
#[test]
fn native_web_api_cases() {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_waypoint-storage"))
        .arg("--check-v4")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{} {}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let t: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(t["total"], t["passed"]);
    assert!(t["total"].as_u64().unwrap() >= 38)
}
