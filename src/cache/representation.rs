//! Conditions, byte ranges and HEAD freshening for a private cache.
use super::*;
use std::ops::Range;
pub(super) fn raw(r: &Response) -> Result<Vec<u8>> {
    if r.base64 {
        STANDARD.decode(&r.body).map_err(|_| Error::Data)
    } else {
        Ok(r.body.as_bytes().to_vec())
    }
}
fn set(r: &mut Response, b: &[u8]) {
    r.headers
        .insert("content-length".into(), b.len().to_string());
    r.body = STANDARD.encode(b);
    r.base64 = true;
    r.headers.remove("content-digest");
    r.headers.remove("content-md5");
}
fn empty(mut r: Response, status: u16) -> Response {
    r.status = status;
    r.body.clear();
    r.base64 = false;
    r.headers.remove("content-length");
    r.headers.remove("content-range");
    if status == 304 {
        r.headers.retain(|k, _| {
            matches!(
                k.as_str(),
                "etag"
                    | "date"
                    | "cache-control"
                    | "expires"
                    | "content-location"
                    | "last-modified"
                    | "vary"
                    | "age"
            )
        })
    }
    r
}
fn opaque(tag: &str) -> Option<&str> {
    let s = tag.strip_prefix("W/").unwrap_or(tag);
    let inner = s.strip_prefix('"')?.strip_suffix('"')?;
    inner
        .bytes()
        .all(|c| c == 0x21 || (0x23..=0x7e).contains(&c) || c >= 128)
        .then_some(s)
}
fn strong(tag: &str) -> bool {
    opaque(tag) == Some(tag)
}
fn tags(list: &str, h: &Map<String>, weak: bool) -> Option<bool> {
    if list.trim() == "*" {
        return Some(true);
    }
    let actual = h.get("etag").map(String::as_str);
    let mut found = false;
    for tag in fields(list)? {
        let t = opaque(tag)?;
        found |= actual.is_some_and(|v| {
            if weak {
                opaque(v) == Some(t)
            } else {
                strong(v) && tag == v
            }
        });
    }
    Some(found)
}
fn conditions(r: &Map<String>, h: &Map<String>) -> Option<u16> {
    if let Some(test) = r.get("if-match") {
        if !tags(test, h, false)? {
            return Some(412);
        }
    } else if let (Some(since), Some(last)) =
        (date(r, "if-unmodified-since"), date(h, "last-modified"))
        && last > since
    {
        return Some(412);
    }
    if let Some(test) = r.get("if-none-match") {
        if tags(test, h, true)? {
            return Some(304);
        }
    } else if let (Some(since), Some(last)) =
        (date(r, "if-modified-since"), date(h, "last-modified"))
        && last <= since
    {
        return Some(304);
    }
    Some(200)
}
fn if_range(req: &Request, r: &Response) -> bool {
    let Some(v) = req.headers.get("if-range") else {
        return true;
    };
    if strong(v) {
        return r.headers.get("etag") == Some(v);
    }
    date(&req.headers, "if-range").is_some_and(|d| {
        date(&r.headers, "last-modified") == Some(d)
            && date(&r.headers, "date").is_some_and(|then| then.saturating_sub(d) >= 60)
    })
}
fn number(n: &str) -> Option<usize> {
    seconds(n).map(|v| usize::try_from(v).unwrap_or(usize::MAX))
}
fn ranges(s: &str, total: usize) -> Option<Vec<Range<usize>>> {
    let (unit, list) = s.split_once('=')?;
    if !unit.eq_ignore_ascii_case("bytes") || list.split(',').count() > 16 {
        return None;
    }
    let mut out = vec![];
    for part in list.split(',') {
        let (lo, hi) = part.trim().split_once('-')?;
        let (a, b) = if lo.is_empty() {
            (total.saturating_sub(number(hi)?), total)
        } else {
            let a = number(lo)?;
            let b = if hi.is_empty() {
                total
            } else {
                let end = number(hi)?;
                if end < a {
                    return None;
                }
                end.saturating_add(1).min(total)
            };
            (a, b)
        };
        if a < b {
            out.push(a..b)
        }
    }
    Some(out)
}
fn extent(r: &Response) -> Option<(Range<usize>, usize)> {
    let (unit, value) = r.headers.get("content-range")?.split_once(' ')?;
    let (span, total) = value.split_once('/')?;
    let (a, b) = span.split_once('-')?;
    let (a, b, n) = (number(a)?, number(b)?.checked_add(1)?, number(total)?);
    (unit.eq_ignore_ascii_case("bytes") && a < b && b <= n).then_some((a..b, n))
}
pub(super) fn serve(e: &Entry, r: &Request) -> Result<Option<Response>> {
    let partial = e.response.status == 206;
    let mut out = e.response.clone();
    if partial && (!r.headers.contains_key("range") || r.method != "GET") {
        return Ok(None);
    }
    if (200..300).contains(&out.status) {
        match conditions(&r.headers, &out.headers) {
            None => return Ok(None),
            Some(200) => (),
            Some(status) => return Ok(Some(empty(out, status))),
        }
    }
    if r.method == "HEAD" {
        out.body.clear();
        out.base64 = false;
        return Ok(Some(out));
    }
    let Some(range) = r.headers.get("range") else {
        return Ok(Some(out));
    };
    if !matches!(out.status, 200 | 206)
        || !if_range(r, &out)
        || out
            .headers
            .get("accept-ranges")
            .is_some_and(|s| s.eq_ignore_ascii_case("none"))
    {
        return Ok((!partial).then_some(out));
    }
    let bytes = raw(&out)?;
    let (bounds, total) = if partial {
        extent(&out).ok_or(Error::Data)?
    } else {
        (0..bytes.len(), bytes.len())
    };
    if bytes.len() != bounds.len() {
        return Err(Error::Data);
    }
    let Some(spans) = ranges(range, total) else {
        return Ok((!partial).then_some(out));
    };
    if spans.is_empty() {
        out = empty(out, 416);
        out.headers
            .insert("content-range".into(), format!("bytes */{total}"));
    } else {
        if spans
            .iter()
            .any(|s| s.start < bounds.start || s.end > bounds.end)
        {
            return Ok(None);
        }
        let slice = |s: &Range<usize>| &bytes[s.start - bounds.start..s.end - bounds.start];
        out.status = 206;
        if spans.len() == 1 {
            let s = &spans[0];
            out.headers.insert(
                "content-range".into(),
                format!("bytes {}-{}/{total}", s.start, s.end - 1),
            );
            set(&mut out, slice(s));
        } else {
            if out.headers.contains_key("content-encoding") {
                return Ok(None);
            }
            let token = revision()?.replace(['+', '/', '='], "X");
            let ty = out
                .headers
                .remove("content-type")
                .unwrap_or_else(|| "application/octet-stream".into());
            out.headers.remove("content-range");
            let mut buf = vec![];
            for s in &spans {
                buf.extend(format!("--{token}\r\nContent-Type: {ty}\r\nContent-Range: bytes {}-{}/{total}\r\n\r\n",s.start,s.end-1).as_bytes());
                if buf.len() + s.len() > 24 * MIB {
                    return Ok(None);
                }
                buf.extend(slice(s));
                buf.extend(b"\r\n");
            }
            buf.extend(format!("--{token}--\r\n").as_bytes());
            out.headers.insert(
                "content-type".into(),
                format!("multipart/byteranges; boundary={token}"),
            );
            set(&mut out, &buf);
        }
    }
    Ok(Some(out))
}
/// Keep disjoint fragments separate. Only merge identical validators with matching overlap.
pub(super) fn part(es: &mut Entries, c: &Context, r: Request, mut resp: Response) -> Result<bool> {
    let Some((mut span, total)) = extent(&resp) else {
        return Ok(false);
    };
    let Some(range) = r.headers.get("range").and_then(|h| ranges(h, total)) else {
        return Ok(false);
    };
    if range.len() != 1
        || range[0] != span
        || !resp.headers.get("etag").is_some_and(|t| strong(t))
        || !if_range(&r, &resp)
        || resp.vary().any(|s| s.eq_ignore_ascii_case("range"))
    {
        return Ok(false);
    }
    let mut bytes = raw(&resp)?;
    if bytes.len() != span.len() {
        return Ok(false);
    }
    let request = variants(&r, &resp);
    let mut matched = vec![];
    for (idx, e) in es.iter().enumerate() {
        if !e.matches(&r, &Options::default()) {
            continue;
        }
        let same = ["etag", "content-encoding", "content-type", "vary"]
            .iter()
            .all(|k| e.response.headers.get(*k) == resp.headers.get(*k))
            && e.request == request;
        if !same || !fresh(e, &r, c.now) {
            matched.push(idx);
            continue;
        }
        if e.response.status == 200 {
            return Ok(true);
        }
        let Some((p, n)) = extent(&e.response) else {
            matched.push(idx);
            continue;
        };
        if n != total {
            matched.push(idx);
            continue;
        }
        if p.start > span.end || span.start > p.end {
            continue;
        }
        let prior = raw(&e.response)?;
        if prior.len() != p.len() {
            return Err(Error::Data);
        }
        let start = p.start.max(span.start);
        let end = p.end.min(span.end);
        if prior[start - p.start..end - p.start] != bytes[start - span.start..end - span.start] {
            return Ok(false);
        }
        let union = p.start.min(span.start)..p.end.max(span.end);
        if union.len() > 24 * MIB {
            return Ok(false);
        }
        let mut buf = vec![0; union.len()];
        buf[p.start - union.start..p.end - union.start].copy_from_slice(&prior);
        buf[span.start - union.start..span.end - union.start].copy_from_slice(&bytes);
        bytes = buf;
        span = union;
        matched.push(idx);
    }
    for i in matched.into_iter().rev() {
        es.remove(i);
    }
    if span.start == 0 && span.end == total {
        resp.status = 200;
        resp.headers.remove("content-range");
    } else {
        resp.headers.insert(
            "content-range".into(),
            format!("bytes {}-{}/{total}", span.start, span.end - 1),
        );
    }
    set(&mut resp, &bytes);
    es.push(Entry {
        url: r.url,
        request,
        response: resp,
        stored: c.now,
        rev: revision()?,
    });
    Ok(true)
}
pub(super) fn head(es: &mut Entries, c: &Context, mut r: Request, resp: Response) -> Result<bool> {
    r.method = "GET".into();
    let Some(i) = es
        .iter()
        .rposition(|e| e.matches(&r, &Options::default()) && e.response.status == 200)
    else {
        return Ok(false);
    };
    let old = &es[i].response;
    let same = ["etag", "last-modified"]
        .iter()
        .all(|k| !resp.headers.contains_key(*k) || resp.headers.get(*k) == old.headers.get(*k));
    let verified = resp.headers.contains_key("etag") || resp.headers.contains_key("last-modified");
    if !same
        || !verified
        || resp.status != 200
        || !resp.body.is_empty()
        || resp
            .headers
            .get("content-length")
            .is_some_and(|v| number(v) != raw(old).ok().map(|b| b.len()))
        || resp
            .headers
            .get("content-encoding")
            .is_some_and(|v| Some(v) != old.headers.get("content-encoding"))
    {
        es.remove(i);
        return Ok(false);
    }
    let mut cached = es.remove(i).response;
    cached.headers.remove("age");
    cached.headers.remove("date");
    cached.headers.extend(resp.headers);
    store(es, c, r, cached)
}

