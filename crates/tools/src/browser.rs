//! Browser.
use crate::{Args, files::shell_open, ui::automation};
use anyhow::{Context, Result, bail};
use common::{cut, win};
use regex::Regex;
use std::time::Duration;
use url::Url;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::core::Interface;

const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36";

fn web_url(given: &str) -> Result<String> {
    let has_scheme = Regex::new(r"(?i)^[a-z][a-z0-9+.-]*:")?.is_match(given);
    let url = Url::parse(&if has_scheme { given.to_string() } else { format!("https://{given}") })
        .with_context(|| format!("'{given}' is not a web address."))?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("Only web addresses can be opened.");
    }
    Ok(url.into())
}
fn with_query(address: &str, key: &str, words: &str) -> Result<String> {
    Ok(Url::parse_with_params(address, [(key, words)])?.into())
}
fn page(url: &str) -> Result<String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent(AGENT)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier) // the certificates Windows trusts
                .build(),
        )
        .build()
        .new_agent();
    let mut reply = agent.get(url).header("Accept-Language", "en").call().context("The page did not load")?;
    let kind = reply.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    let bytes = reply.body_mut().with_config().limit(50 << 20).read_to_vec()?;
    let old = kind.split("charset=").nth(1).is_some_and(|c| c.contains("8859-1") || c.contains("1252"));
    Ok(if old { bytes.iter().map(|&b| b as char).collect() } else { String::from_utf8_lossy(&bytes).into() })
}

/// The main text of a page, without menus, scripts and markup.
fn readable(html: &str) -> Result<String> {
    let mut h = html.to_string();
    for tag in ["script", "style", "noscript", "svg", "nav", "footer", "header", "form", "aside"] {
        h = Regex::new(&format!(r"(?is)<{tag}\b.*?</{tag}>"))?.replace_all(&h, " ").into_owned();
    }
    for tag in ["article", "main"] {
        if let Some(m) = Regex::new(&format!(r"(?is)<{tag}\b.*?</{tag}>"))?.find(&h) {
            h = m.as_str().to_string();
            break;
        }
    }
    let h = Regex::new(r"(?i)<(/p|/h\d|br|/li|/div|/tr)[^>]*>")?.replace_all(&h, "\n").into_owned();
    let h = Regex::new("<[^>]+>")?.replace_all(&h, "").into_owned();
    let t = html_escape::decode_html_entities(&h).into_owned();
    let t = Regex::new(r"[ \t]+")?.replace_all(&t, " ").into_owned();
    Ok(Regex::new(r"(\s*\n\s*)+")?.replace_all(&t, "\n").trim().to_string())
}

/// The first video in a page of YouTube results: (id, title).
fn first_video(html: &str) -> Result<(String, String)> {
    let video = Regex::new(
        r#"(?s)"videoRenderer":\{"videoId":"([\w-]{11})".*?"title":\{"runs":\[\{"text":("(?:[^"\\]|\\.)*")"#,
    )?;
    let m = video.captures(html).context("No video found. Use: youtube <words>.")?;
    Ok((m[1].to_string(), serde_json::from_str(&m[2])?))
}

/// Title and address of the tab in the front-most browser window.
fn current() -> Result<()> {
    win::dpi_aware();
    let browsers = ["chrome", "msedge", "brave", "firefox", "opera", "vivaldi"];
    let w = win::list()
        .into_iter()
        .find(|w| !w.minimized && browsers.contains(&w.process().to_lowercase().as_str()))
        .context("No browser window is open.")?;
    let address = || -> Result<String> {
        unsafe {
            let a = automation()?;
            let edit = a.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_EditControlTypeId.0))?;
            let bar = a.ElementFromHandle(w.hwnd())?.FindFirst(TreeScope_Descendants, &edit)?;
            let value: IUIAutomationValuePattern = bar.GetCurrentPattern(UIA_ValuePatternId)?.cast()?;
            Ok(value.CurrentValue()?.to_string())
        }
    };
    println!("Title: {}", w.title);
    println!("Address: {}", address().unwrap_or_else(|_| "not available".into()));
    Ok(())
}

pub fn run(a: &Args) -> Result<()> {
    let words = a.at(1);
    match a.action() {
        "open" => {
            let u = web_url(words)?;
            shell_open(&u, "")?;
            println!("Opened {u}");
        }
        "google" => {
            shell_open(&with_query("https://www.google.com/search", "q", words)?, "")?;
            println!("Searching Google for {words}.");
        }
        "youtube" => {
            shell_open(&with_query("https://www.youtube.com/results", "search_query", words)?, "")?;
            println!("Showing YouTube results for {words}.");
        }
        // find = same lookup without opening it
        action @ ("play" | "find") => {
            let (id, title) = first_video(&page(&with_query("https://www.youtube.com/results", "search_query", words)?)?)?;
            let u = format!("https://www.youtube.com/watch?v={id}");
            if action == "play" {
                shell_open(&u, "")?;
            }
            println!("{}: {title} ({u})", if action == "play" { "Playing on YouTube" } else { "Top result" });
        }
        "current" => current()?,
        "text" => {
            let t = readable(&page(&web_url(words)?)?)?;
            println!("{}{}", cut(&t, 40000), if t.chars().count() > 40000 { "\n[cut]" } else { "" });
        }
        _ => println!("usage: open <url> | google <words> | youtube <words> | play <words> | current | text <url>"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addresses() {
        assert_eq!(web_url("example.com/a b").unwrap(), "https://example.com/a%20b");
        for bad in ["file:///C:/x", "javascript:alert(1)", "ms-settings:bluetooth"] {
            assert!(web_url(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn page_text() {
        let html = "<html><nav>Menu</nav><script>x<y</script><main><h1>Tea &amp; cake</h1><p>One  <b>two</b></p>\n\n<p>Three</p></main></html>";
        assert_eq!(readable(html).unwrap(), "Tea & cake\nOne two\nThree");
    }
    #[test]
    fn video() {
        let html = r#"{"videoRenderer":{"videoId":"abcdefghi_1","x":1,"title":{"runs":[{"text":"A \"b\" \u0026 c"}]"#;
        assert_eq!(first_video(html).unwrap(), ("abcdefghi_1".into(), "A \"b\" & c".into()));
    }
}
