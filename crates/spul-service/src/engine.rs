//! What Spul asks of a database engine whose databases it builds once and
//! copies for each slice ([`crate::Databases`]). An engine may be a server
//! with a port, or only files: nothing here knows of ports or processes.

use std::any::Any;
use std::collections::BTreeSet;
use std::fmt::Debug;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use spul_protocol::services::DatabaseEngine;
use spul_protocol::tool::{ToolError, ToolResult};

use crate::{mongodb, mysql, postgres, sqlite};

/// A kind of database server.
#[async_trait]
pub trait Engine: Debug + Send + Sync {
    /// What tells its databases from those of other engines.
    fn name(&self) -> &'static str;

    /// Whether the databases of a slice on this engine share a server. Each
    /// has one of its own otherwise.
    fn shares_a_server(&self) -> bool {
        true
    }

    /// Starts a server to build databases on, with none yet. A
    /// slice runs on it too, where [`Engine::may_differ`] says so: only an
    /// engine for which that is never the case may give it other settings
    /// than those that start from what is kept of it.
    async fn start(&self) -> ToolResult<Box<dyn Server>>;

    /// Whether a migration, in lower case, may do something else the next
    /// time, though it is the same: it reads another file, or writes the
    /// time. Its databases are then built for each slice.
    fn may_differ(&self, migration: &str) -> bool;
}

/// A slice's own server, or the one its databases are built on. Dropping it
/// stops it and deletes its data.
#[async_trait]
pub trait Server: Debug + Send + Sync {
    /// What the variable of `database` carries.
    fn url(&self, database: &str) -> String;

    /// The same in the form that the database gives (`Database::url_form`).
    /// An engine whose databases cannot give one has but the usual.
    fn url_in(&self, _form: &str, database: &str) -> String {
        self.url(database)
    }

    /// Creates `database` afresh, replacing one of that name, with nothing
    /// in it.
    async fn create_empty(&self, database: &str) -> ToolResult<()>;

    /// Applies one migration to `database`, in one transaction where the
    /// engine can. After an error the server is thrown away.
    async fn apply(&self, database: &str, migration: &Path) -> ToolResult<()>;

    /// Says what is wrong if the command that was to build `database` left
    /// none.
    fn left(&self, _database: &str) -> ToolResult<()> {
        Ok(())
    }

    /// What a probe calls `database`, if it knows neither its name nor that
    /// of the server.
    fn known_as(&self, _database: &str) -> Option<String> {
        None
    }

    /// Does what is left once `database` is built, or says what is wrong
    /// with it.
    async fn built(&self, _database: &str) -> ToolResult<()> {
        Ok(())
    }

    /// Stops it and keeps its data, for others to start from.
    async fn keep(self: Box<Self>) -> ToolResult<Arc<dyn Template>>;

    /// Says that the session has no clock of its own, before its services
    /// start. Until then a server does nothing of its own accord by the
    /// machine's time, such as deleting what has expired.
    async fn time_is_real(&self) -> ToolResult<()> {
        Ok(())
    }

    /// What sets the time that `databases` read, which is the real one until
    /// then. `None` when the engine reads no time.
    fn clock(&self, _databases: BTreeSet<String>) -> Option<Box<dyn Clock>> {
        None
    }

    /// Stops it, closing every connection at once, and deletes its data.
    async fn stop(self: Box<Self>) -> ToolResult<()>;

    /// The server itself, for what only its engine has, such as asking it
    /// something in a test.
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
}

/// What is kept of a server that has stopped, deleted when dropped.
#[async_trait]
pub trait Template: Debug + Send + Sync {
    /// Starts a server on a copy of it, which is all its own.
    async fn serve(self: Arc<Self>) -> ToolResult<Box<dyn Server>>;
}

/// The time some databases of a server read.
#[async_trait]
pub trait Clock: Debug + Send + Sync {
    /// Sets the time from now on, in milliseconds since 1970.
    async fn set(&mut self, now_ms: f64) -> ToolResult<()>;

    /// Lets go of the databases, so that an app may drop or copy one.
    fn rest(&mut self) {}
}

/// What builds the databases of `engine`.
pub(crate) fn of(engine: DatabaseEngine) -> ToolResult<&'static dyn Engine> {
    match engine {
        DatabaseEngine::Postgres => Ok(&postgres::Engine),
        DatabaseEngine::Sqlite => Ok(&sqlite::Engine),
        DatabaseEngine::Mysql => Ok(&mysql::Engine(mysql::Flavour::Mysql)),
        DatabaseEngine::Mariadb => Ok(&mysql::Engine(mysql::Flavour::Mariadb)),
        DatabaseEngine::Mongodb => Ok(&mongodb::Engine),
        DatabaseEngine::Redis => Err(ToolError::Internal(
            "a Redis database starts empty: nothing builds it".into(),
        )),
    }
}
