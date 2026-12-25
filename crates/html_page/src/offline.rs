// Inline code and data only: an agent without network access must not get it through a page.
pub const POLICY: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' blob:; \
    style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; \
    worker-src blob:; base-uri 'none'; form-action 'none'";

// WebRTC reaches the network past the policy.
pub const NO_RTC: &str = "for (const name of ['RTCPeerConnection', 'webkitRTCPeerConnection']) \
    Object.defineProperty(globalThis, name, { value: undefined });";

// What the frame below takes away, which works in the app: links that open in the browser, and
// storage until the page is closed.
const IN_FRAME: &str = "addEventListener('click', event => { \
        const link = event.target.closest?.('a[href]'); \
        if (link && /^https?:$/.test(link.protocol)) link.target = '_blank'; \
    }, true); \
    for (const name of ['localStorage', 'sessionStorage']) { \
        const all = new Map(); \
        Object.defineProperty(globalThis, name, { value: { \
            getItem: key => all.get(String(key)) ?? null, \
            setItem: (key, value) => void all.set(String(key), String(value)), \
            removeItem: key => void all.delete(String(key)), \
            clear: () => all.clear(), \
            key: at => [...all.keys()][at] ?? null, \
            get length() { return all.size; }, \
        } }); \
    }";

/// The page as a file that's as offline in a browser as it is in the app. The policy alone lets a
/// script leave for another address with what's in the page; in a frame it's held to that too.
pub fn standalone(title: &str, html: &str) -> String {
    let page = escape(&format!("<script>{NO_RTC}{IN_FRAME}</script>{html}"));
    let title = escape(title);
    format!(
        "<!doctype html><meta charset=\"utf-8\">\
        <meta http-equiv=\"Content-Security-Policy\" content=\"{POLICY}\">\
        <title>{title}</title>\
        <style>:root {{ color-scheme: light dark }} html, body {{ height: 100%; margin: 0 }} \
        iframe {{ display: block; width: 100%; height: 100%; border: 0 }}</style>\
        <iframe sandbox=\"allow-scripts allow-forms allow-modals allow-popups \
        allow-popups-to-escape-sandbox\" srcdoc=\"{page}\"></iframe>"
    )
}

fn escape(text: &str) -> String {
    (text.replace('&', "&amp;").replace('"', "&quot;")).replace('<', "&lt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_cannot_get_out_of_its_frame() {
        let file = standalone("A & <b>", "<p title=\"x\">&amp;</p>\"></iframe><script>");
        assert!(file.contains("<title>A &amp; &lt;b></title>"));
        assert!(file.contains("&lt;p title=&quot;x&quot;>&amp;amp;&lt;/p>&quot;>&lt;/iframe>"));
        assert_eq!(file.matches("</iframe>").count(), 1);
        assert!(!file.contains("<script"));
    }
}
