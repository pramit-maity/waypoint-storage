//! Named caches and a separate private HTTP representation cache.
mod representation;
use super::*;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub url: String,
    #[serde(default = "get")]
    pub method: String,
    #[serde(default)]
    pub headers: Map<String>,
}
fn get() -> String {
    "GET".into()
}
fn ok() -> u16 {
    200
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    #[serde(default = "ok")]
    pub status: u16,
    #[serde(default)]
    pub headers: Map<String>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub base64: bool,
}
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub ignore_method: bool,
    pub ignore_search: bool,
    pub ignore_vary: bool,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Open(String),
    Has(String),
    Names,
    Delete(String),
    Keys(String),
    Put {
        name: String,
        request: Request,
        response: Response,
    },
    Match {
        #[serde(default)]
        name: Option<String>,
        request: Request,
        #[serde(default)]
        options: Options,
    },
    Remove {
        name: String,
        request: Request,
        #[serde(default)]
        options: Options,
    },
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Http {
    Account {
        epoch: String,
        operation: Box<Http>,
    },
    StoreTimed {
        request: Request,
        response: Response,
        request_time: u64,
    },
    Store {
        request: Request,
        response: Response,
    },
    Lookup(Request),
    Revalidate {
        request: Request,
        validation_id: String,
        response: Response,
    },
    Failed {
        request: Request,
        validation_id: String,
    },
    InvalidateAfter {
        request: Request,
        response: Response,
    },
    Invalidate(String),
    Clear,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    url: String,
    request: Map<String>,
    response: Response,
    stored: u64,
    #[serde(default)]
    rev: String,
}
pub(super) type Entries = Vec<Entry>;
pub(super) type Caches = Vec<(String, Entries)>;
fn normalize(h: Map<String>) -> Result<Map<String>> {
    let mut out = Map::new();
    for (n, v) in h {
        let k = http::header::HeaderName::try_from(&n)
            .map_err(|_| Error::Type)?
            .to_string();
        if http::HeaderValue::from_str(&v).is_err() || out.insert(k, v.trim().into()).is_some() {
            return Err(Error::Type);
        }
    }
    Ok(out)
}
impl Request {
    fn resolve(mut self, c: &Context, loader: bool) -> Result<Self> {
        self.url = c.resolve(&self.url, loader)?.to_string();
        self.headers = normalize(self.headers)?;
        if http::Method::from_bytes(self.method.as_bytes()).is_err() {
            return Err(Error::Type);
        }
        self.method.make_ascii_uppercase();
        Ok(self)
    }
    fn credentials(&self) -> bool {
        ["cookie", "authorization", "proxy-authorization"]
            .iter()
            .any(|k| self.headers.contains_key(*k))
    }
}
impl Response {
    fn vary(&self) -> impl Iterator<Item = &str> {
        self.headers
            .get("vary")
            .into_iter()
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .filter(|v| !v.is_empty())
    }
    fn checked(self) -> Result<Self> {
        self.validate(false)
    }
    fn validate(mut self, partial: bool) -> Result<Self> {
        if !(200..=599).contains(&self.status)
            || (!partial && self.status == 206)
            || ([204, 205, 304].contains(&self.status) && !self.body.is_empty())
        {
            return Err(Error::Type);
        }
        self.headers = normalize(self.headers)?;
        if self.base64 {
            STANDARD.decode(&self.body).map_err(|_| Error::Data)?;
        }
        if self
            .vary()
            .any(|h| h == "*" || http::header::HeaderName::try_from(h).is_err())
        {
            return Err(Error::Type);
        }
        Ok(self)
    }
}
fn strip(s: &str) -> &str {
    s.split_once('?').map_or(s, |v| v.0)
}
impl Entry {
    fn matches(&self, r: &Request, o: &Options) -> bool {
        if (!o.ignore_method && r.method != "GET")
            || (if o.ignore_search {
                strip(&self.url) != strip(&r.url)
            } else {
                self.url != r.url
            })
        {
            return false;
        }
        o.ignore_vary
            || self.response.vary().all(|h| {
                let n = h.to_ascii_lowercase();
                self.request.get(&n) == r.headers.get(&n)
            })
    }
}
fn open(cs: &mut Caches, n: String) -> &mut Entries {
    let i = cs.iter().position(|(k, _)| *k == n).unwrap_or_else(|| {
        cs.push((n, vec![]));
        cs.len() - 1
    });
    &mut cs[i].1
}
pub(super) fn run(cs: &mut Caches, c: &Context, a: Action) -> Result<Value> {
    use Action::*;
    c.secure()?;
    match a {
        Open(n) => {
            open(cs, n);
            Ok(Value::Null)
        }
        Has(n) => Ok(json!(cs.iter().any(|(k, _)| *k == n))),
        Delete(n) => {
            let len = cs.len();
            cs.retain(|(k, _)| *k != n);
            Ok(json!(cs.len() != len))
        }
        Names => Ok(json!(cs.iter().map(|(k, _)| k).collect::<Vec<_>>())),
        Keys(n) => Ok(json!(
            cs.iter()
                .filter(|(k, _)| *k == n)
                .flat_map(|(_, e)| e.iter().map(|h| &h.url))
                .collect::<Vec<_>>()
        )),
        Put {
            name,
            request,
            response,
        } => {
            let mut r = request.resolve(c, false)?;
            if r.method != "GET" {
                return Err(Error::Type);
            }
            let mut response = response.checked()?;
            for h in ["set-cookie", "set-cookie2"] {
                response.headers.remove(h);
            }
            for h in ["cookie", "authorization", "proxy-authorization"] {
                r.headers.remove(h);
            }
            let es = open(cs, name);
            es.retain(|e| !e.matches(&r, &Options::default()));
            es.push(Entry {
                url: r.url,
                request: r.headers,
                response,
                stored: c.now,
                rev: String::new(),
            });
            Ok(Value::Null)
        }
        Match {
            name,
            request,
            options,
        } => {
            let r = request.resolve(c, false)?;
            let found = cs
                .iter()
                .filter(|(k, _)| name.as_ref().is_none_or(|n| n == k))
                .flat_map(|(_, es)| es)
                .find(|e| e.matches(&r, &options));
            Ok(found.map_or(Value::Null, |e| json!(e.response)))
        }
        Remove {
            name,
            request,
            options,
        } => {
            let r = request.resolve(c, false)?;
            let Some((_, es)) = cs.iter_mut().find(|(k, _)| *k == name) else {
                return Ok(json!(false));
            };
            let len = es.len();
            es.retain(|e| !e.matches(&r, &options));
            Ok(json!(len != es.len()))
        }
    }
}

