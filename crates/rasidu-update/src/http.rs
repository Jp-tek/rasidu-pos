//! The real HTTP client: ureq with rustls (ring) and the webpki root certificates.
//! No token is sent. GitHub allows 60 requests an hour for each IP address without one.

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use crate::check::{Fetch, FetchError};
use crate::USER_AGENT;

pub struct UreqFetch {
    api: ureq::Agent,
    download: ureq::Agent,
}

impl Default for UreqFetch {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqFetch {
    pub fn new() -> Self {
        let api = ureq::Agent::config_builder()
            .user_agent(USER_AGENT)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        // The installer is about 13 MB. A slow shop connection can need some minutes.
        let download = ureq::Agent::config_builder()
            .user_agent(USER_AGENT)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .timeout_global(Some(Duration::from_secs(30 * 60)))
            .build()
            .into();
        UreqFetch { api, download }
    }
}

fn map_err(e: ureq::Error) -> FetchError {
    match e {
        ureq::Error::Timeout(_) => FetchError::Timeout,
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => {
            FetchError::Offline(e.to_string())
        }
        ureq::Error::Io(io) if io.kind() == std::io::ErrorKind::TimedOut => FetchError::Timeout,
        ureq::Error::Io(io) => FetchError::Offline(io.to_string()),
        ureq::Error::BodyExceedsLimit(_) => FetchError::TooLarge,
        ureq::Error::StatusCode(s) => status_err(s),
        other => FetchError::Offline(other.to_string()),
    }
}

fn status_err(status: u16) -> FetchError {
    match status {
        403 | 429 => FetchError::RateLimited,
        404 => FetchError::NotFound,
        s => FetchError::Status(s),
    }
}

impl Fetch for UreqFetch {
    fn get_text(&self, url: &str, accept: &str, max: u64) -> Result<String, FetchError> {
        let mut resp = self
            .api
            .get(url)
            .header("Accept", accept)
            .header("X-GitHub-Api-Version", "2022-11-28")
            .call()
            .map_err(map_err)?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(status_err(status));
        }
        resp.body_mut()
            .with_config()
            .limit(max)
            .read_to_string()
            .map_err(map_err)
    }

    fn download(&self, url: &str, dest: &Path, max: u64) -> Result<u64, FetchError> {
        let mut resp = self
            .download
            .get(url)
            .header("Accept", "application/octet-stream")
            .call()
            .map_err(map_err)?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(status_err(status));
        }
        let mut reader = resp.body_mut().with_config().limit(max + 1).reader();
        let mut file = std::fs::File::create(dest).map_err(|e| FetchError::Io(e.to_string()))?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut total: u64 = 0;
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                    return Err(FetchError::Timeout)
                }
                Err(e) => return Err(FetchError::Offline(e.to_string())),
            };
            total += n as u64;
            if total > max {
                return Err(FetchError::TooLarge);
            }
            file.write_all(&buf[..n])
                .map_err(|e| FetchError::Io(e.to_string()))?;
        }
        file.sync_all().map_err(|e| FetchError::Io(e.to_string()))?;
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// A local HTTP server that answers each request with the next response in the list.
    /// It sends the request head of each request to the channel.
    fn serve(responses: Vec<(u16, Vec<u8>)>) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (status, body) in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                let _ = tx.send(head);
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        (format!("http://{addr}"), rx)
    }

    #[test]
    fn real_client_against_a_local_server() {
        let (base, heads) = serve(vec![
            (200, b"{\"tag_name\":\"v1.0.0\"}".to_vec()),
            (403, b"rate limit".to_vec()),
            (404, Vec::new()),
            (200, vec![7u8; 1000]),
            (200, vec![7u8; 1001]),
        ]);
        let f = UreqFetch::new();
        let text = f
            .get_text(&format!("{base}/a"), "application/json", 1000)
            .expect("200");
        assert!(text.contains("v1.0.0"));
        let head = heads.recv().expect("head").to_lowercase();
        assert!(head.contains("user-agent: rasidu-pos-updater"), "{head}");
        assert!(!head.contains("authorization"));
        assert_eq!(
            f.get_text(&format!("{base}/b"), "x", 1000),
            Err(FetchError::RateLimited)
        );
        assert_eq!(
            f.get_text(&format!("{base}/c"), "x", 1000),
            Err(FetchError::NotFound)
        );
        let dir = tempfile::tempdir().expect("dir");
        let dest = dir.path().join("f.part");
        assert_eq!(f.download(&format!("{base}/d"), &dest, 1000), Ok(1000));
        assert_eq!(std::fs::read(&dest).expect("read").len(), 1000);
        assert_eq!(
            f.download(&format!("{base}/e"), &dest, 1000),
            Err(FetchError::TooLarge)
        );
    }

    #[test]
    fn closed_port_is_offline() {
        // Bind and drop a listener to get a port with no server.
        let port = TcpListener::bind("127.0.0.1:0")
            .expect("bind")
            .local_addr()
            .expect("addr")
            .port();
        let r = UreqFetch::new().get_text(&format!("http://127.0.0.1:{port}/x"), "x", 10);
        assert!(matches!(r, Err(FetchError::Offline(_))), "{r:?}");
    }
}
