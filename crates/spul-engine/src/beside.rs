//! A daemon that serves a copy of the repository, for the promoted tests
//! that run in it: one that serves the repository would show them the code
//! as it is, not as it was made wrong in the copy.

use std::{sync::Arc, time::Duration};

use spul_browser::browser::LaunchOptions;
use spul_build::driver::Driver;
use spul_daemon::Daemon;
use spul_gaps::{copy::Copy, Opened};
use spul_protocol::{
    protocol::Capability,
    tool::{ToolError, ToolResult},
};
use tokio::{net::TcpListener, runtime::Runtime};

use crate::{NativeApps, Wired};

/// How long ending the sessions a test left may take.
const CLEAR_CEILING: Duration = Duration::from_secs(10);

/// What the daemon that serves a copy takes from the engine it is made by.
pub(crate) struct Beside<'a> {
    pub browser: Option<LaunchOptions>,
    pub native: Option<Arc<dyn NativeApps>>,
    /// The most a session on it may be granted.
    pub ceiling: &'a [Capability],
}

impl Beside<'_> {
    /// A driver for `copy`, and the daemon its promoted tests run on.
    pub(crate) fn open(&self, driver: &Driver, copy: &Copy) -> Opened {
        let serving = self
            .serve(driver, copy)
            .map_err(|e| eprintln!("spul: no daemon for the copy of the repository: {e}"))
            .ok();
        let url = serving.as_ref().map(|s| s.url.as_str());
        Opened {
            driver: driver.for_copy(copy.root(), copy.places(), url),
            beside: serving.map(|s| Box::new(s) as _),
        }
    }

    fn serve(&self, driver: &Driver, copy: &Copy) -> ToolResult<Serving> {
        let root = copy.root();
        let driver = driver.for_daemon_of_copy(root, copy.places());
        let mut engine = Wired::new(driver, root.join("target/spul/timelines"))?
            .with_browser(self.browser.clone())
            .keeping_browsers_warm();
        if let Some(apps) = &self.native {
            engine = engine.with_native_apps(apps.clone());
        }
        let daemon = Arc::new(Daemon::new(engine).with_ceiling(self.ceiling.to_vec()));
        let failed = |e: std::io::Error| ToolError::Internal(format!("cannot start one: {e}"));
        // Its own: the caller blocks a thread of the one it is on.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(failed)?;
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .map_err(failed)?;
        let url = format!("ws://{}", listener.local_addr().map_err(failed)?);
        runtime.spawn(spul_daemon::serve(
            listener,
            crate::timed::timed(daemon.clone()),
        ));
        Ok(Serving {
            url,
            daemon,
            runtime,
        })
    }
}

/// A daemon that runs until this is dropped, off the async threads.
struct Serving {
    url: String,
    daemon: Arc<Daemon>,
    runtime: Runtime,
}

impl spul_gaps::Beside for Serving {
    fn clear(&self) {
        self.runtime.block_on(async {
            let _ = tokio::time::timeout(CLEAR_CEILING, self.daemon.end_sessions()).await;
        });
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.runtime.block_on(self.daemon.shutdown());
    }
}
