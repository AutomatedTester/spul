//! A run without the secrets the world names (spec/world.md, "Redaction"), and
//! with the names of its services in place of their addresses.

use serde_json::Value;
use spul_protocol::{
    timeline::{Origin, RunOutcome, Stream},
    tool::ToolResult,
};
use spul_timeline::{Hash, TimelineWriter};
use spul_world::redact::Redactor;

/// A run whose events have no secret in their URLs, and which has no address
/// that its session chose. The bodies of requests reach it redacted: only who
/// stores one knows what it is.
pub(crate) struct Redacted<W> {
    inner: W,
    redactor: Redactor,
}

impl<W> Redacted<W> {
    pub(crate) fn new(inner: W, redactor: Redactor) -> Self {
        Redacted { inner, redactor }
    }
}

impl<W: TimelineWriter> TimelineWriter for Redacted<W> {
    fn run(&self) -> &str {
        self.inner.run()
    }
    fn append_from(
        &self,
        stream: Stream,
        cause: Option<&str>,
        origin: Option<&Origin>,
        mut body: Value,
    ) -> ToolResult<u64> {
        self.redactor.urls_in(&mut body);
        // What a WebDriver client sent, and was answered.
        if stream == Stream::Action && matches!(body["source"].as_str(), Some("bidi" | "webdriver"))
        {
            self.redactor.messages(&mut body);
        }
        self.inner.append_from(stream, cause, origin, body)
    }
    fn put_blob(&self, bytes: &[u8]) -> ToolResult<Hash> {
        self.inner
            .put_blob(&self.redactor.addresses().named_body(bytes))
    }
    fn declare_nondeterminism(&self, what: &str) -> ToolResult<()> {
        self.inner.declare_nondeterminism(&self.redactor.urls(what))
    }
    fn finish(&self, outcome: RunOutcome) -> ToolResult<()> {
        self.inner.finish(outcome)
    }
}
