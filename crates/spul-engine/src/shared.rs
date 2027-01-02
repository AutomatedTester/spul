//! What all the slices of one engine share: the databases they are given
//! copies of, and what answers their services for other hosts.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use spul_protocol::{
    tool::{ToolError, ToolResult},
    world::{NetworkMode, World},
};
use spul_service::{
    databases::{Databases, Shut},
    turns::Turns,
};
use spul_world::{
    addresses::Addresses,
    gate::Mode,
    services::{Options, Outside, Service, ServiceGate, Step},
};

use crate::world;

/// The name the gate has for what builds a database.
const BUILDER: &str = "migrate";

/// Clones share all of it.
#[derive(Debug, Clone)]
pub(crate) struct Shared {
    pub databases: Databases,
    /// Whose turn it is on the ports that services have of their own.
    pub turns: Turns,
    outside: Outsides,
}

/// Made the first time a slice or a build needs it.
#[derive(Debug, Clone, Default)]
struct Outsides(Arc<OnceLock<ToolResult<Arc<Outside>>>>);

impl Outsides {
    fn get(&self) -> ToolResult<Arc<Outside>> {
        self.0.get_or_init(|| Outside::new().map(Arc::new)).clone()
    }
}

impl Shared {
    /// For the repository at `root`, whose commands have the variables of
    /// `led` ([`spul_build::driver::Driver::led`]).
    pub(crate) fn new(root: &Path, led: BTreeMap<String, String>) -> Shared {
        let outside = Outsides::default();
        let (root, its) = (root.to_path_buf(), outside.clone());
        let databases = Databases::led(led).shut_in(move || {
            let (root, its) = (root.clone(), its.clone());
            Box::pin(async move { shut(root, its.get()?).await })
        });
        Shared {
            databases,
            turns: Turns::default(),
            outside,
        }
    }

    pub(crate) fn outside(&self) -> ToolResult<Arc<Outside>> {
        self.outside.get()
    }
}

/// A gate for one build of a database, which refuses all it asks of other
/// hosts, unless the repository's world is open. The database is the same for every test, so what one
/// test's world answers is not for it.
async fn shut(root: PathBuf, outside: Arc<Outside>) -> ToolResult<Shut> {
    let open = match world::load(&root)? {
        None => true,
        Some(world) => world.network == Some(NetworkMode::Open),
    };
    let world = World {
        network: open.then_some(NetworkMode::Open),
        ..World::default()
    };
    let builder = Service {
        port: 0,
        given: false,
        in_slice: true,
    };
    let options = Options {
        world,
        mode: Mode::Replay,
        tape: None,
        tape_path: None,
        root,
        services: BTreeMap::from([(BUILDER.to_owned(), builder)]),
        code: None,
        now_ms: None,
        real_time: Default::default(),
        outside: Some(outside),
        addresses: Addresses::default(),
    };
    let gate = ServiceGate::start(options, Arc::new(|_: Step| {})).await?;
    let vars = gate.outside(BUILDER)?.ok_or_else(|| {
        ToolError::Internal("the gate has no proxy for what builds a database".into())
    })?;
    Ok(Shut {
        vars,
        refused: Box::new(move || gate.refused()),
    })
}
