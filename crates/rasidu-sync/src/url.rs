//! Connection URL parsing and password masking.

/// The mask that replaces a password.
pub const MASK: &str = "****";

/// The parts of a `scheme://user:password@host:port/path?query` URL.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedUrl {
    pub scheme: String,
    pub user: String,
    pub password: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
    pub query: Vec<(String, String)>,
}

/// Decodes `%XX` sequences. Invalid sequences stay unchanged.
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && s.is_char_boundary(i + 1)
            && s.is_char_boundary(i + 3)
        {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses a URL. Returns `None` when the text has no `://`.
pub fn parse(url: &str) -> Option<ParsedUrl> {
    let (scheme, rest) = url.split_once("://")?;
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let (userinfo, hostport) = match authority.rfind('@') {
        Some(i) => (Some(&authority[..i]), &authority[i + 1..]),
        None => (None, authority),
    };
    let (user, password) = match userinfo {
        Some(ui) => match ui.split_once(':') {
            Some((u, p)) => (percent_decode(u), Some(percent_decode(p))),
            None => (percent_decode(ui), None),
        },
        None => (String::new(), None),
    };
    let split = if hostport.starts_with('[') {
        hostport
            .find("]:")
            .map(|i| (&hostport[..i + 1], &hostport[i + 2..]))
    } else {
        hostport.rsplit_once(':')
    };
    let (host, port) = match split.map(|(h, p)| (h, p.parse::<u16>())) {
        Some((h, Ok(port))) => (h.to_string(), Some(port)),
        _ => (hostport.to_string(), None),
    };
    let (path, query_str) = match tail.split_once('?') {
        Some((p, q)) => (p, q),
        None => (tail, ""),
    };
    let query = query_str
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| match kv.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(kv), String::new()),
        })
        .collect();
    Some(ParsedUrl {
        scheme: scheme.to_ascii_lowercase(),
        user,
        password,
        host,
        port,
        path: path.trim_start_matches('/').to_string(),
        query,
    })
}

fn is_secret_key(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    k == "password" || k == "pwd" || k == "pass"
}

/// Masks the password in a URL or in a `key=value;` connection string.
/// The function also masks `password=` query parameters.
pub fn mask(url: &str) -> String {
    if let Some((scheme, rest)) = url.split_once("://") {
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        let authority = match authority.rfind('@') {
            Some(i) => {
                let ui = &authority[..i];
                let host = &authority[i + 1..];
                match ui.split_once(':') {
                    Some((u, _)) => format!("{u}:{MASK}@{host}"),
                    None => authority.to_string(),
                }
            }
            None => authority.to_string(),
        };
        let tail = match tail.split_once('?') {
            Some((p, q)) => {
                let q: Vec<String> = q
                    .split('&')
                    .map(|kv| match kv.split_once('=') {
                        Some((k, _)) if is_secret_key(k) => format!("{k}={MASK}"),
                        _ => kv.to_string(),
                    })
                    .collect();
                format!("{p}?{}", q.join("&"))
            }
            None => tail.to_string(),
        };
        format!("{scheme}://{authority}{tail}")
    } else {
        url.split(';')
            .map(|kv| match kv.split_once('=') {
                Some((k, _)) if is_secret_key(k) => format!("{k}={MASK}"),
                _ => kv.to_string(),
            })
            .collect::<Vec<_>>()
            .join(";")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_userinfo_password() {
        assert_eq!(
            mask("postgres://shop:s3cr%40t@db.example.com:5432/pos"),
            "postgres://shop:****@db.example.com:5432/pos"
        );
        assert_eq!(
            mask("mysql://root:pw@localhost/rasidu?ssl-mode=REQUIRED"),
            "mysql://root:****@localhost/rasidu?ssl-mode=REQUIRED"
        );
    }

    #[test]
    fn masks_password_with_at_sign() {
        assert_eq!(
            mask("mongodb://u:p@ss@h:27017/db"),
            "mongodb://u:****@h:27017/db"
        );
    }

    #[test]
    fn keeps_url_without_password() {
        assert_eq!(mask("postgres://shop@host/pos"), "postgres://shop@host/pos");
        assert_eq!(mask("postgres://host/pos"), "postgres://host/pos");
    }

    #[test]
    fn masks_query_and_ado_strings() {
        assert_eq!(
            mask("sqlserver://h:1433/db?user=sa&password=x&encrypt=true"),
            "sqlserver://h:1433/db?user=sa&password=****&encrypt=true"
        );
        assert_eq!(
            mask("server=tcp:h,1433;User Id=sa;Password=Secret1;TrustServerCertificate=true"),
            "server=tcp:h,1433;User Id=sa;Password=****;TrustServerCertificate=true"
        );
        assert_eq!(mask("Server=h;PWD=abc"), "Server=h;PWD=****");
    }

    #[test]
    fn mask_never_contains_password() {
        for u in [
            "postgres://a:topsecret@h/d",
            "mongodb+srv://a:topsecret@cluster.x.net/?retryWrites=true",
            "Server=h;Password=topsecret;",
        ] {
            assert!(!mask(u).contains("topsecret"), "{u}");
        }
    }

    #[test]
    fn parses_parts() {
        let p = parse("sqlserver://sa:P%40ss@localhost:1433/rasidu?encrypt=false&trust_cert=true")
            .unwrap_or_default();
        assert_eq!(p.scheme, "sqlserver");
        assert_eq!(p.user, "sa");
        assert_eq!(p.password.as_deref(), Some("P@ss"));
        assert_eq!(p.host, "localhost");
        assert_eq!(p.port, Some(1433));
        assert_eq!(p.path, "rasidu");
        assert_eq!(p.query.len(), 2);
        assert!(parse("no scheme").is_none());
    }
}
