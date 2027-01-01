//! Spul's services (`spec/services.md`): which services a slice runs
//! ([`plan`]), the environment Spul gives each ([`env`]), the tokens that
//! admit their probes ([`token`]), and starting them until they are ready,
//! then stopping them ([`run`]), the Postgres server their databases live
//! on ([`postgres`]), built once and copied for each slice
//! ([`databases`]), the hub their probes connect to ([`hub`]), and the
//! receiver of their OpenTelemetry spans ([`otlp`]).
//!
//! Not yet: keeping a service running from one session to the next.

pub mod databases;
pub mod env;
pub mod hub;
pub mod otlp;
pub mod plan;
pub mod postgres;
pub mod redis;
mod refs;
pub mod run;
#[cfg_attr(windows, path = "system_windows.rs")]
#[cfg_attr(not(windows), path = "system_unix.rs")]
mod system;
pub mod token;

pub use databases::{Databases, Recipe};
pub use env::{env_name, Environment, ProbeLoad, Probes, INHERITED};
pub use hub::{Admits, Hub, HubEvent, SessionClock};
pub use plan::{plan, Member, Planned};
pub use postgres::{DatabaseClock, Postgres};
pub use redis::Redis;
pub use run::{is_withheld, start, start_worker, Running, READY_TIMEOUT};
pub use token::TokenKey;