/// Parse parts by the declared byte lengths. A byte sequence resembling a
/// delimiter inside the representation is never used to split a body.
fn unpack(r: &Request, resp: &Response) -> Option<Vec<Response>> {
    let ty = resp.headers.get("content-type")?;
    let mut params = ty.split(';').skip(1).filter_map(|field| {
        let (k, v) = field.split_once('=')?;
        k.trim()
            .eq_ignore_ascii_case("boundary")
            .then_some(v.trim())
    });
    let token = params.next()?;
    let token = token
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(token);
    if params.next().is_some()
        || token.is_empty()
        || token.len() > 70
        || token.ends_with(' ')
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"'()+_,-./:=? ".contains(&b))
    {
        return None;
    }
    if resp.headers.contains_key("content-range")
        || resp.headers.contains_key("content-encoding")
        || resp.vary().any(|s| s.eq_ignore_ascii_case("range"))
    {
        return None;
    }
    let delim = format!("--{token}");
    let body = raw(resp).ok()?;
    let mut cursor = body.as_slice();
    while let Some(rest) = cursor.strip_prefix(b"\r\n") {
        cursor = rest
    }
    let mut parts = vec![];
    let mut expected = None;
    let mut total = None;
    let mut content_type = None;
    loop {
        cursor = cursor.strip_prefix(delim.as_bytes())?;
        if let Some(rest) = cursor.strip_prefix(b"--") {
            if !rest.is_empty() && rest != b"\r\n" {
                return None;
            }
            break;
        }
        if parts.len() >= 16 {
            return None;
        }
        cursor = cursor.strip_prefix(b"\r\n")?;
        let split = cursor
            .windows(4)
            .take(16385)
            .position(|v| v == b"\r\n\r\n")?;
        let fields = std::str::from_utf8(&cursor[..split]).ok()?;
        let mut headers = resp.headers.clone();
        headers.remove("content-type");
        headers.remove("content-length");
        let mut seen = std::collections::BTreeSet::new();
        for line in fields.split("\r\n") {
            let (k, v) = line.split_once(':')?;
            let k = http::header::HeaderName::try_from(k).ok()?.to_string();
            if !seen.insert(k.clone()) {
                return None;
            }
            let v = http::HeaderValue::from_str(v.trim())
                .ok()?
                .to_str()
                .ok()?
                .to_owned();
            match k.as_str() {
                "content-range" | "content-type" | "content-length" => {
                    headers.insert(k, v);
                }
                "etag" if headers.get("etag") == Some(&v) => (),
                _ => return None,
            }
        }
        let mut part = Response {
            status: 206,
            headers,
            body: String::new(),
            base64: true,
        };
        let (span, len) = extent(&part)?;
        if let Some(n) = total {
            if n != len || part.headers.get("content-type") != content_type.as_ref() {
                return None;
            }
        } else {
            total = Some(len);
            content_type = part.headers.get("content-type").cloned();
            expected = Some(ranges(r.headers.get("range")?, len)?);
        }
        let spans = expected.as_mut()?;
        let index = spans.iter().position(|s| s == &span)?;
        spans.remove(index);
        if let Some(n) = part.headers.get("content-length")
            && number(n) != Some(span.len())
        {
            return None;
        }
        cursor = &cursor[split + 4..];
        let data = cursor.get(..span.len())?;
        set(&mut part, data);
        cursor = cursor[span.len()..].strip_prefix(b"\r\n")?;
        parts.push(part);
    }
    if parts.is_empty() || !expected?.is_empty() {
        return None;
    }
    Some(parts)
}
pub(super) fn multipart(es: &mut Entries, c: &Context, r: Request, resp: Response) -> Result<bool> {
    let Some(parts) = unpack(&r, &resp) else {
        return Ok(false);
    };
    // Stage the selected URL only. A malformed last part cannot publish a prefix.
    let mut stage: Entries = es.iter().filter(|e| e.url == r.url).cloned().collect();
    for item in parts {
        let (span, _) = extent(&item).ok_or(Error::Data)?;
        let mut one = r.clone();
        one.headers.insert(
            "range".into(),
            format!("bytes={}-{}", span.start, span.end - 1),
        );
        if !part(&mut stage, c, one, item)? {
            return Ok(false);
        }
    }
    es.retain(|e| e.url != r.url);
    es.extend(stage);
    Ok(true)
}
