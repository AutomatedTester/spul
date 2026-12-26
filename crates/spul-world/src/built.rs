//! The files of a fixture that serves the directory a bundler wrote
//! (`spec/world.md`, "Serving a built app").

use std::path::{Component, Path};

use percent_encoding::percent_decode_str;
use spul_protocol::world::FixtureResponse;

use crate::glob;

/// The directory is not there.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Missing;

/// The file, relative to `root`, with which a `response` that serves `dir`
/// answers a request, or `None` when it does not fit the request.
/// `loads_page` says whether the request is a navigation, of the tab or of a
/// frame.
pub(crate) fn file(
    root: &Path,
    dir: &str,
    response: &FixtureResponse,
    (method, url): (&str, &str),
    loads_page: bool,
) -> Result<Option<String>, Missing> {
    let reads = ["GET", "HEAD"]
        .iter()
        .any(|m| m.eq_ignore_ascii_case(method));
    let Some(path) = path_of(url).filter(|_| reads) else {
        return Ok(None);
    };
    let base = response.base.as_deref().unwrap_or("/");
    let Some(below) = path.strip_prefix(base) else {
        return Ok(None);
    };
    let at = root.join(dir);
    if !at.is_dir() {
        return Err(Missing);
    }
    let file = named(&at, below).or_else(|| {
        let mut except = response.except.iter().flatten();
        let page = loads_page && !except.any(|e| glob::matches(e, &path));
        response.fallback.clone().filter(|_| page)
    });
    Ok(file.map(|file| format!("{}/{file}", dir.trim_end_matches('/'))))
}

/// The file in `dir` that `below`, a decoded path under the base, names:
/// itself, or the `index.html` of the directory it is.
fn named(dir: &Path, below: &str) -> Option<String> {
    let inner = below.strip_suffix('/').unwrap_or(below);
    let mut at = dir.to_path_buf();
    for part in inner.split('/').filter(|_| !below.is_empty()) {
        // One plain name, on this system too: no `..`, no drive and no other
        // separator, so the path stays in the directory.
        let mut parts = Path::new(part).components();
        match (parts.next(), parts.next()) {
            (Some(Component::Normal(name)), None) if name == part => at.push(name),
            _ => return None,
        }
    }
    if at.is_dir() {
        let index = at.join("index.html").is_file();
        let slash = if inner.is_empty() { "" } else { "/" };
        return index.then(|| format!("{inner}{slash}index.html"));
    }
    (at.is_file() && inner == below).then(|| below.to_owned())
}

/// The path of a URL with its escapes decoded, without its query and
/// fragment. `None` when it decodes to what no file is called.
fn path_of(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let rest = rest.split(['?', '#']).next()?;
    let path = rest.find('/').map_or("/", |at| &rest[at..]);
    let path = percent_decode_str(path).decode_utf8().ok()?;
    (!path.contains('\0')).then(|| path.into_owned())
}

/// What a static host says a file is, by its extension.
pub(crate) fn content_type(file: &str) -> &'static str {
    let extension = file.rsplit_once('.').map_or("", |(_, e)| e);
    match extension.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "xml" => "application/xml",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "vtt" => "text/vtt; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for file in ["index.html", "a b.js", "docs/index.html", "assets/x.js"] {
            let at = root.path().join("dist").join(file);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, "x").unwrap();
        }
        std::fs::write(root.path().join("secret"), "x").unwrap();
        root
    }

    fn answer(response: &str, url: &str, loads_page: bool) -> Option<String> {
        let site = site();
        let response: FixtureResponse = serde_json::from_str(response).unwrap();
        let dir = response.dir.clone().unwrap();
        file(site.path(), &dir, &response, ("GET", url), loads_page).unwrap()
    }

    #[test]
    fn a_path_names_a_file_or_a_directory_s_page() {
        let plain = r#"{"dir": "dist/"}"#;
        for (path, file) in [
            ("", Some("index.html")),
            ("/", Some("index.html")),
            ("/?q=/x.js#top", Some("index.html")),
            ("/a%20b.js?v=1", Some("a b.js")),
            ("/docs", Some("docs/index.html")),
            ("/docs/", Some("docs/index.html")),
            ("/assets/x.js", Some("assets/x.js")),
            ("/assets/x.js/", None),
            ("/assets/", None),
            ("/assets//x.js", None),
            ("//index.html", None),
            ("/./index.html", None),
            ("/../secret", None),
            ("/%2e%2e%2fsecret", None),
            ("/docs/..%5c..%5csecret", None),
            ("/index.html%00", None),
            ("/%ff", None),
        ] {
            let got = answer(plain, &format!("http://shop.test{path}"), true);
            assert_eq!(got, file.map(|f| format!("dist/{f}")), "{path}");
        }
    }

    #[test]
    fn the_fallback_is_for_page_loads_under_the_base_that_nothing_excepts() {
        let shop = r#"{"dir": "dist", "base": "/shop/", "fallback": "index.html",
                       "except": ["/shop/api/*", "*.pdf"]}"#;
        let page = Some("dist/index.html".to_owned());
        for (path, page_load, asset) in [
            ("/shop/", page.clone(), page.clone()),
            ("/shop/basket", page.clone(), None),
            ("/shop/assets/", page.clone(), None),
            ("/shop/assets/gone.js", page.clone(), None),
            ("/shop/api/orders", None, None),
            ("/shop/%61pi/orders", None, None),
            ("/shop/invoice.pdf", None, None),
            ("/shop", None, None),
            ("/shopping", None, None),
            ("/", None, None),
        ] {
            let url = format!("https://shop.test{path}");
            assert_eq!(answer(shop, &url, true), page_load, "{path}");
            assert_eq!(answer(shop, &url, false), asset, "{path}");
        }
    }
}
