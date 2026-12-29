#![forbid(unsafe_code)]
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};
use waypoint_storage::{
    Batch, Error, Storage,
    cache::{Request, Response, Source},
};
fn request() -> Request {
    serde_json::from_value(json!({"url":"/item"})).unwrap()
}
fn run(s: &mut Storage, t: u64, a: Value) -> waypoint_storage::Result<Value> {
    let ops = serde_json::from_value(json!([{"op":"http","action":a}])).unwrap();
    Ok(s.apply_at(Batch::new("https://shop.test/", ops), t)?
        .results
        .remove(0))
}
fn store(s: &mut Storage, cc: &str) {
    let v=run(s,100,json!({"store":{"request":{"url":"/item"},"response":{"body":"v1","headers":{"Cache-Control":cc,"ETag":"\"A\""}}}})).unwrap();
    assert_eq!(v, true)
}
fn lookup(s: &mut Storage, t: u64) -> Value {
    run(s, t, json!({"lookup":{"url":"/item"}})).unwrap()
}
fn validate(s: &mut Storage, id: &Value, h: Value) -> waypoint_storage::Result<Value> {
    run(
        s,
        105,
        json!({"revalidate":{"request":{"url":"/item"},"validation_id":id,"response":{"status":304,"headers":h}}}),
    )
}
#[test]
fn loopback_get_then_conditional_304_then_cache_hit() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let page = format!("http://{addr}/");
    let mut observed = Vec::new();
    let mut exchange = |req: &Request| -> waypoint_storage::Result<Response> {
        let mut client = TcpStream::connect(addr).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let (mut server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        write!(client, "GET /item HTTP/1.1\r\nHost: {addr}\r\n").unwrap();
        for (k, v) in &req.headers {
            write!(client, "{k}: {v}\r\n").unwrap()
        }
        write!(client, "Connection: close\r\n\r\n").unwrap();
        let incoming = BufReader::new(&server)
            .lines()
            .map(|l| l.unwrap())
            .take_while(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let conditional = incoming.contains("if-none-match: \"menu\"")
            && incoming.contains("if-modified-since: Sun, 06 Nov 1994 08:49:37 GMT");
        observed.push(conditional);
        let response = if conditional {
            "HTTP/1.1 304 Not Modified\r\nETag: \"menu\"\r\nCache-Control: max-age=600\r\nX-Version: refreshed\r\n\r\n"
        } else {
            "HTTP/1.1 200 OK\r\nETag: \"menu\"\r\nLast-Modified: Sun, 06 Nov 1994 08:49:37 GMT\r\nCache-Control: no-cache\r\nContent-Length: 3\r\n\r\ntea"
        };
        server.write_all(response.as_bytes()).unwrap();
        drop(server);
        let mut text = String::new();
        client.read_to_string(&mut text).unwrap();
        let (meta, body) = text.split_once("\r\n\r\n").unwrap();
        let mut lines = meta.lines();
        let status = lines
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let headers = lines
            .map(|line| {
                let (k, v) = line.split_once(": ").unwrap();
                (k.into(), v.into())
            })
            .collect();
        Ok(Response {
            status,
            headers,
            body: body.into(),
            base64: false,
        })
    };
    let mut s = Storage::private().unwrap();
    for source in [Source::Network, Source::Validated, Source::Cache] {
        let result = s.fetch_get(&page, None, request(), &mut exchange).unwrap();
        assert_eq!(result.source, source);
        assert_eq!(result.response.status, 200);
        assert_eq!(result.response.body, "tea");
        if source != Source::Network {
            assert_eq!(result.response.headers["x-version"], "refreshed");
        }
    }
    assert_eq!(observed, [false, true]);
}
#[test]
fn mismatched_and_uncacheable_304_are_not_reused() {
    for h in [
        json!({"ETag":"\"other\""}),
        json!({"ETag":"\"A\"","Cache-Control":"no-store"}),
        json!({"Vary":"*"}),
        json!({}),
    ] {
        let mut s = Storage::private().unwrap();
        store(&mut s, "max-age=1");
        let found = lookup(&mut s, 105);
        assert_eq!(
            validate(&mut s, &found["validation_id"], h).unwrap()["state"],
            "retry"
        );
        assert_eq!(lookup(&mut s, 106)["state"], "miss")
    }
}
#[test]
fn stale_response_cannot_overwrite_a_new_generation() {
    let mut s = Storage::private().unwrap();
    store(&mut s, "no-cache");
    let a = lookup(&mut s, 105);
    store(&mut s, "max-age=20");
    assert!(matches!(
        validate(&mut s, &a["validation_id"], json!({"ETag":"\"A\""})),
        Err(Error::State)
    ));
    assert_eq!(lookup(&mut s, 106)["state"], "fresh");
}
#[test]
fn merge_preserves_body_and_content_length() {
    let mut s = Storage::private().unwrap();
    run(&mut s,100,json!({"store":{"request":{"url":"/item"},"response":{"body":"abc","headers":{"Cache-Control":"max-age=0","content-length":"3","last-modified":"Sun, 06 Nov 1994 08:49:37 GMT"}}}})).unwrap();
    let found = lookup(&mut s, 105);
    let fresh=validate(&mut s,&found["validation_id"],json!({"Last-Modified":"Sun, 06 Nov 1994 08:49:37 GMT","content-length":"0","cache-control":"max-age=60","connection":"x-hop","x-hop":"ignore"})).unwrap();
    assert_eq!(fresh["response"]["body"], "abc");
    assert_eq!(fresh["response"]["headers"]["content-length"], "3");
    assert!(fresh["response"]["headers"].get("x-hop").is_none());
    assert_eq!(lookup(&mut s, 155)["state"], "fresh")
}
#[test]
fn cache_only_staleness_and_mandatory_validation() {
    let mut s = Storage::private().unwrap();
    let only = json!({"lookup":{"url":"/item","headers":{"cache-control":"only-if-cached, max-stale=10"}}});
    assert_eq!(run(&mut s, 100, only.clone()).unwrap()["status"], 504);
    store(
        &mut s,
        "max-age=5, stale-while-revalidate=10, stale-if-error=50",
    );
    assert_eq!(
        run(&mut s, 108, only.clone()).unwrap()["state"],
        "stale_allowed"
    );
    let f = lookup(&mut s, 109);
    assert_eq!(f["state"], "stale_while_revalidate");
    let failure = json!({"failed":{"request":{"url":"/item"},"validation_id":f["validation_id"]}});
    assert_eq!(
        run(&mut s, 122, failure.clone()).unwrap()["state"],
        "stale_if_error"
    );
    assert_eq!(run(&mut s, 156, failure).unwrap()["state"], "error");
    store(&mut s, "max-age=5, must-revalidate, stale-if-error=100");
    assert_eq!(run(&mut s, 110, only).unwrap()["status"], 504);
    let f = lookup(&mut s, 110);
    let a=run(&mut s,110,json!({"revalidate":{"request":{"url":"/item"},"validation_id":f["validation_id"],"response":{"status":503}}})).unwrap();
    assert_eq!(a["state"], "error")
}
#[test]
fn unsafe_method_invalidates_same_origin_location_only() {
    let mut s = Storage::private().unwrap();
    store(&mut s, "max-age=50");
    let a = |status| json!({"invalidate_after":{"request":{"url":"/submit","method":"POST"},"response":{"status":status,"headers":{"Location":"/item","Content-Location":"https://other.test/"}}}});
    assert_eq!(run(&mut s, 104, a(500)).unwrap(), 0);
    assert_eq!(run(&mut s, 105, a(201)).unwrap(), 1);
    assert_eq!(lookup(&mut s, 106)["state"], "miss")
}
