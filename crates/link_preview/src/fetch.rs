use std::{
    collections::HashMap,
    io::Read,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::{Arc, Mutex},
    time::Duration,
};

use image::RgbaImage;
use ureq::{
    Agent, Body, ResponseExt,
    config::Config,
    http::{Response, Uri},
    unversioned::{
        resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
};
use url::{Host, Url};

use crate::{
    LinkPreview, html,
    icon::{self, LinkIcon},
};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REDIRECTS: u32 = 5;
const MAX_URL: usize = 256;
const MAX_PAGE: usize = 512 * 1024;
const MAX_ICON: usize = 512 * 1024;
// Of those a page names, before `/favicon.ico`.
const MAX_ICONS: usize = 2;
const USER_AGENT: &str = "Mozilla/5.0 (compatible; LinkPreview/1.0)";
const LOCAL_NAMES: [&str; 8] = [
    "localhost",
    "local",
    "internal",
    "lan",
    "home",
    "corp",
    "test",
    "arpa",
];

#[derive(Debug, PartialEq)]
pub(crate) enum Target {
    Page(Url),
    // Only its site's icon.
    Icon(Url),
}

// What may be fetched for a link, unasked. An agent can be talked into putting what it knows in
// a link, so a query, the usual place, is never sent, and neither is a long address. A path or a
// host can still hold a little.
pub(crate) fn target(url: &str) -> Option<Target> {
    if url.len() > MAX_URL {
        return None;
    }
    let url = web_url(Url::parse(url).ok()?)?;
    match url.host()? {
        Host::Domain(name) if is_public_name(name) => {}
        _ => return None,
    }
    Some(match url.query() {
        None | Some("") => Target::Page(url),
        Some(_) => Target::Icon(url.join("/favicon.ico").ok()?),
    })
}

fn web_url(mut url: Url) -> Option<Url> {
    let web = matches!(url.scheme(), "https" | "http");
    if !web || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn is_public_name(name: &str) -> bool {
    let name = name.trim_end_matches('.');
    (name.rsplit_once('.')).is_some_and(|(_, last)| !LOCAL_NAMES.contains(&last))
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let shared = a == 100 && (64..128).contains(&b);
    let protocol = a == 192 && b == 0 && c == 0;
    let benchmark = a == 198 && (18..20).contains(&b);
    !(a == 0
        || a >= 224
        || shared
        || protocol
        || benchmark
        || ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation())
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let v4 = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        is_public_v4(Ipv4Addr::new(a, b, c, d))
    };
    match ip.segments() {
        // An IPv4 address, mapped or translated.
        [0, 0, 0, 0, 0, 0xffff, high, low]
        | [0x64, 0xff9b, 0, 0, 0, 0, high, low]
        | [0x2002, high, low, ..] => v4(high, low),
        // Teredo and documentation.
        [0x2001, 0 | 0xdb8, ..] => false,
        [first, ..] => first & 0xe000 == 0x2000,
    }
}

// Checks where a name leads as it's connected to, for redirects too, so no link reaches this
// machine or its network.
#[derive(Debug, Default)]
struct PublicResolver(DefaultResolver);

impl Resolver for PublicResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.0.resolve(uri, config, timeout)?;
        let mut public = self.empty();
        for addr in found.iter().filter(|addr| is_public(addr.ip())) {
            public.push(*addr);
        }
        match public.is_empty() {
            true => Err(ureq::Error::HostNotFound),
            false => Ok(public),
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Page {
    pub title: Option<String>,
    pub icon: Option<RgbaImage>,
}

impl Page {
    pub fn preview(self) -> LinkPreview {
        LinkPreview {
            title: self.title.map(Into::into),
            icon: self.icon.map(LinkIcon::new),
        }
    }
}

pub(crate) struct Fetcher {
    agent: Agent,
    // Links often share a site. `None` where there's no icon.
    icons: Mutex<HashMap<Url, Option<RgbaImage>>>,
}

impl Fetcher {
    pub fn new() -> Self {
        Self::with_resolver(PublicResolver::default())
    }

    // ring is deprecated for its lack of post-quantum key exchange; aws-lc-rs needs CMake and
    // NASM to build on Windows. Same trade-off as the account's requests.
    #[allow(deprecated)]
    fn with_resolver(resolver: impl Resolver) -> Self {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(provider)
            .build();
        // No proxy: it would look names up itself, past the resolver's check.
        let config = Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .max_redirects(MAX_REDIRECTS)
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .proxy(None)
            .tls_config(tls)
            .build();
        Self {
            agent: Agent::with_parts(config, DefaultConnector::default(), resolver),
            icons: Mutex::default(),
        }
    }

    pub fn fetch(&self, url: &str) -> Result<Page, ureq::Error> {
        match target(url) {
            Some(Target::Page(url)) => self.page(&url),
            Some(Target::Icon(url)) => Ok(Page {
                title: None,
                icon: self.icon(url),
            }),
            None => Ok(Page::default()),
        }
    }

    fn page(&self, url: &Url) -> Result<Page, ureq::Error> {
        let mut response = (self.agent.get(url.as_str()))
            .header("Accept", "text/html,application/xhtml+xml")
            .call()?;
        let at = Url::parse(&response.get_uri().to_string()).unwrap_or_else(|_| url.clone());
        let html = (response.headers().get("content-type"))
            .and_then(|kind| kind.to_str().ok())
            .is_some_and(|kind| kind.contains("html"));
        let head = match html {
            true => {
                let bytes = read(&mut response, MAX_PAGE, b"</head");
                html::parse(&String::from_utf8_lossy(&bytes))
            }
            false => html::Head::default(),
        };
        // An error page's title says nothing about the link.
        let title = (head.title)
            .filter(|_| response.status().is_success())
            .map(|title| match at.host_str() {
                Some("github.com") => repository(&title).to_owned(),
                _ => title,
            });
        let named = head.icons.iter().take(MAX_ICONS).map(String::as_str);
        let icon = (named.chain(["/favicon.ico"]))
            .filter_map(|href| web_url(at.join(href).ok()?))
            .find_map(|url| self.icon(url));
        Ok(Page { title, icon })
    }

    fn icon(&self, url: Url) -> Option<RgbaImage> {
        let icons = || self.icons.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(icon) = icons().get(&url) {
            return icon.clone();
        }
        let mut response = self.agent.get(url.as_str()).call().ok()?;
        let icon = (response.status().is_success())
            .then(|| read(&mut response, MAX_ICON, b""))
            .and_then(|bytes| icon::decode(&bytes));
        icons().insert(url, icon.clone());
        icon
    }
}

// "GitHub - owner/name: What it's about" is long for the links agents send most.
fn repository(title: &str) -> &str {
    let Some(rest) = title.strip_prefix("GitHub - ") else {
        return title;
    };
    rest.split_once(": ").map_or(rest, |(name, _)| name)
}

// Up to `max` bytes, or until `end` (unless it's empty). What came before an error is kept.
fn read(response: &mut Response<Body>, max: usize, end: &[u8]) -> Vec<u8> {
    let mut reader = response.body_mut().as_reader();
    let mut bytes = Vec::new();
    let mut chunk = [0; 16 * 1024];
    while bytes.len() < max {
        let Ok(read @ 1..) = reader.read(&mut chunk) else {
            break;
        };
        let checked = bytes.len().saturating_sub(end.len());
        bytes.extend_from_slice(&chunk[..read]);
        if !end.is_empty() && bytes[checked..].windows(end.len()).any(|part| part == end) {
            break;
        }
    }
    bytes.truncate(max);
    bytes
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::{SocketAddr, TcpListener},
        thread,
    };

    use super::*;

    // Every name leads to one address, as if it were public.
    #[derive(Debug)]
    struct Everywhere(SocketAddr);

    impl Resolver for Everywhere {
        fn resolve(
            &self,
            _: &Uri,
            _: &Config,
            _: NextTimeout,
        ) -> Result<ResolvedSocketAddrs, ureq::Error> {
            let mut found = self.empty();
            found.push(self.0);
            Ok(found)
        }
    }

    type Requests = Arc<Mutex<Vec<String>>>;

    fn serve() -> (Fetcher, SocketAddr, Requests) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Requests::default();
        let seen = requests.clone();
        thread::spawn(move || {
            let dot = RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]));
            let dot = icon::encode(&dot).unwrap();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let mut header = String::new();
                while reader.read_line(&mut header).unwrap() > 2 {
                    header.clear();
                }
                let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
                let (status, kind, body): (_, _, &[u8]) = match path.as_str() {
                    "/page" => (
                        "200 OK",
                        "text/html; charset=utf-8",
                        b"<title>The page</title><link rel=icon href=/dot.png></head>",
                    ),
                    "/moved" => ("302 Found\r\nLocation: /page", "text/html", b""),
                    "/gone" => ("404 Not Found", "text/html", b"<title>Not found</title>"),
                    "/file.zip" => ("200 OK", "application/zip", b"<title>zip</title>"),
                    "/dot.png" => ("200 OK", "image/png", &dot),
                    _ => ("404 Not Found", "text/plain", b""),
                };
                seen.lock().unwrap().push(path);
                let length = body.len();
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\n\
                     Connection: close\r\n\r\n"
                );
                let _ = stream.write_all(&[head.as_bytes(), body].concat());
            }
        });
        (Fetcher::with_resolver(Everywhere(addr)), addr, requests)
    }

    #[test]
    fn pages_give_their_title_and_icon() {
        let (fetcher, _, requests) = serve();
        let page = fetcher.fetch("http://a.dev/page#part").unwrap();
        assert_eq!(page.title.as_deref(), Some("The page"));
        assert_eq!(page.icon.unwrap().dimensions(), (8, 8));
        let moved = fetcher.fetch("http://a.dev/moved").unwrap();
        assert_eq!(moved.title.as_deref(), Some("The page"));
        assert!(moved.icon.is_some());
        let requests = requests.lock().unwrap();
        assert_eq!(*requests, ["/page", "/dot.png", "/moved", "/page"]);
    }

    #[test]
    fn a_repository_goes_by_its_name() {
        assert_eq!(repository("GitHub - a/b: Does: things"), "a/b");
        assert_eq!(repository("GitHub - a/b"), "a/b");
        let issue = "It breaks: badly · Issue #1 · a/b · GitHub";
        assert_eq!(repository(issue), issue);
    }

    #[test]
    fn errors_and_files_have_no_title() {
        let (fetcher, ..) = serve();
        assert_eq!(fetcher.fetch("http://a.dev/gone").unwrap().title, None);
        assert_eq!(fetcher.fetch("http://a.dev/file.zip").unwrap().title, None);
    }

    #[test]
    #[ignore = "asks real sites"]
    fn real_pages() {
        let fetcher = Fetcher::new();
        for url in [
            "https://github.com/zed-industries/zed",
            "https://docs.rs/pulldown-cmark/latest/pulldown_cmark/",
            "https://developer.mozilla.org/en-US/docs/Web/HTML/Reference/Elements/title",
            "https://www.rust-lang.org",
        ] {
            let page = fetcher.fetch(url).unwrap();
            let icon = page.icon.as_ref().map(RgbaImage::dimensions);
            println!("{url}: {:?}, icon {icon:?}", page.title);
            assert!(page.title.is_some() && icon.is_some(), "{url}");
        }
        let search = fetcher.fetch("https://www.youtube.com/watch?v=x").unwrap();
        assert!(search.title.is_none() && search.icon.is_some());
    }

    #[test]
    fn queries_are_never_sent() {
        let (fetcher, _, requests) = serve();
        let page = fetcher.fetch("http://a.dev/page?key=secret").unwrap();
        assert_eq!(page.title, None);
        assert_eq!(*requests.lock().unwrap(), ["/favicon.ico"]);
    }

    #[test]
    fn local_and_odd_links_are_never_fetched() {
        for url in [
            "http://localhost:3000/a",
            "http://127.0.0.1/",
            "http://[::1]/",
            "http://8.8.8.8/",
            "http://2130706433/",
            "http://printer/",
            "http://nas.local/",
            "http://app.localhost/",
            "https://user:pass@a.dev/",
            "ftp://a.dev/",
            "file:///etc/passwd",
            "mailto:a@a.dev",
            "src/main.rs",
        ] {
            assert_eq!(target(url), None, "{url}");
        }
        assert_eq!(target(&format!("https://a.dev/{}", "a".repeat(300))), None);
        assert!(matches!(target("https://a.dev/b"), Some(Target::Page(_))));
    }

    // However it got there: a name that leads here, a redirect.
    #[test]
    fn the_agent_wont_connect_to_this_machine() {
        let (_, addr, requests) = serve();
        let agent = Fetcher::new().agent;
        let port = addr.port();
        for host in ["127.0.0.1", "localhost"] {
            let url = format!("http://{host}:{port}/page");
            let error = agent.get(url).call().unwrap_err();
            assert!(matches!(error, ureq::Error::HostNotFound), "{error}");
        }
        assert!(requests.lock().unwrap().is_empty());
    }

    #[test]
    fn only_public_addresses() {
        for ip in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "2002:7f00:1::",
            "fc00::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "1.1.1.1",
            "140.82.121.4",
            "2606:4700:4700::1111",
            "64:ff9b::101:101",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }
}
