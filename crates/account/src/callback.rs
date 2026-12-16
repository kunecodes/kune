use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use crate::AccountError;

fn done_page() -> String {
    include_str!("callback.html").replace(
        "<!-- logo -->",
        include_str!("../../../assets/logo/logo.svg"),
    )
}

pub(crate) struct Callback {
    listener: TcpListener,
    port: u16,
}

impl Callback {
    pub fn bind() -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        Ok(Self { listener, port })
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}/callback", self.port)
    }

    pub fn wait(
        self,
        expected_state: &str,
        cancelled: &AtomicBool,
        deadline: Instant,
    ) -> Result<String, AccountError> {
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Err(AccountError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(AccountError::TimedOut);
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(result) = handle(stream, expected_state) {
                        return result;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(100));
                }
                Err(error) => return Err(AccountError::Callback(error.to_string())),
            }
        }
    }
}

// `None` for requests that aren't the callback (favicon, a stray tab), so waiting goes on.
fn handle(mut stream: TcpStream, expected_state: &str) -> Option<Result<String, AccountError>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let target = read_request_target(&mut stream)?;
    let Some(query) = target.strip_prefix("/callback?") else {
        respond(&mut stream, "404 Not Found", "Not found");
        return None;
    };
    let param = |name: &str| {
        query.split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key == name).then(|| percent_decode(value))
        })
    };
    let result = match (param("code"), param("state"), param("error")) {
        (_, _, Some(error)) => Err(AccountError::Callback(error)),
        (Some(code), Some(state), None) if state == expected_state => Ok(code),
        (Some(_), Some(_), None) => {
            respond(
                &mut stream,
                "400 Bad Request",
                "This sign-in doesn't match the one Kune started.",
            );
            return None;
        }
        _ => Err(AccountError::Callback("the callback had no code".into())),
    };
    match &result {
        Ok(_) => respond(&mut stream, "200 OK", &done_page()),
        Err(error) => respond(&mut stream, "400 Bad Request", &error.to_string()),
    }
    Some(result)
}

fn read_request_target(stream: &mut TcpStream) -> Option<String> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !buffer.windows(4).any(|window| window == b"\r\n\r\n") && buffer.len() < 16 * 1024 {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let text = String::from_utf8_lossy(&buffer);
    let mut parts = text.lines().next()?.split(' ');
    match (parts.next(), parts.next()) {
        (Some("GET"), Some(target)) => Some(target.to_owned()),
        _ => None,
    }
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    _ = stream.write_all(response.as_bytes());
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = bytes
            .get(i + 1..i + 3)
            .filter(|_| bytes[i] == b'%')
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match (escaped, bytes[i]) {
            (Some(byte), _) => {
                out.push(byte);
                i += 3;
                continue;
            }
            (None, b'+') => out.push(b' '),
            (None, byte) => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn get(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(stream, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    fn wait_in_background(
        callback: Callback,
        state: &str,
    ) -> thread::JoinHandle<Result<String, AccountError>> {
        let state = state.to_owned();
        thread::spawn(move || {
            callback.wait(
                &state,
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(5),
            )
        })
    }

    #[test]
    fn returns_code_and_ignores_other_requests() {
        let callback = Callback::bind().unwrap();
        let port = callback.port;
        assert_eq!(
            callback.redirect_uri(),
            format!("http://127.0.0.1:{port}/callback")
        );
        let waiting = wait_in_background(callback, "s1");
        assert!(get(port, "/favicon.ico").starts_with("HTTP/1.1 404"));
        assert!(get(port, "/callback?code=abc&state=wrong").starts_with("HTTP/1.1 400"));
        let response = get(port, "/callback?code=a%2Db_c&state=s1");
        assert!(response.starts_with("HTTP/1.1 200"));
        assert!(response.contains("<h1>Return to Kune</h1>"));
        assert!(response.contains("<svg"));
        assert_eq!(waiting.join().unwrap().unwrap(), "a-b_c");
    }

    #[test]
    fn reports_errors_from_the_browser() {
        let callback = Callback::bind().unwrap();
        let port = callback.port;
        let waiting = wait_in_background(callback, "s");
        get(port, "/callback?error=access_denied");
        assert!(matches!(
            waiting.join().unwrap(),
            Err(AccountError::Callback(_))
        ));
    }

    #[test]
    fn stops_when_cancelled() {
        let callback = Callback::bind().unwrap();
        let cancelled = Arc::new(AtomicBool::new(true));
        let result = callback.wait("s", &cancelled, Instant::now() + Duration::from_secs(5));
        assert!(matches!(result, Err(AccountError::Cancelled)));
    }

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(percent_decode("a%20b+c%2"), "a b c%2");
        assert_eq!(percent_decode("%zz"), "%zz");
    }
}
