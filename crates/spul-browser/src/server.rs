//! WebDriver servers: the drivers that Spul starts, and a Selenium Grid.

use std::str::FromStr;

use base64::Engine as _;
use hyper::{
    header::{HeaderValue, AUTHORIZATION},
    http::request::Builder,
    Method, Request, Uri,
};
use spul_protocol::tool::ToolResult;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::browser::{internal, LaunchOptions};

/// Where the browsers of an endpoint's sessions are.
#[derive(Debug, Clone)]
pub enum Browsers {
    /// On this machine: Spul starts them.
    Here(LaunchOptions),
    /// On a Selenium Grid, which starts the one each client asks for.
    On(Grid),
}

impl From<LaunchOptions> for Browsers {
    fn from(options: LaunchOptions) -> Self {
        Self::Here(options)
    }
}

impl From<Grid> for Browsers {
    fn from(grid: Grid) -> Self {
        Self::On(grid)
    }
}

/// A Selenium Grid, by its address: `http://[user:password@]host[:port][/path]`.
#[derive(Clone)]
pub struct Grid(Server);

impl Grid {
    pub(crate) fn server(&self) -> Server {
        self.0.clone()
    }
}

/// Without the login.
impl std::fmt::Debug for Grid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Grid({}{})", self.0.authority, self.0.base)
    }
}

impl FromStr for Grid {
    type Err = String;

    /// The error does not repeat the address, as it may hold a password.
    fn from_str(address: &str) -> Result<Self, String> {
        let form = "a Grid's address has to be like http://grid.example:4444";
        // Such a login ends the host too early: a part of it would be taken
        // for the host, and be shown as that.
        let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
        let (_, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        if path.contains(['?', '#', '@']) {
            return Err(format!(
                "{form}, with nothing after the path. In a login, write / as %2F, ? as %3F, \
                 # as %23 and @ as %40"
            ));
        }
        let uri: Uri = address.parse().map_err(|_| form.to_owned())?;
        match uri.scheme_str() {
            Some("http") => {}
            Some("https") => return Err("Spul reaches a Grid over http only, not https".into()),
            _ => return Err(form.into()),
        }
        let authority = uri.authority().ok_or(form)?.as_str();
        let (login, authority) = match authority.rsplit_once('@') {
            Some((login, authority)) => (Some(login), authority),
            None => (None, authority),
        };
        let login = login.map(|login| {
            let has_password = login.contains(':');
            // As a browser sends it: with the escapes of the address undone.
            let mut login = percent_encoding::percent_decode_str(login).collect::<Vec<u8>>();
            if !has_password {
                login.push(b':');
            }
            let login = base64::engine::general_purpose::STANDARD.encode(login);
            let mut login = HeaderValue::from_str(&format!("Basic {login}")).expect("is ASCII");
            login.set_sensitive(true);
            login
        });
        Ok(Self(Server {
            authority: authority.to_owned(),
            base: uri.path().trim_end_matches('/').to_owned(),
            login,
        }))
    }
}

/// A WebDriver server and how to be let in.
#[derive(Clone)]
pub(crate) struct Server {
    /// Its host and port.
    pub(crate) authority: String,
    /// What comes before each path, such as `/wd/hub`.
    base: String,
    login: Option<HeaderValue>,
}

impl Server {
    /// A driver on this machine.
    pub(crate) fn driver(port: u16) -> Self {
        Self {
            authority: format!("127.0.0.1:{port}"),
            base: String::new(),
            login: None,
        }
    }

    /// A request for `path`, with its query.
    pub(crate) fn request(&self, method: Method, path: &str) -> Builder {
        let request = Request::builder()
            .method(method)
            .uri(format!("http://{}{}{path}", self.authority, self.base));
        match &self.login {
            Some(login) => request.header(AUTHORIZATION, login),
            None => request,
        }
    }
}

/// Opens the WebSocket at `url` that a driver gave.
pub(crate) fn socket(url: &str) -> ToolResult<Request<()>> {
    url.into_client_request().map_err(internal)
}

impl Grid {
    /// Opens the WebSocket at `url` that the Grid gave for a session. A Grid
    /// often knows itself by another address than the one it is reached at, as
    /// in a container, so only the path of `url` counts.
    pub(crate) fn socket(&self, url: &str) -> ToolResult<Request<()>> {
        let said: Uri = url.parse().map_err(internal)?;
        let Server {
            authority,
            base,
            login,
        } = &self.0;
        let path = said.path();
        // The old address of a Grid's sessions, at which it has no WebSockets.
        let base = base.strip_suffix("/wd/hub").unwrap_or(base);
        let base = if path.starts_with(&format!("{base}/")) {
            ""
        } else {
            base
        };
        let mut request = socket(&format!("ws://{authority}{base}{path}"))?;
        if let Some(login) = login {
            request.headers_mut().insert(AUTHORIZATION, login.clone());
        }
        Ok(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grid_is_asked_at_its_address_and_told_the_login() {
        let grid: Grid = "http://ada:p%40ss@grid:4444/wd/hub/".parse().unwrap();
        let request = grid.server().request(Method::POST, "/session");
        let request = request.body(()).unwrap();
        assert_eq!(request.uri(), "http://grid:4444/wd/hub/session");
        // ada:p@ss
        assert_eq!(request.headers()[AUTHORIZATION], "Basic YWRhOnBAc3M=");
        assert_eq!(format!("{grid:?}"), "Grid(grid:4444/wd/hub)");
    }

    #[test]
    fn a_socket_is_opened_where_the_grid_is_reached() {
        let at = |grid: &str, said: &str| {
            let grid: Grid = grid.parse().unwrap();
            grid.socket(said).unwrap()
        };
        let inside = "ws://172.17.0.2:4444/session/1/se/bidi";
        let request = at("http://ada:secret@grid", inside);
        assert_eq!(request.uri(), "ws://grid/session/1/se/bidi");
        assert_eq!(request.headers()["host"], "grid");
        assert_eq!(request.headers()[AUTHORIZATION], "Basic YWRhOnNlY3JldA==");
        let request = at("http://grid/hub", inside);
        assert_eq!(request.uri(), "ws://grid/hub/session/1/se/bidi");
        let request = at("http://grid/hub", "ws://grid/hub/session/1/se/bidi");
        assert_eq!(request.uri(), "ws://grid/hub/session/1/se/bidi");
        for old in ["http://grid/wd/hub", "http://grid/wd/hub/"] {
            let request = at(old, inside);
            assert_eq!(request.uri(), "ws://grid/session/1/se/bidi");
        }
        let request = at("http://grid/hub/wd/hub", inside);
        assert_eq!(request.uri(), "ws://grid/hub/session/1/se/bidi");
    }

    #[test]
    fn a_login_without_a_password_has_an_empty_one() {
        let grid: Grid = "http://token@grid:4444".parse().unwrap();
        let request = grid.server().request(Method::GET, "/status");
        let request = request.body(()).unwrap();
        // token:
        assert_eq!(request.headers()[AUTHORIZATION], "Basic dG9rZW46");
    }

    #[test]
    fn an_address_that_is_none_is_refused_without_repeating_it() {
        for address in [
            "grid:4444",
            "https://ada:secret@grid",
            "http://",
            "",
            "ada:secret@grid",
            "http://ada:sec/ret@grid",
            "http://ada:sec#ret@grid",
            "http://ada:sec?ret@grid",
            "http://grid/?token=secret",
        ] {
            let why = address.parse::<Grid>().unwrap_err();
            assert!(why.contains("http") && !why.contains("sec"), "{why}");
        }
    }
}
