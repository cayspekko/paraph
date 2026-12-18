//! The edge of the program: a request comes in, a reply goes out.
//!
//! Handlers never see `tiny_http`. They take a `Req` and return a `Reply`,
//! both plain data, which keeps them easy to read and easy to test.

use std::io::Read;

/// The largest body we accept: a generous PDF.
pub const MAX_BODY: usize = 64 << 20;

pub struct Req {
    pub method: String,
    pub path: String,
    pub query: String,
    pub body: Vec<u8>,
    host: String,
    origin: Option<String>,
    fetch_site: Option<String>,
    cookies: String,
    pub if_none_match: Option<String>,
    pub accepts_gzip: bool,
    pub secure: bool,
}

impl Req {
    pub fn read(rq: &mut tiny_http::Request) -> Result<Req, Reply> {
        let header = |name: &'static str| rq.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str().to_owned());
        let (path, query) = rq.url().split_once('?').unwrap_or((rq.url(), ""));
        let mut req = Req {
            method: rq.method().as_str().to_owned(),
            path: path.to_owned(),
            query: query.to_owned(),
            body: Vec::new(),
            host: header("Host").unwrap_or_default(),
            origin: header("Origin"),
            fetch_site: header("Sec-Fetch-Site"),
            cookies: header("Cookie").unwrap_or_default(),
            if_none_match: header("If-None-Match"),
            accepts_gzip: header("Accept-Encoding").is_some_and(|v| v.contains("gzip")),
            secure: header("X-Forwarded-Proto").is_some_and(|v| v == "https"),
        };
        if rq.body_length().is_some_and(|n| n > MAX_BODY) {
            return Err(Reply::text(413, "That file is too large."));
        }
        let read = rq.as_reader().take(MAX_BODY as u64 + 1).read_to_end(&mut req.body);
        match read {
            Ok(n) if n <= MAX_BODY => Ok(req),
            Ok(_) => Err(Reply::text(413, "That file is too large.")),
            Err(_) => Err(Reply::text(400, "The upload was interrupted.")),
        }
    }

    /// A query-string parameter.
    pub fn param(&self, name: &str) -> Option<String> {
        pairs(&self.query).find(|(key, _)| key == name).map(|(_, value)| value)
    }

    /// A field of a submitted form.
    pub fn field(&self, name: &str) -> Option<String> {
        pairs(std::str::from_utf8(&self.body).unwrap_or("")).find(|(key, _)| key == name).map(|(_, value)| value)
    }

    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies.split(';').filter_map(|pair| pair.trim().split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| value)
    }

    /// Was this request made by one of our own pages? Browsers say so directly
    /// in Sec-Fetch-Site; where that is missing, a foreign Origin gives it away.
    pub fn is_same_origin(&self) -> bool {
        match (&self.fetch_site, &self.origin) {
            (Some(site), _) => site == "same-origin" || site == "none",
            (None, Some(origin)) => origin.split_once("://").is_some_and(|(_, host)| host == self.host),
            (None, None) => true,
        }
    }
}

fn pairs(encoded: &str) -> impl Iterator<Item = (String, String)> + '_ {
    encoded.split('&').filter(|pair| !pair.is_empty()).map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (unescape(key), unescape(value))
    })
}

/// Decode `%41` and `+` as found in query strings and forms.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(bytes.len()), 0);
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        match (hex, bytes[i]) {
            (Some(byte), _) => (out.push(byte), i += 3),
            (None, b'+') => (out.push(b' '), i += 1),
            (None, byte) => (out.push(byte), i += 1),
        };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Encode text for use inside a URL or a header.
pub fn escape(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Reply {
    pub fn new(status: u16, kind: &str, body: impl Into<Vec<u8>>) -> Reply {
        Reply { status, headers: vec![("Content-Type", kind.to_owned())], body: body.into() }
    }

    pub fn html(status: u16, page: String) -> Reply {
        Reply::new(status, "text/html; charset=utf-8", page).header("Cache-Control", "no-store").header(
            "Content-Security-Policy",
            "default-src 'self'; img-src 'self' data: blob:; font-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; \
             object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
        )
    }

    pub fn text(status: u16, message: impl Into<String>) -> Reply {
        Reply::new(status, "text/plain; charset=utf-8", message.into()).header("Cache-Control", "no-store")
    }

    pub fn redirect(to: &str) -> Reply {
        Reply::text(303, "").header("Location", to)
    }

    pub fn pdf(bytes: Vec<u8>, filename: &str, download: bool) -> Reply {
        let plain: String = filename.chars().map(|c| if c.is_ascii_alphanumeric() || " .-_()".contains(c) { c } else { '_' }).collect();
        let how = if download { "attachment" } else { "inline" };
        Reply::new(200, "application/pdf", bytes)
            .header("Content-Disposition", format!("{how}; filename=\"{plain}\"; filename*=UTF-8''{}", escape(filename)))
            .header("Cache-Control", "private, no-store")
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Reply {
        self.headers.push((name, value.into()));
        self
    }

    pub fn send(self, rq: tiny_http::Request) {
        let mut response = tiny_http::Response::from_data(self.body).with_status_code(self.status);
        let always = [("X-Content-Type-Options", "nosniff"), ("Referrer-Policy", "same-origin")];
        for (name, value) in self.headers.iter().map(|(n, v)| (*n, v.as_str())).chain(always) {
            // Header values we build are always ASCII; anything else is dropped rather than sent broken.
            if let Ok(header) = tiny_http::Header::from_bytes(name, value) {
                response.add_header(header);
            }
        }
        let _ = rq.respond(response); // the client may have gone away; nothing to do about it
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(query: &str, body: &str, host: &str, origin: Option<&str>, cookies: &str) -> Req {
        let fetch_site = None;
        Req {
            method: "POST".into(),
            path: "/".into(),
            query: query.into(),
            body: body.into(),
            host: host.into(),
            origin: origin.map(str::to_owned),
            fetch_site,
            cookies: cookies.into(),
            if_none_match: None,
            accepts_gzip: false,
            secure: false,
        }
    }

    #[test]
    fn reads_parameters_fields_and_cookies() {
        let rq = req("name=Lease%20%E2%9C%8D.pdf&x", "email=ada%40example.com&password=a+b%2Bc", "", None, "theme=dark; paraph=abc.def");
        assert_eq!(rq.param("name").unwrap(), "Lease ✍.pdf");
        assert_eq!(rq.param("x").unwrap(), "");
        assert_eq!(rq.field("email").unwrap(), "ada@example.com");
        assert_eq!(rq.field("password").unwrap(), "a b+c");
        assert_eq!(rq.cookie("paraph"), Some("abc.def"));
        assert_eq!(rq.cookie("missing"), None);
    }

    #[test]
    fn tells_its_own_pages_from_other_sites() {
        assert!(req("", "", "sign.example.com", Some("https://sign.example.com"), "").is_same_origin());
        assert!(req("", "", "localhost:7878", None, "").is_same_origin());
        assert!(!req("", "", "sign.example.com", Some("https://evil.example"), "").is_same_origin());
        assert!(!req("", "", "sign.example.com", Some("null"), "").is_same_origin());

        // When the browser states it outright, that settles it.
        let stated = |site: &str| Req { fetch_site: Some(site.into()), ..req("", "", "sign.example.com", Some("null"), "") };
        assert!(stated("same-origin").is_same_origin());
        assert!(!stated("cross-site").is_same_origin());
        assert!(!stated("same-site").is_same_origin());
    }

    #[test]
    fn escaping_round_trips() {
        let name = "Lease ✍ (final).pdf";
        assert_eq!(unescape(&escape(name)), name);
    }
}
