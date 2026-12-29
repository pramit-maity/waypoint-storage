#![forbid(unsafe_code)]
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use waypoint_storage::{Batch, Op, Storage, cache::headers};
fn run(s: &mut Storage, t: u64, op: Value) -> Value {
    let b = Batch::new(
        "https://cache.test",
        vec![Op::Http {
            action: serde_json::from_value(op).unwrap(),
        }],
    );
    s.apply_at(b, t).unwrap().results.remove(0)
}
fn get(h: Value) -> Value {
    json!({"lookup":{"url":"/","headers":h}})
}
fn store(h: Value) -> Value {
    json!({"store":{"request":{"url":"/"},"response":{"headers":h,"body":"abcdefghij"}}})
}
fn seed() -> Storage {
    let mut s = Storage::private().unwrap();
    assert_eq!(
        run(
            &mut s,
            100,
            store(
                json!({"etag":"\"a,b\"","cache-control":"max-age=100","content-type":"text/plain","last-modified":"Sun, 06 Nov 1994 08:49:37 GMT"})
            )
        ),
        true
    );
    s
}
fn body(v: &Value) -> Vec<u8> {
    let r = &v["response"];
    let text = r["body"].as_str().unwrap();
    if r["base64"] == true {
        STANDARD.decode(text).unwrap()
    } else {
        text.as_bytes().to_vec()
    }
}
#[test]
fn repeated_headers_and_whitespace() {
    let h = headers([
        ("Cache-Control", "x=\"no-cache, no-store\""),
        ("cache-control", " MAX-AGE = \"90\" "),
        ("Vary", "Accept-Language"),
        ("vary", "Origin"),
    ])
    .unwrap();
    let mut s = Storage::private().unwrap();
    assert_eq!(run(&mut s, 0, store(json!(h))), true);
    assert_eq!(run(&mut s, 89, get(json!({})))["state"], "fresh");
    assert_eq!(run(&mut s, 90, get(json!({})))["state"], "stale");
    assert!(headers([("Content-length", "1"), ("Content-Length", "2")]).is_err());
    assert!(headers([("etag", "a"), ("ETag", "b")]).is_err());
    assert!(headers([("a", "\n")]).is_err());
}
#[test]
fn invalid_freshness_is_never_fresh() {
    for line in [
        "max-age=60, MAX-age=3",
        "max-age=-100",
        "max-age=+100",
        "max-age=1.5",
        "max-age=\"90",
        "x=\"a\\\", no-store, max-age=99",
    ] {
        let mut s = Storage::private().unwrap();
        run(&mut s, 100, store(json!({"cache-control":line})));
        assert_ne!(run(&mut s, 101, get(json!({})))["state"], "fresh", "{line}");
    }
}
#[test]
fn conditional_precedence_and_strength() {
    let mut s = seed();
    for (h, expected) in [
        (json!({"if-none-match":"\"z\",W/\"a,b\""}), 304),
        (json!({"if-none-match":"*"}), 304),
        (json!({"if-match":"W/\"a,b\""}), 412),
        (
            json!({"if-match":"\"a,b\"","if-unmodified-since":"Sun, 06 Nov 1994 08:49:36 GMT"}),
            200,
        ),
        (
            json!({"if-modified-since":"Sun, 06 Nov 1994 08:49:37 GMT"}),
            304,
        ),
        (
            json!({"if-none-match":"\"different\"","if-modified-since":"Sun, 06 Nov 1994 08:49:37 GMT"}),
            200,
        ),
        (
            json!({"if-unmodified-since":"Sun, 06 Nov 1994 08:49:36 GMT"}),
            412,
        ),
    ] {
        let v = run(&mut s, 102, get(h));
        assert_eq!(v["response"]["status"], expected);
        if expected != 200 {
            assert!(body(&v).is_empty())
        }
    }
}
#[test]
fn ranges_suffix_clamping_and_if_range() {
    let mut s = seed();
    for (line, content) in [
        ("bytes=-3", "hij"),
        ("bytes=2-5", "cdef"),
        ("bytes=7-", "hij"),
        ("BYTES=9-100", "j"),
        ("bytes=12-14,0-1", "ab"),
    ] {
        let v = run(&mut s, 102, get(json!({"range":line})));
        assert_eq!(v["response"]["status"], 206);
        assert_eq!(body(&v), content.as_bytes());
    }
    for etag in ["\"changed\"", "W/\"a,b\""] {
        let v = run(
            &mut s,
            102,
            get(json!({"range":"bytes=0-1","if-range":etag})),
        );
        assert_eq!(v["response"]["status"], 200);
        assert_eq!(body(&v), b"abcdefghij");
    }
    let v = run(
        &mut s,
        102,
        get(json!({"range":"bytes=-3","if-range":"\"a,b\""})),
    );
    assert_eq!(body(&v), b"hij");
}
#[test]
fn unsatisfiable_and_multi_range() {
    let mut s = seed();
    let v = run(&mut s, 102, get(json!({"range":"bytes=99-100"})));
    assert_eq!(v["response"]["status"], 416);
    assert_eq!(v["response"]["headers"]["content-range"], "bytes */10");
    let v = run(&mut s, 102, get(json!({"range":"bytes=1-2,7-9"})));
    let b = String::from_utf8(body(&v)).unwrap();
    let boundary = v["response"]["headers"]["content-type"]
        .as_str()
        .unwrap()
        .split_once("boundary=")
        .unwrap()
        .1;
    assert!(b.ends_with(&format!("--{boundary}--\r\n")));
    assert!(b.contains("bytes 1-2/10\r\n\r\nbc\r\n") && b.contains("bytes 7-9/10\r\n\r\nhij\r\n"));
}
fn part(span: &str, body: &str, etag: &str) -> Value {
    json!({"store":{"request":{"url":"/","headers":{"range":format!("bytes={span}")}},"response":{"status":206,"body":body,"headers":{"etag":etag,"cache-control":"max-age=90","content-range":format!("bytes {span}/10")}}}})
}
#[test]
fn splice_requires_contiguous_verified_bytes() {
    let mut s = Storage::private().unwrap();
    for (span, chunk) in [("7-9", "hij"), ("0-2", "abc")] {
        assert_eq!(run(&mut s, 10, part(span, chunk, "\"A\"")), true);
        assert_eq!(run(&mut s, 11, get(json!({})))["state"], "miss");
    }
    assert_eq!(
        body(&run(&mut s, 11, get(json!({"range":"bytes=1-2"})))),
        b"bc"
    );
    assert_eq!(
        run(&mut s, 11, get(json!({"range":"bytes=1-5"})))["state"],
        "miss"
    );
    assert_eq!(run(&mut s, 12, part("2-7", "cdefgh", "\"A\"")), true);
    let v = run(&mut s, 12, get(json!({})));
    assert_eq!(v["response"]["status"], 200);
    assert_eq!(body(&v), b"abcdefghij");
    assert!(v["response"]["headers"].get("content-range").is_none());
}
#[test]
fn reject_wrong_lengths_weak_etags_and_conflicts() {
    let mut s = Storage::private().unwrap();
    assert_eq!(run(&mut s, 10, part("0-2", "a", "\"A\"")), false);
    assert_eq!(run(&mut s, 10, part("0-2", "abc", "W/\"A\"")), false);
    assert_eq!(run(&mut s, 10, part("0-2", "abc", "\"A\"")), true);
    assert_eq!(run(&mut s, 11, part("2-9", "Xdefghij", "\"A\"")), false);
    assert_eq!(run(&mut s, 12, part("3-9", "defghij", "\"B\"")), true);
    assert_eq!(run(&mut s, 12, get(json!({})))["state"], "miss");
    assert_eq!(
        run(&mut s, 12, get(json!({"range":"bytes=0-2"})))["state"],
        "miss"
    );
}
#[test]
fn head_freshens_and_preserves_get_body() {
    let mut s = seed();
    let v = run(&mut s, 102, json!({"lookup":{"url":"/","method":"HEAD"}}));
    assert!(body(&v).is_empty());
    let update = |len| json!({"store":{"request":{"url":"/","method":"HEAD"},"response":{"headers":{"etag":"\"a,b\"","content-length":len,"cache-control":"max-age=60"}}}});
    assert_eq!(run(&mut s, 210, update("10")), true);
    assert_eq!(body(&run(&mut s, 250, get(json!({})))), b"abcdefghij");
    assert_eq!(run(&mut s, 251, update("12")), false);
    assert_eq!(run(&mut s, 252, get(json!({})))["state"], "miss");
}
#[test]
fn private_cache_requires_separate_credential_epochs() {
    let mut s = Storage::private().unwrap();
    let acct = |n, op: Value| json!({"account":{"epoch":format!("{n:032x}"),"operation":op}});
    let mut put = store(json!({"cache-control":"private, max-age=900"}));
    put["store"]["request"]["headers"] = json!({"Authorization":"test"});
    assert_eq!(run(&mut s, 0, put.clone()), false);
    assert_eq!(run(&mut s, 0, acct(7, put)), true);
    let read = get(json!({"authorization":"test"}));
    assert_eq!(run(&mut s, 1, acct(7, read.clone()))["state"], "fresh");
    assert_eq!(run(&mut s, 1, acct(9, read))["state"], "miss");
    assert_eq!(run(&mut s, 1, get(json!({})))["state"], "miss");
    run(
        &mut s,
        1,
        json!({"invalidate_after":{"request":{"url":"/","method":"PUT"},"response":{"status":204}}}),
    );
    assert_eq!(run(&mut s, 1, acct(7, get(json!({}))))["state"], "miss");
}
#[test]
fn corrected_age_and_clock_rollback() {
    let mut s = Storage::private().unwrap();
    let v = store(json!({"cache-control":"max-age=20","age":"3"}));
    assert_eq!(
        run(
            &mut s,
            110,
            json!({"store_timed":{"request_time":100,"request":v["store"]["request"],"response":v["store"]["response"]}})
        ),
        true
    );
    assert_eq!(run(&mut s, 116, get(json!({})))["age"], 19);
    assert_eq!(run(&mut s, 117, get(json!({})))["state"], "stale");
    assert_eq!(run(&mut s, 99, get(json!({})))["state"], "stale");
}
#[test]
fn explicit_redirects_and_negative_results() {
    let mut s = Storage::private().unwrap();
    for status in [203, 300, 301, 302, 303, 307, 308, 404, 405, 410, 414, 501] {
        let mut put = store(json!({"cache-control":"max-age=100","location":"/other"}));
        put["store"]["response"]["status"] = json!(status);
        assert_eq!(run(&mut s, 0, put), true);
        assert_eq!(run(&mut s, 1, get(json!({})))["response"]["status"], status);
    }
    run(&mut s, 1, json!("clear"));
    for status in [302, 303, 307, 500] {
        let mut put = store(json!({}));
        put["store"]["response"]["status"] = json!(status);
        assert_eq!(run(&mut s, 0, put), false);
    }
}
