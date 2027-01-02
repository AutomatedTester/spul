//! Watching a test: a browser with a window (`--headed`), and a pause after
//! each step so that a person can follow (`--slow`).

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use clap::Args;
use serde_json::Value;
use spul_browser::browser::HEADED;
use spul_daemon::Dispatch;
use spul_protocol::protocol::{Error, Method};

use crate::system;

#[derive(Args, Clone, Copy, Default)]
pub(crate) struct Window {
    /// Show the browser, so that you can watch the test.
    #[arg(long)]
    pub(crate) headed: bool,
    /// Wait this many milliseconds after each step, so that you can follow
    /// it. An app on a virtual clock does not see the wait.
    #[arg(long, value_name = "MS", requires = "headed")]
    pub(crate) slow: Option<u64>,
}

impl Window {
    /// Whether the browser can have the window asked for, or why not.
    pub(crate) fn can_open(self) -> Result<(), String> {
        if self.headed && !system::has_screen() {
            return Err(
                "--headed needs a screen, and there is no screen here: neither DISPLAY \
                        nor WAYLAND_DISPLAY is set. Leave --headed out, or give it a screen \
                        that nobody sees by putting xvfb-run -a before the command"
                    .into(),
            );
        }
        Ok(())
    }

    /// Tells the browsers this process starts, and the daemons of the
    /// commands it runs. Call it before the daemon serves, so none is being
    /// started meanwhile.
    pub(crate) fn pass_on(self) {
        if self.headed {
            std::env::set_var(HEADED, "1");
        }
    }

    /// `dispatch`, with the pause after each step that was asked for.
    pub(crate) fn over(self, dispatch: Arc<dyn Dispatch>) -> Arc<dyn Dispatch> {
        match self.slow {
            Some(ms) => Arc::new(Slow(dispatch, Duration::from_millis(ms))),
            None => dispatch,
        }
    }
}

/// Whether a daemon started here shows its browsers: asked for by this
/// command, or by the one that started it.
pub(crate) fn shown() -> bool {
    std::env::var_os(HEADED).is_some_and(|v| v == "1")
}

struct Slow(Arc<dyn Dispatch>, Duration);

#[async_trait]
impl Dispatch for Slow {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        let reply = self.0.call(method, params).await;
        // After it, not before: the last step of a test is then seen too,
        // and so is one that failed.
        if changes_the_page(method) {
            tokio::time::sleep(self.1).await;
        }
        reply
    }
}

/// Whether a call does something that a person can see.
fn changes_the_page(method: Method) -> bool {
    matches!(
        method,
        Method::AppOpen | Method::ActPerform | Method::ComponentMount | Method::ClockAdvance
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Answers;

    #[async_trait]
    impl Dispatch for Answers {
        async fn call(&self, _: Method, params: Value) -> Result<Value, Error> {
            Ok(params)
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_step_is_followed_by_the_pause_and_a_look_is_not() {
        let window = |slow| Window { headed: true, slow };
        let took = |slow, method| async move {
            let start = tokio::time::Instant::now();
            let daemon = window(slow).over(Arc::new(Answers));
            assert_eq!(daemon.call(method, 7.into()).await.unwrap(), 7);
            start.elapsed().as_millis()
        };
        assert_eq!(took(Some(250), Method::ActPerform).await, 250);
        assert_eq!(took(Some(250), Method::AppOpen).await, 250);
        assert_eq!(took(Some(250), Method::AssertState).await, 0);
        assert_eq!(took(None, Method::ActPerform).await, 0);
    }
}
