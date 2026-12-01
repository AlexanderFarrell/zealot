//! The local replica runtime (Sync v2, Design §2 and the diagram): a Zealot
//! server on SQLite in one data folder, serving only this device, and,
//! once set up as a replica, syncing with its hub.
//!
//! Two hosts run it: the desktop daemon (`zealot-server local`, a separate
//! process every client on the machine talks to) and the phone app, which
//! runs it inside its own process (Spec R2, Z-E17-010).
//!
//! - [`config`]: a data folder's config and its replica config.
//! - [`runtime`]: build the app on the database and start its tasks.
//! - [`hub_loader`]: give the sync service its hub and keep it current.
//! - [`sync_loop`]: push and pull on the schedule.
//! - [`replica`]: set up a replica (sign in, keys, snapshot) and local tokens.
//! - [`embedded`]: a replica served from inside an app's own process.

pub mod config;
pub mod embedded;
pub mod hub_loader;
pub mod replica;
pub mod runtime;
pub mod sync_loop;

pub use embedded::{EmbeddedReplica, Session};
pub use config::{LOCAL_PORT, local_config, replica_config};
pub use hub_loader::HubLoader;
pub use replica::{Initialized, ReplicaSetup, init_replica, local_token, services};
pub use runtime::{Built, build_state, start_tasks};
pub use sync_loop::start_sync_loop;
