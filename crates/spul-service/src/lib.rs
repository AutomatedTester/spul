//! Spul's services (`spec/services.md`): which services a slice runs
//! ([`plan`]), the environment Spul gives each ([`env`]), the tokens that
//! admit their probes ([`token`]), and starting them until they are ready,
//! then stopping them ([`run`]), their databases, built once and copied for
//! each slice ([`databases`]), on what each engine ([`engine`]) starts, such
//! as a Postgres ([`postgres`]) or a MySQL server ([`mysql`]), or the files of
//! SQLite ([`sqlite`]), the hub their probes connect to ([`hub`]), and the
//! receiver of their OpenTelemetry spans ([`otlp`]).
//!
//! Not yet: keeping a service running from one session to the next.

pub mod databases;
mod directory;
pub mod engine;
pub mod env;
pub mod hub;
pub mod mongodb;
pub mod mysql;
pub mod otlp;
pub mod plan;
pub mod postgres;
pub mod redis;
mod refs;
pub mod run;
pub mod sqlite;
#[cfg_attr(windows, path = "system_windows.rs")]
#[cfg_attr(not(windows), path = "system_unix.rs")]
mod system;
pub mod token;

pub use databases::{Clocks, Databases, Recipe, Servers};
pub use env::{env_name, Environment, ProbeLoad, Probes, INHERITED};
pub use hub::{Admits, Hub, HubEvent, SessionClock};
pub use mongodb::Mongodb;
pub use mysql::Mysql;
pub use plan::{plan, Member, Planned};
pub use postgres::{DatabaseClock, Postgres};
pub use redis::Redis;
pub use refs::DatabaseUrl;
pub use run::{is_withheld, start, start_worker, Running, READY_TIMEOUT};
pub use token::TokenKey;
