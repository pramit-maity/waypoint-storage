//! One-shot loopback comparison. Open the printed URL in a fresh browser profile.
#![forbid(unsafe_code)]
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};
fn serve(mut stream: TcpStream, host: &str) -> std::io::Result<bool> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut input = BufReader::new((&stream).take(512 * 1024));
    let mut start = String::new();
    input.read_line(&mut start)?;
    let mut size = 0;
    let mut confirmed = false;
    let mut same_origin = false;
    for _ in 0..128 {
        let mut line = String::new();
        input.read_line(&mut line)?;
        if line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            match k.to_ascii_lowercase().as_str() {
                "content-length" => size = v.trim().parse().unwrap_or(0usize),
                "host" => confirmed = v.trim() == host,
                "origin" => same_origin = v.trim() == format!("http://{host}"),
                _ => {}
            }
        }
    }
    if !confirmed {
        return Ok(false);
    }
    let mut finished = false;
    let (mime, body) = if start.starts_with("GET /suite.html ") {
        ("text/html", include_str!("../tests/reference.html"))
    } else if start.starts_with("GET /extended.json ") {
        ("application/json", include_str!("../tests/extended.json"))
    } else if start.starts_with("GET /web4.json ") {
        ("application/json", include_str!("../tests/web4.json"))
    } else if start.starts_with("GET /clone.json ") {
        ("application/json", include_str!("../tests/clone.json"))
    } else if start.starts_with("GET /cases.json ") {
        ("application/json", include_str!("../tests/cases.json"))
    } else if start.starts_with("POST /report ") && same_origin && size > 0 && size < 256 * 1024 {
        let mut buf = vec![0; size];
        input.read_exact(&mut buf)?;
        let report: serde_json::Value = serde_json::from_slice(&buf)?;
        if report["cases"].is_array() {
            println!("{report}");
            finished = true;
        }
        ("text/plain", "ok")
    } else {
        ("text/plain", "")
    };
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(finished)
}
fn main() -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let host = listener.local_addr()?.to_string();
    println!("http://{host}/suite.html");
    std::io::stdout().flush()?;
    for stream in listener.incoming() {
        if let Ok(true) = serve(stream?, &host) {
            break;
        }
    }
    Ok(())
}