/// Combine repeated list fields before constructing a request or response.
pub fn headers<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Map<String>> {
    let mut out = Map::<String>::new();
    for (k, v) in pairs {
        let k = http::header::HeaderName::try_from(k)
            .map_err(|_| Error::Type)?
            .to_string();
        http::HeaderValue::from_str(v).map_err(|_| Error::Type)?;
        let v = v.trim();
        if let Some(old) = out.get_mut(&k) {
            match k.as_str() {
                "cache-control" | "accept" | "accept-language" | "accept-encoding"
                | "connection" | "vary" | "pragma" | "if-match" | "if-none-match" | "warning"
                | "via" | "link" | "allow" | "content-encoding" | "content-language" => {
                    old.push_str(", ");
                    old.push_str(v);
                }
                "content-length" if v == old => (),
                _ => return Err(Error::Data),
            }
        } else {
            out.insert(k, v.into());
        }
    }
    Ok(out)
}
fn fields(s: &str) -> Option<Vec<&str>> {
    let (mut quoted, mut escaped, mut start) = (false, false, 0);
    let mut values = vec![];
    for (i, b) in s.bytes().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b',' if !quoted => {
                values.push(s[start..i].trim());
                start = i + 1;
            }
            _ => (),
        }
    }
    if quoted || escaped {
        return None;
    }
    values.push(s[start..].trim());
    Some(values)
}
fn directive<'a>(h: &'a Map<String>, name: &str) -> Option<&'a str> {
    let mut found = None;
    for item in fields(h.get("cache-control")?)? {
        let (n, v) = item.split_once('=').unwrap_or((item, ""));
        if !n.trim().eq_ignore_ascii_case(name) {
            continue;
        }
        if found.is_some() {
            return Some("invalid-duplicate");
        }
        let v = v.trim();
        found = Some(
            v.strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(v),
        );
    }
    found
}
fn seconds(v: &str) -> Option<u64> {
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(v.parse::<u64>().unwrap_or(u64::MAX))
}
fn malformed(h: &Map<String>) -> bool {
    h.get("cache-control").is_some_and(|v| fields(v).is_none())
}
fn date(h: &Map<String>, n: &str) -> Option<u64> {
    httpdate::parse_http_date(h.get(n)?)
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}
fn revision() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(backend)?;
    Ok(STANDARD.encode(bytes))
}
fn eligible(r: &Request) -> bool {
    r.method == "GET"
        && !malformed(&r.headers)
        && !r.headers.contains_key("range")
        && !r.credentials()
        && directive(&r.headers, "no-store").is_none()
        && ![
            "if-match",
            "if-none-match",
            "if-modified-since",
            "if-unmodified-since",
        ]
        .iter()
        .any(|k| r.headers.contains_key(*k))
}
fn lifetime(e: &Entry) -> u64 {
    let h = &e.response.headers;
    let then = date(h, "date").unwrap_or(e.stored);
    if let Some(v) = directive(h, "max-age") {
        return seconds(v).unwrap_or(0);
    }
    if h.contains_key("expires") {
        return date(h, "expires").unwrap_or(0).saturating_sub(then);
    }
    if e.url.contains('?') {
        return 0;
    }
    date(h, "last-modified").map_or(0, |lm| (then.saturating_sub(lm) / 10).min(86400))
}
fn age(e: &Entry, t: u64) -> u64 {
    if t < e.stored {
        return u64::MAX;
    }
    let h = &e.response.headers;
    let apparent = e.stored.saturating_sub(date(h, "date").unwrap_or(e.stored));
    apparent
        .max(h.get("age").map_or(0, |v| seconds(v).unwrap_or(u64::MAX)))
        .saturating_add(t - e.stored)
}
fn forced(e: &Entry, r: &Request) -> bool {
    directive(&e.response.headers, "no-cache").is_some()
        || directive(&r.headers, "no-cache").is_some()
        || (!r.headers.contains_key("cache-control")
            && r.headers.get("pragma").is_some_and(|s| {
                s.split(',')
                    .any(|v| v.trim().eq_ignore_ascii_case("no-cache"))
            }))
}
fn fresh(e: &Entry, r: &Request, t: u64) -> bool {
    if forced(e, r) {
        return false;
    }
    let age = age(e, t);
    let max = lifetime(e);
    let min = directive(&r.headers, "min-fresh").map_or(0, |v| seconds(v).unwrap_or(u64::MAX));
    let allowed =
        directive(&r.headers, "max-age").map_or(max, |v| seconds(v).unwrap_or(0).min(max));
    age < allowed && age.saturating_add(min) <= max
}
fn may_stale(e: &Entry, r: &Request, t: u64, directive_name: &str) -> bool {
    if forced(e, r)
        || directive(&e.response.headers, "max-age").is_some_and(|v| seconds(v).is_none())
        || directive(&e.response.headers, "must-revalidate").is_some()
        || directive(&r.headers, "max-age").is_some()
        || directive(&r.headers, "min-fresh").is_some()
    {
        return false;
    }
    let a = age(e, t);
    let life = lifetime(e);
    let headers = if directive_name == "max-stale" {
        &r.headers
    } else {
        &e.response.headers
    };
    let Some(v) = directive(headers, directive_name) else {
        return false;
    };
    let limit = if v.is_empty() && directive_name == "max-stale" {
        u64::MAX
    } else {
        seconds(v).unwrap_or(0)
    };
    a != u64::MAX && a >= life && limit > 0 && a - life <= limit
}
fn variants(r: &Request, resp: &Response) -> Map<String> {
    resp.vary()
        .filter_map(|h| {
            let name = h.to_ascii_lowercase();
            r.headers.get(&name).map(|v| (name, v.clone()))
        })
        .collect()
}
fn clean(h: &mut Map<String>) {
    if let Some(hops) = h.remove("connection") {
        for k in hops.split(',') {
            h.remove(&k.trim().to_ascii_lowercase());
        }
    }
    for k in [
        "keep-alive",
        "transfer-encoding",
        "proxy-connection",
        "trailer",
        "upgrade",
        "te",
        "proxy-authenticate",
        "proxy-authorization",
    ] {
        h.remove(k);
    }
}
fn cacheable(response: &Response) -> bool {
    let h = &response.headers;
    (matches!(
        response.status,
        200 | 203 | 204 | 206 | 300 | 301 | 308 | 404 | 405 | 410 | 414 | 501
    ) || (matches!(
        response.status,
        201 | 202
            | 205
            | 302
            | 303
            | 307
            | 400
            | 403
            | 406
            | 409
            | 413
            | 415
            | 418
            | 422
            | 451
            | 500
            | 502
            | 503
            | 504
    ) && (directive(h, "max-age").and_then(seconds).is_some()
        || date(h, "expires").is_some())))
        && !malformed(h)
        && !h.contains_key("set-cookie")
        && !h.contains_key("set-cookie2")
        && directive(h, "no-store").is_none()
        && !response.vary().any(|h| {
            matches!(
                h.to_ascii_lowercase().as_str(),
                "authorization" | "cookie" | "proxy-authorization"
            )
        })
}
fn store(es: &mut Entries, c: &Context, r: Request, resp: Response) -> Result<bool> {
    if r.credentials()
        || !matches!(r.method.as_str(), "GET" | "HEAD")
        || malformed(&r.headers)
        || directive(&r.headers, "no-store").is_some()
    {
        return Ok(false);
    }
    let Ok(mut response) = resp.validate(true) else {
        return Ok(false);
    };
    if !cacheable(&response) {
        if directive(&response.headers, "no-store").is_some() {
            es.retain(|e| e.url != r.url);
        }
        return Ok(false);
    }
    if response.headers.get("connection").is_some_and(|s| {
        s.split(',').any(|k| {
            matches!(
                k.trim().to_ascii_lowercase().as_str(),
                "cache-control"
                    | "vary"
                    | "content-encoding"
                    | "content-range"
                    | "etag"
                    | "content-length"
            )
        })
    }) {
        return Ok(false);
    }
    clean(&mut response.headers);
    if r.method == "HEAD" {
        return representation::head(es, c, r, response);
    }
    if let Some(v) = response.headers.get("content-length")
        && seconds(v) != Some(representation::raw(&response)?.len() as u64)
    {
        return Ok(false);
    }
    if response.status == 206 {
        if response.headers.get("content-type").is_some_and(|ty| {
            ty.split(';')
                .next()
                .is_some_and(|media| media.trim().eq_ignore_ascii_case("multipart/byteranges"))
        }) {
            return representation::multipart(es, c, r, response);
        }
        return representation::part(es, c, r, response);
    }
    if response.headers.contains_key("content-range")
        || (r.headers.contains_key("range")
            && !r.headers["range"]
                .to_ascii_lowercase()
                .starts_with("bytes="))
    {
        return Ok(false);
    }
    es.retain(|e| !e.matches(&r, &Options::default()));
    let request = variants(&r, &response);
    es.push(Entry {
        url: r.url,
        request,
        response,
        stored: c.now,
        rev: revision()?,
    });
    Ok(true)
}
fn stale_result(e: &Entry, r: &Request, t: u64) -> Value {
    let h = &e.response.headers;
    let mut conditional = Map::new();
    if let Some(etag) = h.get("etag") {
        conditional.insert("if-none-match".into(), etag);
    }
    if let Some(lm) = h.get("last-modified") {
        conditional.insert("if-modified-since".into(), lm);
    }
    let mut out = json!({"state":"stale","validation_id":e.rev,"etag":h.get("etag"),"last_modified":h.get("last-modified"),"conditional":conditional,"age":age(e,t)});
    if may_stale(e, r, t, "stale-while-revalidate") {
        out["state"] = json!("stale_while_revalidate");
        out["response"] = json!(e.response);
    }
    out
}
fn failure(e: &Entry, r: &Request, t: u64) -> Value {
    if may_stale(e, r, t, "stale-if-error") {
        json!({"state":"stale_if_error","response":e.response,"age":age(e,t)})
    } else {
        json!({"state":"error"})
    }
}
fn find(es: &Entries, r: &Request, id: &str) -> Result<usize> {
    if !eligible(r) || id.is_empty() {
        return Err(Error::State);
    }
    es.iter()
        .rposition(|e| e.rev == id && e.matches(r, &Options::default()))
        .ok_or(Error::State)
}
fn revalidate(
    es: &mut Entries,
    c: &Context,
    r: Request,
    id: &str,
    resp: Response,
) -> Result<Value> {
    let i = find(es, &r, id)?;
    if matches!(resp.status, 500 | 502 | 503 | 504) {
        return Ok(failure(&es[i], &r, c.now));
    }
    if resp.status != 304 {
        let stored = store(es, c, r, resp)?;
        return Ok(json!({"state":"network","stored":stored}));
    }
    // Require a validator for the selected variant. Fall back to a full fetch
    // on disagreement. A 304 never replaces the representation body.
    let Ok(reply) = resp.checked() else {
        es.remove(i);
        return Ok(json!({"state":"retry"}));
    };
    let mut h = reply.headers;
    let e = &mut es[i];
    let old = &mut e.response.headers;
    let verified = if let Some(tag) = h.get("etag") {
        old.get("etag") == Some(tag)
    } else if let Some(lm) = h.get("last-modified") {
        old.get("last-modified") == Some(lm)
    } else {
        false
    };
    let changed_vary = h.get("vary").is_some_and(|v| {
        let names = |s: &str| {
            s.split(',')
                .map(|k| k.trim().to_ascii_lowercase())
                .collect::<std::collections::BTreeSet<_>>()
        };
        old.get("vary").is_none_or(|prev| names(prev) != names(v))
    });
    if !verified
        || changed_vary
        || h.get("content-encoding")
            .is_some_and(|v| Some(v) != old.get("content-encoding"))
        || malformed(&h)
        || h.contains_key("set-cookie")
        || h.contains_key("set-cookie2")
        || directive(&h, "no-store").is_some()
    {
        es.remove(i);
        return Ok(json!({"state":"retry"}));
    }
    clean(&mut h);
    for k in ["content-length", "content-encoding", "content-range"] {
        h.remove(k);
    }
    old.remove("age");
    old.remove("date");
    old.extend(h);
    if !cacheable(&e.response) {
        es.remove(i);
        return Ok(json!({"state":"retry"}));
    }
    e.request = variants(&r, &e.response);
    e.stored = c.now;
    e.rev = revision()?;
    Ok(json!({"state":"revalidated","response":e.response}))
}
pub(super) fn http_run(es: &mut Entries, c: &Context, a: Http) -> Result<Value> {
    let Http::Account { epoch, operation } = a else {
        return run_http(es, c, a);
    };
    if epoch.len() != 32 || !epoch.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Security);
    }
    let mut action = *operation;
    if matches!(action, Http::InvalidateAfter { .. } | Http::Invalidate(_)) {
        return run_http(es, c, action);
    }
    let req = match &mut action {
        Http::Store { request, .. }
        | Http::StoreTimed { request, .. }
        | Http::Lookup(request)
        | Http::Revalidate { request, .. }
        | Http::Failed { request, .. } => Some(request),
        _ => None,
    };
    if let Some(r) = req {
        r.headers.retain(|k, _| {
            !k.eq_ignore_ascii_case("cookie") && !k.eq_ignore_ascii_case("authorization")
        });
    }
    // A non-HTTP prefix also prevents a v2 reader selecting a credentialed entry.
    let prefix = format!("account:{epoch}:");
    let (mut subset, rest): (Entries, Entries) = std::mem::take(es)
        .into_iter()
        .partition(|e| e.url.starts_with(&prefix));
    for e in &mut subset {
        e.url.drain(..prefix.len());
    }
    let result = run_http(&mut subset, c, action);
    for e in &mut subset {
        e.url.insert_str(0, &prefix)
    }
    *es = rest;
    es.extend(subset);
    result
}
fn original(s: &str) -> &str {
    s.strip_prefix("account:")
        .and_then(|v| v.split_once(':'))
        .map_or(s, |(_, u)| u)
}
fn run_http(es: &mut Entries, c: &Context, a: Http) -> Result<Value> {
    match a {
        Http::Account { .. } => Err(Error::Type),
        Http::StoreTimed {
            request,
            mut response,
            request_time,
        } => {
            let delay = c.now.checked_sub(request_time).ok_or(Error::Data)?;
            let mut h = normalize(response.headers)?;
            let old = h.get("age").map_or(0, |v| seconds(v).unwrap_or(u64::MAX));
            h.insert("age".into(), old.saturating_add(delay).to_string());
            response.headers = h;
            Ok(json!(store(es, c, request.resolve(c, true)?, response)?))
        }

        Http::Clear => {
            es.clear();
            Ok(Value::Null)
        }
        Http::Invalidate(raw) => {
            let u = c.resolve(&raw, true)?;
            let n = es.len();
            es.retain(|e| original(&e.url) != u.as_str());
            Ok(json!(n - es.len()))
        }
        Http::InvalidateAfter { request, response } => {
            let r = request.resolve(c, true)?;
            if matches!(r.method.as_str(), "GET" | "HEAD" | "OPTIONS" | "TRACE")
                || !(200..400).contains(&response.status)
            {
                return Ok(json!(0));
            }
            let h = normalize(response.headers)?;
            let target = url(&r.url)?;
            let mut urls = vec![r.url];
            for k in ["location", "content-location"] {
                if let Some(v) = h.get(k)
                    && let Ok(u) = target.join(v)
                    && u.origin() == target.origin()
                {
                    urls.push(url(u.as_str())?.to_string());
                }
            }
            let n = es.len();
            es.retain(|e| !urls.iter().any(|u| u == original(&e.url)));
            Ok(json!(n - es.len()))
        }
        Http::Store { request, response } => {
            Ok(json!(store(es, c, request.resolve(c, true)?, response)?))
        }
        Http::Revalidate {
            request,
            validation_id,
            response,
        } => revalidate(es, c, request.resolve(c, true)?, &validation_id, response),
        Http::Failed {
            request,
            validation_id,
        } => {
            let r = request.resolve(c, true)?;
            Ok(failure(&es[find(es, &r, &validation_id)?], &r, c.now))
        }
        Http::Lookup(request) => {
            let r = request.resolve(c, true)?;
            let only = directive(&r.headers, "only-if-cached").is_some();

            if matches!(r.method.as_str(), "GET" | "HEAD")
                && !r.credentials()
                && !malformed(&r.headers)
                && directive(&r.headers, "no-store").is_none()
            {
                let mut get = r.clone();
                get.method = "GET".into();
                for e in es
                    .iter_mut()
                    .rev()
                    .filter(|e| e.matches(&get, &Options::default()))
                {
                    let state = if fresh(e, &r, c.now) {
                        Some("fresh")
                    } else if may_stale(e, &r, c.now, "max-stale") {
                        Some("stale_allowed")
                    } else {
                        None
                    };
                    if let Some(state) = state {
                        if let Some(response) = representation::serve(e, &r)? {
                            return Ok(
                                json!({"state":state,"response":response,"age":age(e,c.now)}),
                            );
                        }
                    } else if !only && eligible(&r) && e.response.status != 206 {
                        if e.rev.is_empty() {
                            e.rev = revision()?
                        }
                        return Ok(stale_result(e, &r, c.now));
                    }
                }
            }
            if only {
                Ok(json!({"state":"gateway_timeout","status":504}))
            } else {
                Ok(json!({"state":"miss"}))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheMode {
    Default,
    NoStore,
    Reload,
    NoCache,
    ForceCache,
    OnlyIfCached,
}
/// Status of a synchronous GET serviced by the host's transport.
#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    Network,
    Cache,
    Validated,
    StaleOnError,
    OnlyIfCachedMiss,
}
#[derive(Debug)]
pub struct Fetched {
    pub source: Source,
    pub response: Response,
}
impl Storage {
    /// Anonymous same-origin GET. The host performs transport and redirect checks.
    /// A stale-while-revalidate entry is validated synchronously in this helper.
    pub fn fetch_get<F>(
        &mut self,
        page: &str,
        top: Option<&str>,
        req: Request,
        send: F,
    ) -> Result<Fetched>
    where
        F: FnMut(&Request) -> Result<Response>,
    {
        self.fetch_with_mode(page, top, req, CacheMode::Default, send)
    }
    pub fn fetch_with_mode<F>(
        &mut self,
        page: &str,
        top: Option<&str>,
        req: Request,
        mode: CacheMode,
        mut send: F,
    ) -> Result<Fetched>
    where
        F: FnMut(&Request) -> Result<Response>,
    {
        let mut batch = Batch::new(page, vec![]);
        batch.top = top.map(str::to_owned);
        let req = req.resolve(&Context::new(&batch, now())?, true)?;
        if req.method != "GET" || req.credentials() {
            return Err(Error::Security);
        }
        let mut action = |a: Http| -> Result<Value> {
            let mut b = Batch::new(page, vec![Op::Http { action: a }]);
            b.top = top.map(str::to_owned);
            self.apply(b)?.results.pop().ok_or(Error::State)
        };
        let cached = |v: &Value, source: Source| -> Result<Fetched> {
            let mut response: Response =
                serde_json::from_value(v["response"].clone()).map_err(backend)?;
            if let Some(n) = v["age"].as_u64() {
                response.headers.insert("age".into(), n.to_string());
            }
            Ok(Fetched { source, response })
        };
        let mut lookup = req.clone();
        let append = |r: &mut Request, token: &str| {
            let h = r.headers.entry("cache-control".to_string()).or_default();
            if !h.is_empty() {
                h.push_str(", ")
            }
            h.push_str(token);
        };
        let only = directive(&req.headers, "only-if-cached").is_some();
        match mode {
            CacheMode::NoCache => append(&mut lookup, "no-cache"),
            CacheMode::ForceCache | CacheMode::OnlyIfCached => {
                if directive(&req.headers, "max-stale").is_none() {
                    append(&mut lookup, "max-stale")
                }
                if mode == CacheMode::OnlyIfCached && !only {
                    append(&mut lookup, "only-if-cached")
                }
            }
            _ => (),
        }
        let found = if matches!(mode, CacheMode::NoStore | CacheMode::Reload) {
            if only {
                json!({"state":"gateway_timeout"})
            } else {
                json!({"state":"miss"})
            }
        } else {
            action(Http::Lookup(lookup))?
        };
        match found["state"].as_str() {
            Some("fresh" | "stale_allowed") => return cached(&found, Source::Cache),
            Some("gateway_timeout") => {
                return Ok(Fetched {
                    source: Source::OnlyIfCachedMiss,
                    response: Response {
                        status: 504,
                        headers: Map::new(),
                        body: String::new(),
                        base64: false,
                    },
                });
            }
            Some("stale" | "stale_while_revalidate") => {
                let validation_id = found["validation_id"]
                    .as_str()
                    .ok_or(Error::State)?
                    .to_owned();
                let mut conditional = req.clone();
                let extra: Map<String> =
                    serde_json::from_value(found["conditional"].clone()).map_err(backend)?;
                conditional.headers.extend(extra);
                let resp = match send(&conditional) {
                    Ok(v) => v,
                    Err(err) => {
                        let fallback = action(Http::Failed {
                            request: req,
                            validation_id,
                        })?;
                        if fallback["state"] == "stale_if_error" {
                            return cached(&fallback, Source::StaleOnError);
                        }
                        return Err(err);
                    }
                };
                let next = action(Http::Revalidate {
                    request: req.clone(),
                    validation_id,
                    response: resp.clone(),
                })?;
                match next["state"].as_str() {
                    Some("revalidated") => return cached(&next, Source::Validated),
                    Some("stale_if_error") => return cached(&next, Source::StaleOnError),
                    Some("retry") => (),
                    _ => {
                        return Ok(Fetched {
                            source: Source::Network,
                            response: resp,
                        });
                    }
                }
            }
            _ => (),
        }
        let response = send(&req)?;
        if response.status == 304
            && !req.headers.contains_key("if-none-match")
            && !req.headers.contains_key("if-modified-since")
        {
            return Err(Error::Data);
        }
        if mode != CacheMode::NoStore {
            action(Http::Store {
                request: req,
                response: response.clone(),
            })?;
        }
        Ok(Fetched {
            source: Source::Network,
            response,
        })
    }
}

/// Discard replaceable HTTP data before denying a user-data write. Keep
/// named Cache Storage separate because the site owns its offline entries.
pub(super) fn reclaim(es: &mut Entries, t: u64, mut target: usize) -> Result<()> {
    let mut order: Vec<_> = es
        .iter()
        .enumerate()
        .map(|(i, e)| (age(e, t) < lifetime(e), e.stored, i))
        .collect();
    order.sort_unstable();
    let mut remove = std::collections::BTreeSet::new();
    for (_, _, i) in order {
        if target == 0 {
            break;
        }
        target =
            target.saturating_sub(encode(&es[i])?.len() + usize::from(remove.len() + 1 < es.len()));
        remove.insert(i);
    }
    let mut pos = 0;
    es.retain(|_| {
        pos += 1;
        !remove.contains(&(pos - 1))
    });
    Ok(())
}
