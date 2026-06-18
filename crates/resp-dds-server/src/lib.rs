//! Phase-0 RESP-Server fuer ioBroker, backend-agnostisch.
//!
//! Schichten:
//! - [`resp`]     RESP2-Codec (parsen/kodieren)
//! - [`store`]    `KvStore`-Trait + In-Memory-`MemStore` (DDS-Backend folgt)
//! - [`dispatch`] RESP-Kommando -> Store -> Antwort
//! - [`server`]   async TCP-Schleife
//!
//! Produktionssicherheit: Default-Bind ist Loopback; im Harness laeuft der Server
//! in einem internen Docker-Netz auf DDS-Domain 142 (siehe test/harness/).

pub mod acl;
pub mod broker;
#[cfg(feature = "dds")]
pub mod dds_backend;
#[cfg(feature = "dds")]
pub mod dds_history;
#[cfg(feature = "dds")]
pub mod dds_secret;
pub mod dispatch;
pub mod enforce;
pub mod history;
pub mod iob_security;
pub mod resp;
pub mod scripts;
pub mod server;
pub mod sha1;
pub mod store;
pub mod validate;
pub mod views;

pub use broker::Broker;
pub use dispatch::{dispatch, Outcome};
pub use resp::{parse_command, Command, RespValue};
pub use server::{serve, Shared};
pub use store::{KvStore, MemStore};
