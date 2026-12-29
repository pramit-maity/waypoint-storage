use super::*;
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Same {
    Strict,
    Lax,
    None,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Cookie {
    name: String,
    value: String,
    domain: String,
    path: String,
    host_only: bool,
    secure: bool,
    http_only: bool,
    same: Same,
    partition: Option<String>,
    expires: Option<u64>,
    created: u64,
}
pub(super) type Jar = Vec<Cookie>;
impl Cookie {
    pub fn live(&self, t: u64) -> bool {
        self.expires.is_none_or(|n| n > t)
    }
    pub fn belongs(&self, site: &str) -> bool {
        let d = psl::domain_str(&self.domain).unwrap_or(&self.domain);
        self.partition.as_deref() == Some(site)
            || site
                .split_once("://")
                .is_some_and(|(_, host)| host == d || host == self.domain)
    }
    fn same_key(&self, b: &Self) -> bool {
        self.name == b.name
            && self.domain == b.domain
            && self.path == b.path
            && self.partition == b.partition
            && self.host_only == b.host_only
    }
}
pub(super) fn durable(jar: &Jar) -> Result<Vec<u8>> {
    let list: Vec<_> = jar.iter().filter(|x| x.expires.is_some()).collect();
    if list.is_empty() {
        Ok(vec![])
    } else {
        encode(&list)
    }
}
fn domain(host: &str, d: &str) -> bool {
    host == d || host.strip_suffix(d).is_some_and(|s| s.ends_with('.'))
}
fn path(p: &str, rule: &str) -> bool {
    p == rule
        || p.strip_prefix(rule)
            .is_some_and(|v| rule.ends_with('/') || v.starts_with('/'))
}
fn norm(s: &str) -> Option<String> {
    let d = s.strip_prefix('.').unwrap_or(s);
    if d.is_empty()
        || d.ends_with('.')
        || d.contains("..")
        || d.contains(['/', ':', '@', '%', '?', '#', '\\'])
    {
        return None;
    }
    match url::Host::parse(d).ok()? {
        url::Host::Domain(h) => Some(h),
        _ => None,
    }
}
fn age(s: &str) -> Option<i64> {
    let digits = s.strip_prefix('-').unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(s.parse().unwrap_or(if s.starts_with('-') {
        i64::MIN
    } else {
        i64::MAX
    }))
}
pub(super) fn set(jar: &mut Jar, c: &Context, line: &str, script: bool) -> bool {
    if line.len() > 4096 || line.bytes().any(|b| b < 32 || b == 127) {
        return false;
    }
    let mut parts = line.split(';');
    let Some((n, v)) = parts.next().and_then(|s| s.split_once('=')) else {
        return false;
    };
    let name = n.trim();
    let value = v.trim();
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_\x60|~".contains(&b))
    {
        return false;
    }
    let host = c.page.host_str().unwrap_or_default();
    let default = c
        .page
        .path()
        .rsplit_once('/')
        .map(|(p, _)| p)
        .filter(|p| !p.is_empty())
        .unwrap_or("/");
    let mut x = Cookie {
        name: name.into(),
        value: value.into(),
        domain: host.into(),
        host_only: true,
        path: default.into(),
        secure: false,
        http_only: false,
        same: Same::Lax,
        expires: None,
        partition: None,
        created: 0,
    };
    let mut max_age = None;
    let mut root = false;
    for part in parts {
        let (k, v) = part.trim().split_once('=').unwrap_or((part.trim(), ""));
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "secure" => x.secure = true,
            "httponly" => x.http_only = true,
            "partitioned" => x.partition = Some(c.top.clone()),
            "domain" => {
                let Some(d) = norm(v) else { return false };
                if c.page.domain().is_none() || !domain(host, &d) || psl::domain_str(&d).is_none() {
                    return false;
                }
                x.domain = d;
                x.host_only = false;
            }
            "path" => {
                root = v == "/";
                x.path = if v.starts_with('/') {
                    v.into()
                } else {
                    default.into()
                }
            }
            "samesite" => {
                x.same = match v.to_ascii_lowercase().as_str() {
                    "none" => Same::None,
                    "strict" => Same::Strict,
                    _ => Same::Lax,
                }
            }
            "max-age" => {
                if let Some(n) = age(v) {
                    max_age = Some(n)
                }
            }
            "expires" => {
                if let Ok(t) = httpdate::parse_http_date(v) {
                    x.expires = Some(t.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs())
                }
            }
            _ => (),
        }
    }
    let https = c.page.scheme() == "https";
    let prefix = name.to_ascii_lowercase();
    if (script && x.http_only)
        || (x.secure && !https)
        || (c.third && (x.partition.is_none() || x.same != Same::None))
        || ((x.same == Same::None
            || x.partition.is_some()
            || prefix.starts_with("__secure-")
            || prefix.starts_with("__host-")
            || prefix.starts_with("__http-"))
            && !x.secure)
        || (prefix.starts_with("__host-") && (!x.host_only || !root))
        || ((prefix.starts_with("__http-") || prefix.starts_with("__host-http-")) && !x.http_only)
    {
        return false;
    }
    if !https
        && jar.iter().any(|old| {
            old.secure
                && old.name == x.name
                && old.partition == x.partition
                && (domain(&old.domain, &x.domain) || domain(&x.domain, &old.domain))
                && path(&x.path, &old.path)
        })
    {
        return false;
    }
    if let Some(n) = max_age {
        x.expires = Some(c.now.saturating_add(n.max(0) as u64))
    }
    x.expires = x.expires.map(|t| t.min(c.now.saturating_add(400 * 86400)));
    if let Some(i) = jar.iter().position(|a| a.same_key(&x)) {
        if script && jar[i].http_only {
            return false;
        }
        x.created = jar.remove(i).created;
    } else {
        x.created = jar
            .iter()
            .map(|old| old.created)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }
    if x.live(c.now) {
        if jar.len() >= 3000
            || jar
                .iter()
                .filter(|y| y.domain == x.domain && y.partition == x.partition)
                .count()
                >= 180
        {
            return false;
        }
        jar.push(x)
    }
    true
}
pub(super) fn header(
    jar: &Jar,
    c: &Context,
    script: bool,
    navigation: bool,
    cross_site: bool,
) -> String {
    let host = c.page.host_str().unwrap_or_default();
    let mut allowed: Vec<_> = jar
        .iter()
        .filter(|x| {
            (!x.secure || c.page.scheme() == "https")
                && (!script || !x.http_only)
                && x.partition.as_ref().map_or(!c.third, |s| s == &c.top)
                && (!(c.third || cross_site)
                    || x.same == Same::None
                    || (x.same == Same::Lax && navigation && !script))
                && (x.domain == host || (!x.host_only && domain(host, &x.domain)))
                && path(c.page.path(), &x.path)
        })
        .collect();
    allowed.sort_by_key(|x| (std::cmp::Reverse(x.path.len()), x.created));
    allowed
        .into_iter()
        .map(|x| format!("{}={}", x.name, x.value))
        .collect::<Vec<_>>()
        .join("; ")
}
