//! The replicated state of the server for agcluster: the server db and the user dbs. An entry is
//! applied by running its action on the server runtime with the stamping handles. Its effect is
//! skipped or faulted by the stamps of the resources it holds, a deterministic error is a failed
//! output compared across the nodes and any other error faults the resources it writes.
//!
//! A leader abandons a faulted entry once the abandon commits, nothing is retried: its resources
//! are stamped as they are and it fails with a storage error, or with 520 if even the stamps fail
//! as it may then take effect when replayed. The other nodes take the leader's copy of them.
//!
//! A snapshot copies each user db under its lock, so no entry changes it meanwhile, and the server
//! db last. The cut is consistent per resource, an entry that ran between two copies replays above
//! the stamps and faults the part it finds stamped. A resource snapshot is its stamp followed by
//! the files of a user db or the record of a server db resource, absent if it does not exist.
//! A user db is reopened before it is copied, one that still does not open is copied as its files
//! and installed unavailable.

use crate::action::Access;
use crate::action::ClusterAction;
use crate::action::ClusterActionResult;
use crate::action::Resource;
use crate::archive::Reader;
use crate::archive::Writer;
use crate::cluster::state_machine::MachineError;
use crate::cluster::state_machine::Outcome;
use crate::cluster::state_machine::StateMachine;
use crate::config::Config;
use crate::db_pool::DbLock;
use crate::db_pool::DbName;
use crate::db_pool::DbPool;
use crate::db_pool::snapshot::unpack_db;
use crate::error_code::ErrorCode;
use crate::logger::truncate;
use crate::server_db::SERVER_DB_FILE;
use crate::server_db::ServerDb;
use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use crate::server_error::storage_error;
use crate::server_state::ServerPlatform;
use crate::stamp::Stamped;
use crate::stamp::accept;
use crate::stamp::stamp;
use crate::stamp::stamped;
use crate::utilities::remove_any;
use agdb::AgdbSerialize;
use agplatform::Clock;
use agplatform::Fs;
use agplatform::OpenWriteOptions;
use agplatform::Platform;
use agplatform::WriteFile;
use std::io::BufReader;
use std::io::BufWriter;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;
use tokio::runtime::Handle;

pub(crate) type Output = Result<ClusterActionResult, ServerError>;

const END: u64 = 0;
const DB: u64 = 1;
const SERVER: u64 = 2;
pub(crate) const INSTALL_DIR: &str = ".install";

type SnapshotWriter<F> = Writer<BufWriter<<F as Fs>::WriteHandle>>;

pub(crate) struct ServerMachine<P: ServerPlatform> {
    server_db: ServerDb<P>,
    db_pool: DbPool<P>,
    runtime: Handle,
}

impl<P: ServerPlatform> ServerMachine<P> {
    pub(crate) fn new(server_db: ServerDb<P>, db_pool: DbPool<P>, runtime: Handle) -> Self {
        Self {
            server_db,
            db_pool,
            runtime,
        }
    }

    fn lock(&self, name: &DbName) -> DbLock {
        self.db_pool.db_lock(name)
    }

    fn fs(&self) -> &P::Fs {
        self.db_pool.platform.fs()
    }

    fn data_dir(&self) -> PathBuf {
        PathBuf::from(&self.db_pool.config.data_dir)
    }

    async fn lock_dbs(&self, write: &[Resource]) -> Vec<tokio::sync::OwnedMutexGuard<()>> {
        let mut dbs: Vec<&DbName> = write
            .iter()
            .filter_map(|resource| match resource {
                Resource::Db(name) => Some(name),
                _ => None,
            })
            .collect();
        dbs.sort();
        let mut guards = vec![];
        for name in dbs {
            guards.push(self.lock(name).lock_owned().await);
        }
        guards
    }

    async fn apply_async(
        &self,
        index: u64,
        action: &ClusterAction,
    ) -> (Outcome<Resource, Output>, Option<String>) {
        let write = writes(action);
        let _guards = self.lock_dbs(&write).await;

        match stamped(&self.server_db, &self.db_pool, index, action).await {
            Ok(Stamped::None) => {}
            Ok(Stamped::All) => return (Outcome::Skipped, None),
            Ok(Stamped::Some(below)) => {
                return (Outcome::Fault(below), Some("stamped in part".to_string()));
            }
            Err(e) => return (Outcome::Fault(write), Some(e.description)),
        }

        match action
            .clone()
            .exec(index, self.server_db.clone(), self.db_pool.clone())
            .await
        {
            Ok(result) => (Outcome::Done(Ok(result)), None),
            Err(e) if e.is_deterministic() => (Outcome::Failed(Err(e)), None),
            Err(e) => (Outcome::Fault(write), Some(e.description)),
        }
    }

    async fn abandon_async(&self, index: u64, action: &ClusterAction) -> Outcome<Resource, Output> {
        let write = writes(action);
        let _guards = self.lock_dbs(&write).await;

        for resource in &write {
            if let Err(e) = accept(&self.server_db, &self.db_pool, resource, index).await {
                crate::error!(
                    "[{}] {} at {index} abandoned unstamped, its stamps failed: {}",
                    self.db_pool.config.cluster_node_id,
                    action.name(),
                    e.description
                );
                return Outcome::Failed(Err(ServerError::new(
                    ErrorCode::UnknownOutcome.into(),
                    "the action faulted and its resources could not be stamped, it may still take effect when replayed",
                )));
            }
        }

        crate::error!(
            "[{}] {} at {index} abandoned after a fault, its resources are accepted as they are: {write:?}",
            self.db_pool.config.cluster_node_id,
            action.name()
        );
        Outcome::Failed(Err(storage_error(
            "the action faulted, its resources are accepted as they are",
        )))
    }

    async fn snapshot_async(&self, path: &Path) -> ServerResult {
        self.write_snapshot(path, snapshot_writer(self.fs(), path)?)
            .await
    }

    async fn write_snapshot(&self, path: &Path, mut out: SnapshotWriter<P::Fs>) -> ServerResult {
        let fs = self.fs();
        let temp = copy_path(path);

        for name in self.db_pool.names().await {
            let _guard = self.lock(&name).lock_owned().await;
            let _ = self.db_pool.reopen_db(&name.owner, &name.db).await;
            out.u64(DB)?;
            out.bytes(&name.serialize())?;
            self.db_pool.snapshot_db(&name, &temp, &mut out).await?;
        }

        out.u64(SERVER)?;
        let copied = self
            .server_db
            .db
            .backup(&temp.to_string_lossy())
            .map_err(ServerError::from)
            .and_then(|()| {
                let len = fs.metadata(&temp)?.len;
                out.stream(&mut fs.open_read(&temp)?, len)
            });
        remove_any(fs, &temp)?;
        copied?;
        out.u64(END)?;
        finish(out)
    }

    async fn install_async(&self, path: &Path) -> ServerResult {
        let root = self.data_dir().join(INSTALL_DIR);
        remove_any(self.fs(), &root)?;
        self.fs().create_dir_all(&root)?;
        let installed = self.install_from(path, &root).await;
        remove_any(self.fs(), &root)?;
        installed
    }

    async fn install_from(&self, path: &Path, root: &Path) -> ServerResult {
        let fs = self.fs();
        let mut input = snapshot_reader(fs, path)?;
        let server = root.join(SERVER_DB_FILE);
        let mut dbs = vec![];
        let mut has_server = false;

        loop {
            match input.u64()? {
                END => break,
                DB => {
                    let name: DbName = decode(&input.bytes()?)?;
                    let unpacked = unpack_db(fs, &mut input, &name, root)?;
                    dbs.push((name, unpacked));
                }
                SERVER => {
                    let mut out = create(fs, &server)?;
                    input.stream(&mut out)?;
                    out.sync_all()?;
                    has_server = true;
                }
                tag => return Err(storage_error(&format!("unknown snapshot entry {tag}"))),
            }
        }

        if !has_server {
            return Err(storage_error("snapshot without the server db"));
        }

        self.db_pool.purge_all().await?;
        self.server_db
            .replace(&server, &self.data_dir().join(SERVER_DB_FILE))
            .await?;
        self.db_pool.reload(&self.server_db).await?;

        for (name, unpacked) in dbs {
            match unpacked {
                Some(unpacked) => self.db_pool.install_db(&name, &unpacked, root).await?,
                None => self.db_pool.purge_db(&name).await?,
            }
        }

        Ok(())
    }

    async fn snapshot_resource_async(&self, resource: &Resource, path: &Path) -> ServerResult<u64> {
        let _guards = self.lock_dbs(std::slice::from_ref(resource)).await;
        if let Resource::Db(name) = resource {
            let _ = self.db_pool.reopen_db(&name.owner, &name.db).await;
        }
        let stamp = stamp(&self.server_db, &self.db_pool, resource).await?;
        let out = snapshot_writer(self.fs(), path)?;
        self.write_resource(path, resource, stamp, out).await?;
        Ok(stamp)
    }

    async fn write_resource(
        &self,
        path: &Path,
        resource: &Resource,
        stamp: u64,
        mut out: SnapshotWriter<P::Fs>,
    ) -> ServerResult {
        out.u64(stamp)?;

        match resource {
            Resource::Db(name) => {
                self.db_pool
                    .snapshot_db(name, &copy_path(path), &mut out)
                    .await?;
            }
            Resource::User(name) => {
                out.bytes(&self.server_db.user_record(name).await?.serialize())?
            }
            Resource::DbMeta(name) => {
                out.bytes(&self.server_db.db_meta_record(name).await?.serialize())?;
            }
            Resource::Dashboard(owner, name) => {
                out.bytes(
                    &self
                        .server_db
                        .dashboard_record(owner, name)
                        .await?
                        .serialize(),
                )?;
            }
        }

        finish(out)
    }

    async fn install_resource_async(&self, resource: &Resource, path: &Path) -> ServerResult {
        let mut input = snapshot_reader(self.fs(), path)?;
        let stamp = input.u64()?;

        match resource {
            Resource::Db(name) => {
                let root = self.data_dir().join(INSTALL_DIR);
                remove_any(self.fs(), &root)?;
                let installed = self.install_db(name, &mut input, &root, stamp).await;
                remove_any(self.fs(), &root)?;
                installed
            }
            Resource::User(name) => {
                let record = decode(&input.bytes()?)?;
                self.server_db.install_user(name, record, stamp).await
            }
            Resource::DbMeta(name) => {
                let record = decode(&input.bytes()?)?;
                self.server_db.install_db_meta(name, record, stamp).await
            }
            Resource::Dashboard(owner, name) => {
                let record = decode(&input.bytes()?)?;
                self.server_db
                    .install_dashboard(owner, name, record, stamp)
                    .await
            }
        }
    }

    async fn install_db<R: Read>(
        &self,
        name: &DbName,
        input: &mut Reader<R>,
        root: &Path,
        stamp: u64,
    ) -> ServerResult {
        match unpack_db(self.fs(), input, name, root)? {
            Some(unpacked) => {
                self.db_pool.install_db(name, &unpacked, root).await?;
                if self.db_pool.is_open(name).await {
                    self.db_pool.set_db_stamp(name, stamp).await
                } else {
                    self.server_db
                        .set_tombstone(&Resource::Db(name.clone()), stamp)
                        .await
                }
            }
            None => {
                self.db_pool.purge_db(name).await?;
                self.server_db
                    .set_tombstone(&Resource::Db(name.clone()), stamp)
                    .await
            }
        }
    }
}

impl<P: ServerPlatform> StateMachine<ClusterAction> for ServerMachine<P> {
    type Resource = Resource;
    type Output = Output;

    fn access(&self, action: &ClusterAction) -> crate::cluster::state_machine::Access<Resource> {
        match action.access() {
            Access::Resources { read, write } => {
                crate::cluster::state_machine::Access::Resources { read, write }
            }
            Access::Barrier => crate::cluster::state_machine::Access::Barrier,
        }
    }

    fn apply(&self, index: u64, action: &ClusterAction) -> Outcome<Resource, Output> {
        let clock = self.db_pool.platform.clock();
        let start = clock.instant();
        let (outcome, cause) = self.runtime.block_on(self.apply_async(index, action));
        let duration_us = clock.instant().duration_since(start).as_micros();
        log_outcome(
            &self.db_pool.config,
            (action.name(), index, duration_us),
            &outcome,
            cause,
        );
        outcome
    }

    fn abandon(&self, index: u64, action: &ClusterAction) -> Outcome<Resource, Output> {
        self.runtime.block_on(self.abandon_async(index, action))
    }

    fn stamp(&self, resource: &Resource) -> Result<u64, MachineError> {
        self.runtime
            .block_on(stamp(&self.server_db, &self.db_pool, resource))
            .map_err(machine_error)
    }

    fn snapshot(&self, path: &Path) -> Result<(), MachineError> {
        self.runtime
            .block_on(self.snapshot_async(path))
            .map_err(machine_error)
    }

    fn install(&self, path: &Path) -> Result<(), MachineError> {
        self.runtime
            .block_on(self.install_async(path))
            .map_err(machine_error)
    }

    fn snapshot_resource(&self, resource: &Resource, path: &Path) -> Result<u64, MachineError> {
        self.runtime
            .block_on(self.snapshot_resource_async(resource, path))
            .map_err(machine_error)
    }

    fn install_resource(&self, resource: &Resource, path: &Path) -> Result<(), MachineError> {
        self.runtime
            .block_on(self.install_resource_async(resource, path))
            .map_err(machine_error)
    }
}

fn log_outcome(
    config: &Config,
    (action, index, duration_us): (&str, u64, u128),
    outcome: &Outcome<Resource, Output>,
    cause: Option<String>,
) {
    let limit = config.log_body_limit as usize;
    let success = matches!(outcome, Outcome::Done(Ok(_)) | Outcome::Skipped);
    let shown = limit > 0
        && (crate::logger::debug_enabled() || (!success && crate::logger::warn_enabled()));
    let detail = |text: String| shown.then(|| truncate(text, limit));
    let (result, error, notes) = match outcome {
        Outcome::Done(Ok(ClusterActionResult::None)) => (None, None, vec![]),
        Outcome::Done(Ok(result)) | Outcome::Failed(Ok(result)) => (
            shown.then(|| truncate(result.summary(), limit)),
            None,
            vec![],
        ),
        Outcome::Done(Err(e)) | Outcome::Failed(Err(e)) => {
            (None, detail(e.description.clone()), vec![])
        }
        Outcome::Skipped => (Some("skipped by the stamps".to_string()), None, vec![]),
        Outcome::Fault(resources) => (
            None,
            cause.and_then(detail),
            vec![format!("faulted, resynced from the leader: {resources:?}")],
        ),
    };

    crate::logger::log_exec(
        config.cluster_node_id,
        success,
        action,
        index,
        duration_us,
        result,
        error,
        &notes,
    );
}

fn writes(action: &ClusterAction) -> Vec<Resource> {
    match action.access() {
        Access::Resources { write, .. } => write,
        Access::Barrier => vec![],
    }
}

fn machine_error(error: ServerError) -> MachineError {
    MachineError(error.description)
}

fn copy_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.copy", path.to_string_lossy()))
}

fn create<F: Fs>(fs: &F, path: &Path) -> ServerResult<F::WriteHandle> {
    Ok(fs.open_write_options(
        path,
        OpenWriteOptions::new().create().truncate().write_only(),
    )?)
}

fn snapshot_writer<F: Fs>(fs: &F, path: &Path) -> ServerResult<SnapshotWriter<F>> {
    Writer::new(BufWriter::new(create(fs, path)?))
}

fn snapshot_reader<F: Fs>(fs: &F, path: &Path) -> ServerResult<Reader<BufReader<F::ReadHandle>>> {
    Reader::new(BufReader::new(fs.open_read(path)?))
}

fn finish<W: WriteFile>(out: Writer<BufWriter<W>>) -> ServerResult {
    let (file, _) = out.finish()?.into_parts();
    file.sync_all()?;
    Ok(())
}

fn decode<T: AgdbSerialize>(bytes: &[u8]) -> ServerResult<T> {
    T::deserialize(bytes).map_err(|_| storage_error("invalid snapshot record"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::dashboard_home_set::DashboardHomeSet;
    use crate::action::dashboard_public_set::DashboardPublicSet;
    use crate::action::dashboard_remove::DashboardRemove;
    use crate::action::dashboard_save::DashboardSave;
    use crate::action::db_add::DbAdd;
    use crate::action::db_delete::DbDelete;
    use crate::action::db_exec::DbExec;
    use crate::action::remove_all_tokens::RemoveAllTokens;
    use crate::action::tests::cluster_action::exec::cases;
    use crate::action::tests::cluster_action::exec::prepared;
    use crate::action::user_add::UserAdd;
    use crate::server_db::fail_query_after;
    use crate::server_state::ServerState;
    use crate::server_state::test_state;
    use agdb_api::DbKind;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use std::io::ErrorKind;
    use std::sync::Arc;

    #[derive(Debug, PartialEq)]
    enum Applied {
        Ok(String),
        Err(u16, String),
        Skipped,
        Fault(Vec<Resource>),
    }

    fn machine(state: &ServerState<TestPlatform>) -> Arc<ServerMachine<TestPlatform>> {
        Arc::new(ServerMachine::new(
            state.server_db.clone(),
            state.db_pool.clone(),
            Handle::current(),
        ))
    }

    async fn apply(
        machine: &Arc<ServerMachine<TestPlatform>>,
        index: u64,
        action: ClusterAction,
    ) -> Applied {
        let machine = machine.clone();
        let outcome = tokio::task::spawn_blocking(move || machine.apply(index, &action))
            .await
            .unwrap();

        applied(outcome)
    }

    async fn abandon(
        machine: &Arc<ServerMachine<TestPlatform>>,
        index: u64,
        action: ClusterAction,
    ) -> Applied {
        let machine = machine.clone();
        let outcome = tokio::task::spawn_blocking(move || machine.abandon(index, &action))
            .await
            .unwrap();
        applied(outcome)
    }

    fn applied(outcome: Outcome<Resource, Output>) -> Applied {
        match outcome {
            Outcome::Done(result) => Applied::Ok(result.unwrap().summary()),
            Outcome::Failed(result) => {
                let e = result.err().unwrap();
                Applied::Err(e.status.as_u16(), e.description)
            }
            Outcome::Skipped => Applied::Skipped,
            Outcome::Fault(resources) => Applied::Fault(resources),
        }
    }

    fn user_add(user: &str) -> ClusterAction {
        UserAdd {
            user: user.to_string(),
            password: vec![1],
            salt: vec![2],
        }
        .into()
    }

    fn db_add(owner: &str) -> ClusterAction {
        DbAdd {
            owner: owner.to_string(),
            db: "db".to_string(),
            db_type: DbKind::Memory,
        }
        .into()
    }

    async fn blocking<T: Send + 'static>(
        machine: &Arc<ServerMachine<TestPlatform>>,
        call: impl FnOnce(&ServerMachine<TestPlatform>) -> T + Send + 'static,
    ) -> T {
        let machine = machine.clone();
        tokio::task::spawn_blocking(move || call(&machine))
            .await
            .unwrap()
    }

    async fn run(state: &ServerState<TestPlatform>, index: u64, actions: Vec<ClusterAction>) {
        let machine = machine(state);
        for (index, action) in (index..).zip(actions) {
            apply(&machine, index, action).await;
        }
    }

    fn transfer(from: &ServerState<TestPlatform>, to: &ServerState<TestPlatform>, path: &str) {
        let data = from.platform.fs.read(path).unwrap();
        to.platform.fs.write(path, data).unwrap();
    }

    /// Everything replicated, comparable between nodes.
    async fn summary(state: &ServerState<TestPlatform>) -> String {
        let (db, pool) = (&state.server_db, &state.db_pool);
        let mut summary = vec![format!("barrier {}", db.barrier_stamp().await.unwrap())];
        for user in ["alice", "bob", "carol", "dave", "eve"] {
            summary.push(format!(
                "{user} {:?} {}",
                db.user_record(user).await.unwrap(),
                db.user_stamp(user).await.unwrap()
            ));
        }
        for name in [
            DbName::new("alice", "mydb"),
            DbName::new("alice", "file"),
            DbName::new("eve", "db"),
        ] {
            let nodes = pool
                .exec(
                    &name.owner,
                    &name.db,
                    agdb_api::Queries(vec![
                        agdb::QueryBuilder::select().node_count().query().into(),
                    ]),
                )
                .await
                .map(|r| r[0].result);
            summary.push(format!(
                "{name:?} {:?} {} {:?} {:?} {}",
                db.db_meta_record(&name).await.unwrap(),
                db.db_meta_stamp(&name).await.unwrap(),
                pool.db_stamp(&name).await.unwrap(),
                nodes.ok(),
                db.tombstone(Resource::Db(name.clone())).await.unwrap(),
            ));
        }
        summary.push(format!(
            "dash {:?} {}",
            db.dashboard_record("alice", "dash").await.unwrap(),
            db.dashboard_stamp("alice", "dash").await.unwrap()
        ));
        summary.join("\n")
    }

    fn exec(owner: &str, db: &str) -> ClusterAction {
        DbExec {
            user: owner.to_string(),
            owner: owner.to_string(),
            db: db.to_string(),
            queries: agdb_api::Queries(vec![
                agdb::QueryBuilder::insert().nodes().count(2).query().into(),
            ]),
        }
        .into()
    }

    /// The prepared state with a file db, a public dashboard and a home.
    async fn source() -> ServerState<TestPlatform> {
        let state = prepared().await;
        run(
            &state,
            20,
            vec![
                DbAdd {
                    owner: "alice".to_string(),
                    db: "file".to_string(),
                    db_type: DbKind::File,
                }
                .into(),
                exec("alice", "file"),
                DashboardPublicSet {
                    owner: "alice".to_string(),
                    name: "dash".to_string(),
                    public: true,
                }
                .into(),
                DashboardHomeSet {
                    user: "bob".to_string(),
                    dashboard: Some(("alice".to_string(), "dash".to_string())),
                }
                .into(),
            ],
        )
        .await;
        state
    }

    /// Another state: a user and a db the source does not have.
    async fn other() -> ServerState<TestPlatform> {
        let state = test_state().await;
        run(
            &state,
            1,
            vec![user_add("eve"), db_add("eve"), exec("eve", "db")],
        )
        .await;
        state
    }

    async fn set_unopenable(state: &ServerState<TestPlatform>, name: &DbName) {
        set_unavailable(state, name).await;
        let fs = &state.platform.fs;
        fs.write(format!("/data/{}/{}", name.owner, name.db), b"garbage")
            .unwrap();
        fs.remove_file(format!("/data/{}/.{}", name.owner, name.db))
            .unwrap();
    }

    async fn set_unavailable(state: &ServerState<TestPlatform>, name: &DbName) {
        state.db_pool.pool.write().await.insert(
            name.clone(),
            crate::db_pool::Slot::Broken(DbKind::File, "lost".to_string()),
        );
    }

    mod server_machine {
        use super::*;

        async fn check_writes(
            state: &ServerState<TestPlatform>,
            path: &Path,
            mut write: impl AsyncFnMut(SnapshotWriter<agplatform::TestFs>) -> ServerResult,
        ) {
            let fs = &state.platform.fs;
            for before in 0..128 {
                let file = create(fs, path).unwrap();
                // WHY: each field reaches the file separately with this capacity.
                let out = Writer::new(BufWriter::with_capacity(1, file)).unwrap();
                fs.set_io_errors(
                    FsOp::Write,
                    path,
                    (0..before)
                        .map(|_| None)
                        .chain([Some(ErrorKind::StorageFull)]),
                );
                let result = write(out).await;
                fs.clear_faults();

                if let Err(error) = result {
                    assert!(!error.is_deterministic(), "write {before}: {error:?}");
                    assert!(before < 127, "snapshot still writes after 128 calls");
                } else {
                    assert!(before > 0);
                    return;
                }
            }
        }

        mod write_snapshot {
            use super::*;

            #[tokio::test]
            async fn write_snapshot_should_propagate_storage_errors_for_every_field() {
                // GIVEN
                let state = prepared().await;
                let machine = machine(&state);
                let path = Path::new("/snapshot");

                // WHEN
                check_writes(&state, path, async |out| {
                    machine.write_snapshot(path, out).await
                })
                .await;

                // THEN
                let target = other().await;
                transfer(&state, &target, "/snapshot");
                super::machine(&target).install_async(path).await.unwrap();
                assert_eq!(summary(&target).await, summary(&state).await);
            }
        }

        mod write_resource {
            use super::*;

            #[tokio::test]
            async fn write_resource_should_propagate_storage_errors_for_the_stamp_and_record() {
                // GIVEN
                let state = prepared().await;
                let machine = machine(&state);
                let path = Path::new("/resource");

                for resource in [
                    Resource::User("alice".into()),
                    Resource::DbMeta(DbName::new("alice", "mydb")),
                    Resource::Dashboard("alice".into(), "dash".into()),
                ] {
                    let stamp = stamp(&state.server_db, &state.db_pool, &resource)
                        .await
                        .unwrap();

                    // WHEN
                    check_writes(&state, path, async |out| {
                        machine.write_resource(path, &resource, stamp, out).await
                    })
                    .await;

                    // THEN
                    let mut input = snapshot_reader(&state.platform.fs, path).unwrap();
                    assert_eq!(input.u64().unwrap(), stamp);
                    assert!(!input.bytes().unwrap().is_empty());
                }
            }
        }

        mod snapshot_async {
            use super::*;

            #[tokio::test]
            async fn snapshot_async_with_failed_catalog_io_should_report_the_error_and_allow_retry()
            {
                // GIVEN
                let state = test_state().await;
                let machine = machine(&state);
                let path = Path::new("/snapshot");

                for (operation, file) in [
                    (FsOp::Open, "/snapshot"),
                    (FsOp::Metadata, "/snapshot.copy"),
                    (FsOp::Read, "/snapshot.copy"),
                    (FsOp::Remove, "/snapshot.copy"),
                    (FsOp::Write, "/snapshot"),
                    (FsOp::SyncAll, "/snapshot"),
                ] {
                    // WHEN
                    state
                        .platform
                        .fs
                        .set_io_error(operation, file, ErrorKind::PermissionDenied);
                    let error = machine.snapshot_async(path).await.unwrap_err();
                    state.platform.fs.clear_faults();

                    // THEN
                    assert!(!error.is_deterministic(), "{operation:?} {file}: {error:?}");
                    machine.snapshot_async(path).await.unwrap();
                    assert!(!state.platform.fs.exists("/snapshot.copy").unwrap());
                }

                for operation in [FsOp::Metadata, FsOp::Open] {
                    // WHEN the copy succeeds and preparing to stream it fails.
                    state.platform.fs.set_io_errors(
                        operation,
                        "/snapshot.copy",
                        [None, Some(ErrorKind::PermissionDenied), None],
                    );
                    let error = machine.snapshot_async(path).await.unwrap_err();
                    state.platform.fs.clear_faults();

                    // THEN
                    assert!(!error.is_deterministic(), "{operation:?}: {error:?}");
                    assert!(!state.platform.fs.exists("/snapshot.copy").unwrap());
                    machine.snapshot_async(path).await.unwrap();
                }
            }

            #[tokio::test]
            async fn snapshot_async_of_a_db_removed_while_it_waits_should_remove_it_on_install() {
                // GIVEN
                let (source, target) = (prepared().await, prepared().await);
                let name = DbName::new("alice", "mydb");
                let machine = machine(&source);
                let guard = machine.lock(&name).lock_owned().await;
                let mut pending = std::pin::pin!(machine.snapshot_async(Path::new("/snapshot")));
                let first_poll =
                    std::future::poll_fn(|cx| std::task::Poll::Ready(pending.as_mut().poll(cx)))
                        .await;
                assert!(first_poll.is_pending());
                source.db_pool.purge_db(&name).await.unwrap();
                drop(guard);
                pending.await.unwrap();
                transfer(&source, &target, "/snapshot");

                // WHEN the stale audit directory of the removed database cannot be removed
                let stale_target = test_state().await;
                let dir =
                    crate::db_pool::db_backup_audit_dir("alice", "mydb", &stale_target.config);
                stale_target.platform.fs.create_dir_all(&dir).unwrap();
                stale_target.platform.fs.set_io_error(
                    FsOp::Remove,
                    &dir,
                    ErrorKind::PermissionDenied,
                );
                transfer(&source, &stale_target, "/snapshot");
                let failed = blocking(&super::machine(&stale_target), |m| {
                    m.install(Path::new("/snapshot"))
                })
                .await
                .unwrap_err();

                // THEN
                assert!(failed.0.contains("simulated Remove failure"), "{failed:?}");
                assert!(stale_target.platform.fs.exists(&dir).unwrap());

                // WHEN
                let installed = blocking(&super::machine(&target), |m| {
                    m.install(Path::new("/snapshot"))
                })
                .await;

                // THEN
                assert_eq!(installed, Ok(()));
                assert!(target.db_pool.names().await.is_empty());
            }
        }

        mod state_machine {
            use super::*;

            mod access {
                use super::*;

                #[tokio::test]
                async fn access_should_be_the_access_of_the_action() {
                    // GIVEN
                    let machine = machine(&test_state().await);

                    // WHEN
                    let resources = machine.access(&db_add("alice"));
                    let barrier = machine.access(&RemoveAllTokens {}.into());

                    // THEN
                    let name = DbName::new("alice", "db");
                    assert_eq!(
                        resources,
                        crate::cluster::state_machine::Access::Resources {
                            read: vec![Resource::User("alice".to_string())],
                            write: vec![Resource::Db(name.clone()), Resource::DbMeta(name)],
                        }
                    );
                    assert_eq!(barrier, crate::cluster::state_machine::Access::Barrier);
                }
            }

            mod apply {
                use super::*;

                #[tokio::test]
                async fn apply_with_an_unreadable_stamp_should_fault_the_resource_before_applying()
                {
                    // GIVEN
                    let state = test_state().await;
                    let machine = machine(&state);
                    let action = user_add("alice");

                    // WHEN
                    let ((outcome, error), failed) =
                        fail_query_after(0, machine.apply_async(42, &action)).await;

                    // THEN
                    assert!(failed);
                    assert_eq!(
                        applied(outcome),
                        Applied::Fault(vec![Resource::User("alice".into())])
                    );
                    assert!(error.unwrap().contains("injected catalog query failure"));
                    assert_eq!(state.server_db.find_user_id("alice").await.unwrap(), None);
                }

                #[tokio::test]
                async fn apply_should_be_done_with_the_result() {
                    // GIVEN
                    let machine = machine(&test_state().await);

                    // WHEN
                    let applied = apply(&machine, 1, user_add("alice")).await;

                    // THEN
                    assert_eq!(applied, Applied::Ok(String::new()));
                }

                #[tokio::test]
                async fn apply_again_should_be_skipped() {
                    // GIVEN
                    let machine = machine(&test_state().await);
                    apply(&machine, 1, user_add("alice")).await;
                    apply(&machine, 2, RemoveAllTokens {}.into()).await;

                    // WHEN
                    let resource = apply(&machine, 1, user_add("alice")).await;
                    let barrier = apply(&machine, 2, RemoveAllTokens {}.into()).await;

                    // THEN
                    assert_eq!(resource, Applied::Skipped);
                    assert_eq!(barrier, Applied::Skipped);
                }

                #[tokio::test]
                async fn apply_every_deterministic_error_should_be_done_and_equal_on_two_machines()
                {
                    // GIVEN
                    let machines = [machine(&test_state().await), machine(&test_state().await)];

                    // WHEN
                    let mut applied = [vec![], vec![]];
                    for (machine, applied) in machines.iter().zip(applied.iter_mut()) {
                        for (index, action) in (1..).zip(cases()) {
                            applied.push(apply(machine, index, action).await);
                        }
                    }

                    // THEN
                    let errors = applied[0]
                        .iter()
                        .filter(|a| matches!(a, Applied::Err(..)))
                        .count();
                    assert_eq!(applied[0], applied[1]);
                    assert!(errors > cases().len() / 2, "{:?}", applied[0]);
                    assert!(
                        applied[0]
                            .iter()
                            .all(|a| matches!(a, Applied::Ok(_) | Applied::Err(..))),
                        "{:?}",
                        applied[0]
                    );
                }

                #[tokio::test]
                async fn apply_of_a_storage_error_should_fault_the_written_resources() {
                    // GIVEN
                    let state = test_state().await;
                    let machine = machine(&state);
                    apply(&machine, 1, user_add("alice")).await;
                    state.platform.fs.set_io_error(
                        FsOp::CreateDir,
                        "/data/alice",
                        ErrorKind::PermissionDenied,
                    );

                    // WHEN
                    let applied = apply(&machine, 2, db_add("alice")).await;

                    // THEN
                    let name = DbName::new("alice", "db");
                    assert_eq!(
                        applied,
                        Applied::Fault(vec![Resource::Db(name.clone()), Resource::DbMeta(name)])
                    );
                }

                #[tokio::test]
                async fn apply_of_a_partial_stamp_should_fault_the_unstamped_resources() {
                    // GIVEN
                    let state = test_state().await;
                    let machine = machine(&state);
                    apply(&machine, 1, user_add("alice")).await;
                    state
                        .db_pool
                        .at(2)
                        .add_db("alice", "db", DbKind::Memory)
                        .await
                        .unwrap();

                    // WHEN
                    let applied = apply(&machine, 2, db_add("alice")).await;

                    // THEN
                    assert_eq!(
                        applied,
                        Applied::Fault(vec![Resource::DbMeta(DbName::new("alice", "db"))])
                    );
                }

                #[tokio::test]
                async fn apply_on_a_prepared_state_should_be_equal_on_two_machines() {
                    // GIVEN
                    let states = [prepared().await, prepared().await];
                    let machines = [machine(&states[0]), machine(&states[1])];

                    // WHEN
                    let mut applied = [vec![], vec![]];
                    for (machine, applied) in machines.iter().zip(applied.iter_mut()) {
                        for (index, action) in (100..).zip(cases()) {
                            applied.push(apply(machine, index, action).await);
                        }
                    }

                    // THEN
                    assert_eq!(applied[0], applied[1]);
                    assert!(
                        applied[0]
                            .iter()
                            .all(|a| matches!(a, Applied::Ok(_) | Applied::Err(..))),
                        "{:?}",
                        applied[0]
                    );
                }

                #[tokio::test]
                async fn apply_should_wait_for_the_snapshot_of_its_db() {
                    // GIVEN
                    let state = prepared().await;
                    let machine = machine(&state);
                    let guard = machine
                        .lock(&DbName::new("alice", "mydb"))
                        .lock_owned()
                        .await;
                    let pending = {
                        let machine = machine.clone();
                        tokio::task::spawn_blocking(move || {
                            machine.apply(50, &exec("alice", "mydb"))
                        })
                    };

                    // WHEN
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    let waited = !pending.is_finished();
                    drop(guard);

                    // THEN
                    assert!(waited);
                    assert!(matches!(pending.await.unwrap(), Outcome::Done(Ok(_))));
                }
            }

            mod abandon {
                use super::*;

                const UNSTAMPED: &str = "the action faulted and its resources could not be stamped, it may still take effect when replayed";
                const ABANDONED: &str =
                    "storage error: the action faulted, its resources are accepted as they are";

                #[tokio::test]
                async fn abandon_of_a_partial_stamp_should_accept_it_and_fail() {
                    // GIVEN
                    let state = test_state().await;
                    let machine = machine(&state);
                    apply(&machine, 1, user_add("alice")).await;
                    state
                        .db_pool
                        .at(2)
                        .add_db("alice", "db", DbKind::Memory)
                        .await
                        .unwrap();

                    // WHEN
                    let abandoned = abandon(&machine, 2, db_add("alice")).await;

                    // THEN
                    assert_eq!(abandoned, Applied::Err(471, ABANDONED.to_string()));
                    assert_eq!(apply(&machine, 2, db_add("alice")).await, Applied::Skipped);
                    assert_eq!(state.server_db.db_count().await.unwrap(), 0);
                }

                #[tokio::test]
                async fn abandon_of_a_missing_resource_should_bury_it_and_fail() {
                    // GIVEN
                    let state = test_state().await;
                    let machine = machine(&state);
                    apply(&machine, 1, user_add("alice")).await;
                    state.platform.fs.set_io_error(
                        FsOp::CreateDir,
                        "/data/alice",
                        ErrorKind::PermissionDenied,
                    );

                    // WHEN
                    let abandoned = abandon(&machine, 2, db_add("alice")).await;

                    // THEN
                    state.platform.fs.clear_faults();
                    assert_eq!(abandoned, Applied::Err(471, ABANDONED.to_string()));
                    assert_eq!(apply(&machine, 2, db_add("alice")).await, Applied::Skipped);
                    assert_eq!(
                        apply(&machine, 3, db_add("alice")).await,
                        Applied::Ok(String::new())
                    );
                }

                #[tokio::test]
                async fn abandon_with_a_failing_stamp_should_fail_as_unknown() {
                    // GIVEN
                    let state = test_state().await;
                    let machine = machine(&state);
                    apply(&machine, 1, user_add("alice")).await;
                    state
                        .platform
                        .fs
                        .set_io_error(FsOp::Write, "/data", ErrorKind::Other);

                    // WHEN
                    let abandoned = abandon(&machine, 2, db_add("alice")).await;

                    // THEN
                    assert_eq!(abandoned, Applied::Err(520, UNSTAMPED.to_string()));
                }
            }

            mod stamp {
                use super::*;

                #[tokio::test]
                async fn stamp_should_be_the_higher_of_its_own_and_the_barrier() {
                    // GIVEN
                    let machine = machine(&test_state().await);
                    apply(&machine, 1, user_add("alice")).await;
                    apply(&machine, 2, RemoveAllTokens {}.into()).await;
                    apply(&machine, 3, user_add("bob")).await;

                    // WHEN
                    let stamps = blocking(&machine, |machine| {
                        ["alice", "bob"]
                            .map(|user| machine.stamp(&Resource::User(user.to_string())))
                    })
                    .await;

                    // THEN
                    assert_eq!(stamps, [Ok(2), Ok(3)]);
                }
            }

            mod snapshot {
                use super::*;

                #[tokio::test]
                async fn snapshot_with_failed_io_should_report_the_failure_and_allow_retry() {
                    // GIVEN
                    let state = source().await;
                    let machine = machine(&state);
                    let before = summary(&state).await;
                    let path = Path::new("/snapshot");
                    let faults = [
                        (FsOp::Open, "/snapshot"),
                        (FsOp::Open, "/snapshot.copy"),
                        (FsOp::Metadata, "/snapshot.copy"),
                        (FsOp::Read, "/snapshot.copy"),
                        (FsOp::Remove, "/snapshot.copy"),
                        (FsOp::Write, "/snapshot"),
                        (FsOp::SyncAll, "/snapshot"),
                    ];

                    for (operation, file) in faults {
                        // WHEN
                        state.platform.fs.set_io_error(
                            operation,
                            file,
                            ErrorKind::PermissionDenied,
                        );
                        let error = machine.snapshot_async(path).await.unwrap_err();
                        state.platform.fs.clear_faults();

                        // THEN
                        assert!(!error.is_deterministic(), "{operation:?} {file}: {error:?}");
                        assert_eq!(summary(&state).await, before);
                        machine.snapshot_async(path).await.unwrap();
                        assert!(!state.platform.fs.exists("/snapshot.copy").unwrap());
                    }
                }

                #[tokio::test]
                async fn snapshot_should_install_the_same_state_on_another_node() {
                    // GIVEN
                    let (source, target) = (source().await, other().await);
                    blocking(&machine(&source), |m| m.snapshot(Path::new("/snapshot")))
                        .await
                        .unwrap();
                    transfer(&source, &target, "/snapshot");

                    // WHEN
                    let installed =
                        blocking(&machine(&target), |m| m.install(Path::new("/snapshot"))).await;

                    // THEN
                    assert_eq!(installed, Ok(()));
                    assert_eq!(summary(&target).await, summary(&source).await);
                    let file = DbName::new("alice", "file");
                    assert_eq!(target.db_pool.db_stamp(&file).await.unwrap(), Some(21));
                    assert!(!target.platform.fs.exists("/data/.install").unwrap());
                    assert!(!target.platform.fs.exists("/data/eve/db").unwrap());
                    assert!(!source.platform.fs.exists("/snapshot.copy").unwrap());
                }

                #[tokio::test]
                async fn snapshot_of_an_unopenable_db_should_install_it_unavailable_on_another_node()
                 {
                    // GIVEN
                    let (source, target) = (source().await, other().await);
                    let file = DbName::new("alice", "file");
                    set_unopenable(&source, &file).await;

                    // WHEN
                    blocking(&machine(&source), |m| m.snapshot(Path::new("/snapshot")))
                        .await
                        .unwrap();

                    // THEN
                    transfer(&source, &target, "/snapshot");
                    blocking(&machine(&target), |m| m.install(Path::new("/snapshot")))
                        .await
                        .unwrap();
                    assert_eq!(target.db_pool.db_stamp(&file).await.unwrap(), None);
                    assert!(target.db_pool.names().await.contains(&file));
                    assert_eq!(
                        target.platform.fs.read("/data/alice/file").unwrap(),
                        b"garbage"
                    );
                }

                #[tokio::test]
                async fn snapshot_of_an_unavailable_db_should_reopen_it() {
                    // GIVEN
                    let (source, target) = (source().await, other().await);
                    let file = DbName::new("alice", "file");
                    set_unavailable(&source, &file).await;

                    // WHEN
                    blocking(&machine(&source), |m| m.snapshot(Path::new("/snapshot")))
                        .await
                        .unwrap();

                    // THEN
                    transfer(&source, &target, "/snapshot");
                    blocking(&machine(&target), |m| m.install(Path::new("/snapshot")))
                        .await
                        .unwrap();
                    assert_eq!(summary(&target).await, summary(&source).await);
                    assert_eq!(target.db_pool.db_stamp(&file).await.unwrap(), Some(21));
                }

                #[tokio::test]
                async fn snapshot_of_an_unavailable_db_with_unreadable_files_should_fail_as_a_fault_and_allow_retry()
                 {
                    // GIVEN
                    let state = source().await;
                    let machine = machine(&state);
                    let file = DbName::new("alice", "file");
                    set_unavailable(&state, &file).await;
                    state.platform.fs.set_io_error(
                        FsOp::Open,
                        "/data/alice/file",
                        ErrorKind::PermissionDenied,
                    );

                    // WHEN
                    let error = machine
                        .snapshot_async(Path::new("/snapshot"))
                        .await
                        .unwrap_err();
                    state.platform.fs.clear_faults();

                    // THEN
                    assert!(!error.is_deterministic(), "{error:?}");
                    machine
                        .snapshot_async(Path::new("/snapshot"))
                        .await
                        .unwrap();
                    assert_eq!(state.db_pool.db_stamp(&file).await.unwrap(), Some(21));
                }

                #[tokio::test]
                async fn snapshot_with_entries_applied_after_it_should_converge_by_replaying_them()
                {
                    // GIVEN
                    let (source, target) = (prepared().await, other().await);
                    let mut before = cases();
                    let after = before.split_off(before.len() / 2);
                    run(&source, 100, before.clone()).await;
                    blocking(&machine(&source), |m| m.snapshot(Path::new("/snapshot")))
                        .await
                        .unwrap();
                    run(&source, 100 + before.len() as u64, after).await;
                    transfer(&source, &target, "/snapshot");

                    // WHEN
                    blocking(&machine(&target), |m| m.install(Path::new("/snapshot")))
                        .await
                        .unwrap();
                    run(&target, 100, cases()).await;

                    // THEN
                    assert_eq!(summary(&target).await, summary(&source).await);
                }
            }

            mod install {
                use super::*;

                #[tokio::test]
                async fn install_with_failed_staging_io_should_keep_the_state_and_allow_retry() {
                    // GIVEN
                    let (source, target) = (source().await, other().await);
                    let path = Path::new("/snapshot");
                    machine(&source).snapshot_async(path).await.unwrap();
                    transfer(&source, &target, "/snapshot");
                    let machine = machine(&target);
                    let before = summary(&target).await;

                    target.platform.fs.create_dir_all("/data/.install").unwrap();
                    target.platform.fs.set_io_error(
                        FsOp::Remove,
                        "/data/.install",
                        ErrorKind::PermissionDenied,
                    );
                    let error = machine.install_async(path).await.unwrap_err();
                    target.platform.fs.clear_faults();
                    assert!(!error.is_deterministic());
                    assert_eq!(summary(&target).await, before);
                    assert!(target.platform.fs.exists("/data/.install").unwrap());

                    for (operation, file) in [
                        (FsOp::CreateDir, "/data/.install"),
                        (FsOp::Open, "/snapshot"),
                        (FsOp::Open, "/data/.install/agdb_server.agdb"),
                        (FsOp::SyncAll, "/data/.install/agdb_server.agdb"),
                    ] {
                        // WHEN
                        target.platform.fs.set_io_error(
                            operation,
                            file,
                            ErrorKind::PermissionDenied,
                        );
                        let error = machine.install_async(path).await.unwrap_err();
                        target.platform.fs.clear_faults();

                        // THEN
                        assert!(!error.is_deterministic(), "{operation:?} {file}: {error:?}");
                        assert_eq!(summary(&target).await, before);
                        assert!(!target.platform.fs.exists("/data/.install").unwrap());
                    }

                    // WHEN
                    machine.install_async(path).await.unwrap();

                    // THEN
                    assert_eq!(summary(&target).await, summary(&source).await);
                }

                #[tokio::test]
                async fn install_of_a_broken_snapshot_should_keep_the_state() {
                    // GIVEN
                    let (source, target) = (source().await, other().await);
                    blocking(&machine(&source), |m| m.snapshot(Path::new("/snapshot")))
                        .await
                        .unwrap();
                    let data = source.platform.fs.read("/snapshot").unwrap();
                    let mut unknown = data[..8].to_vec();
                    unknown.extend(7_u64.to_le_bytes());
                    let db = [&data[..8], DB.to_le_bytes().as_slice()].concat();
                    let invalid_name = [&db[..], 0_u64.to_le_bytes().as_slice()].concat();
                    let mut missing_contents = Writer::new(Vec::new()).unwrap();
                    missing_contents.u64(DB).unwrap();
                    missing_contents
                        .bytes(&DbName::new("alice", "mydb").serialize())
                        .unwrap();
                    let broken = [
                        data[..8].to_vec(),
                        db,
                        invalid_name,
                        missing_contents.finish().unwrap(),
                        data[..data.len() - 9].to_vec(),
                        unknown,
                        [&data[..8], &END.to_le_bytes()].concat(),
                    ];
                    let before = summary(&target).await;

                    for broken in broken {
                        target.platform.fs.write("/snapshot", broken).unwrap();

                        // WHEN
                        let installed =
                            blocking(&machine(&target), |m| m.install(Path::new("/snapshot")))
                                .await;

                        // THEN
                        assert!(installed.is_err());
                        assert_eq!(summary(&target).await, before);
                        assert!(!target.platform.fs.exists("/data/.install").unwrap());
                    }
                }

                #[tokio::test]
                async fn install_with_failed_cleanup_or_publication_should_report_the_storage_error()
                 {
                    // GIVEN
                    let source = source().await;
                    let path = Path::new("/snapshot");
                    machine(&source).snapshot_async(path).await.unwrap();

                    for (operation, file) in [
                        (FsOp::Remove, "/data/.install"),
                        (FsOp::Metadata, "/data/eve/db"),
                        (FsOp::Open, "/data/agdb_server.replacing"),
                    ] {
                        let target = other().await;
                        transfer(&source, &target, "/snapshot");
                        let machine = machine(&target);

                        // WHEN
                        target.platform.fs.set_io_error(
                            operation,
                            file,
                            ErrorKind::PermissionDenied,
                        );
                        let error = machine.install_async(path).await.expect_err(file);
                        target.platform.fs.clear_faults();

                        // THEN
                        assert!(!error.is_deterministic(), "{operation:?} {file}: {error:?}");
                        machine.install_async(path).await.unwrap();
                        assert_eq!(summary(&target).await, summary(&source).await);
                        assert!(!target.platform.fs.exists("/data/.install").unwrap());
                    }
                }

                #[tokio::test]
                async fn install_with_failed_reopen_or_database_install_should_allow_retry() {
                    // GIVEN
                    let source = source().await;
                    let path = Path::new("/snapshot");
                    machine(&source).snapshot_async(path).await.unwrap();
                    let target = other().await;
                    transfer(&source, &target, "/snapshot");
                    let machine = machine(&target);

                    // WHEN
                    let (result, failed) = fail_query_after(0, machine.install_async(path)).await;

                    // THEN
                    assert!(failed);
                    assert!(!result.unwrap_err().is_deterministic());
                    assert!(!target.platform.fs.exists("/data/.install").unwrap());

                    // WHEN
                    target.platform.fs.set_io_error(
                        FsOp::CreateDir,
                        "/data/alice/backups/.swap",
                        ErrorKind::PermissionDenied,
                    );
                    let error = machine.install_async(path).await.unwrap_err();
                    target.platform.fs.clear_faults();

                    // THEN
                    assert!(!error.is_deterministic());
                    machine.install_async(path).await.unwrap();
                    assert_eq!(summary(&target).await, summary(&source).await);
                    assert!(!target.platform.fs.exists("/data/.install").unwrap());
                }
            }

            mod snapshot_resource {
                use super::*;

                #[tokio::test]
                async fn snapshot_resource_with_failed_copy_or_output_io_should_allow_retry() {
                    // GIVEN
                    let state = prepared().await;
                    let machine = machine(&state);
                    let path = Path::new("/resource");
                    let user = Resource::User("alice".into());
                    let db = Resource::Db(DbName::new("alice", "mydb"));

                    for (resource, op, file) in [
                        (&user, FsOp::Open, "/resource"),
                        (&user, FsOp::Write, "/resource"),
                        (&db, FsOp::Open, "/resource.copy"),
                    ] {
                        // WHEN
                        state
                            .platform
                            .fs
                            .set_io_error(op, file, ErrorKind::PermissionDenied);
                        let error = machine
                            .snapshot_resource_async(resource, path)
                            .await
                            .unwrap_err();
                        state.platform.fs.clear_faults();

                        // THEN
                        assert!(!error.is_deterministic(), "{op:?} {file}: {error:?}");
                        assert!(
                            machine
                                .snapshot_resource_async(resource, path)
                                .await
                                .unwrap()
                                > 0
                        );
                    }
                }

                #[tokio::test]
                async fn snapshot_resource_with_failed_catalog_queries_should_allow_retry() {
                    // GIVEN
                    let state = prepared().await;
                    let machine = machine(&state);
                    let path = Path::new("/resource");

                    for resource in [
                        Resource::User("alice".into()),
                        Resource::DbMeta(DbName::new("alice", "mydb")),
                        Resource::Dashboard("alice".into(), "dash".into()),
                    ] {
                        for query in [0, 1] {
                            // WHEN
                            let (error, failed) = fail_query_after(
                                query,
                                machine.snapshot_resource_async(&resource, path),
                            )
                            .await;

                            // THEN
                            assert!(failed, "{resource:?} query {query}");
                            assert!(
                                error
                                    .unwrap_err()
                                    .description
                                    .contains("injected catalog query failure")
                            );
                        }
                        assert!(
                            machine
                                .snapshot_resource_async(&resource, path)
                                .await
                                .is_ok()
                        );
                    }
                }

                #[tokio::test]
                async fn snapshot_resource_with_a_large_dashboard_and_a_failed_write_should_allow_retry()
                 {
                    // GIVEN
                    let state = prepared().await;
                    run(
                        &state,
                        42,
                        vec![
                            DashboardSave {
                                owner: "alice".into(),
                                name: "dash".into(),
                                config: serde_json::json!({"value": "a".repeat(16_384)})
                                    .to_string(),
                                create: false,
                                updated: 1,
                            }
                            .into(),
                        ],
                    )
                    .await;
                    let resource = Resource::Dashboard("alice".into(), "dash".into());
                    let path = Path::new("/resource");
                    let machine = machine(&state);
                    state
                        .platform
                        .fs
                        .set_io_error(FsOp::Write, path, ErrorKind::StorageFull);

                    // WHEN
                    let error = machine
                        .snapshot_resource_async(&resource, path)
                        .await
                        .unwrap_err();
                    state.platform.fs.clear_faults();

                    // THEN
                    assert!(!error.is_deterministic());
                    assert_eq!(
                        machine
                            .snapshot_resource_async(&resource, path)
                            .await
                            .unwrap(),
                        42
                    );
                }

                async fn resync(
                    source: &ServerState<TestPlatform>,
                    target: &ServerState<TestPlatform>,
                    resources: Vec<Resource>,
                ) -> Vec<u64> {
                    let mut stamps = vec![];
                    for resource in resources {
                        let snapshot = resource.clone();
                        let stamp = blocking(&machine(source), move |m| {
                            m.snapshot_resource(&snapshot, Path::new("/resource"))
                        })
                        .await
                        .unwrap();
                        transfer(source, target, "/resource");
                        blocking(&machine(target), move |m| {
                            m.install_resource(&resource, Path::new("/resource"))
                        })
                        .await
                        .unwrap();
                        stamps.push(stamp);
                    }
                    stamps
                }

                fn all() -> Vec<Resource> {
                    let user = |name: &str| Resource::User(name.to_string());
                    let name = DbName::new("alice", "mydb");
                    let file = DbName::new("alice", "file");
                    vec![
                        user("alice"),
                        user("bob"),
                        user("carol"),
                        user("eve"),
                        Resource::DbMeta(name.clone()),
                        Resource::Db(name),
                        Resource::DbMeta(file.clone()),
                        Resource::Db(file),
                        Resource::DbMeta(DbName::new("eve", "db")),
                        Resource::Db(DbName::new("eve", "db")),
                        Resource::Dashboard("alice".to_string(), "dash".to_string()),
                        user("bob"),
                    ]
                }

                #[tokio::test]
                async fn snapshot_resource_should_install_the_same_resources_on_another_node() {
                    // GIVEN
                    let (source, target) = (source().await, other().await);

                    // WHEN
                    let stamps = resync(&source, &target, all()).await;

                    // THEN
                    assert_eq!(summary(&target).await, summary(&source).await);
                    assert_eq!(&stamps[..4], &[9, 23, 3, 0]);
                    assert!(!source.platform.fs.exists("/resource.copy").unwrap());
                    assert!(!target.platform.fs.exists("/data/.install").unwrap());
                }

                #[tokio::test]
                async fn snapshot_resource_of_an_unavailable_db_should_reopen_it() {
                    // GIVEN
                    let (source, target) = (source().await, other().await);
                    set_unavailable(&source, &DbName::new("alice", "file")).await;

                    // WHEN
                    let stamps = resync(&source, &target, all()).await;

                    // THEN
                    assert_eq!(summary(&target).await, summary(&source).await);
                    assert_eq!(stamps[7], 21);
                }

                #[tokio::test]
                async fn snapshot_resource_of_an_unavailable_db_with_unreadable_files_should_fail_as_a_fault_and_allow_retry()
                 {
                    // GIVEN
                    let state = source().await;
                    let machine = machine(&state);
                    let file = DbName::new("alice", "file");
                    let resource = Resource::Db(file.clone());
                    let path = Path::new("/resource");
                    set_unavailable(&state, &file).await;
                    state.platform.fs.set_io_error(
                        FsOp::Open,
                        "/data/alice/file",
                        ErrorKind::PermissionDenied,
                    );

                    // WHEN
                    let error = machine
                        .snapshot_resource_async(&resource, path)
                        .await
                        .unwrap_err();
                    state.platform.fs.clear_faults();

                    // THEN
                    assert!(!error.is_deterministic(), "{error:?}");
                    assert_eq!(
                        machine
                            .snapshot_resource_async(&resource, path)
                            .await
                            .unwrap(),
                        21
                    );
                }

                #[tokio::test]
                async fn snapshot_resource_of_an_unopenable_db_should_install_it_unavailable_with_its_stamp()
                 {
                    // GIVEN
                    let (source, target) = (source().await, source().await);
                    let file = DbName::new("alice", "file");
                    let resource = Resource::Db(file.clone());
                    set_unopenable(&source, &file).await;
                    accept(&source.server_db, &source.db_pool, &resource, 40)
                        .await
                        .unwrap();

                    // WHEN
                    let stamps = resync(&source, &target, vec![resource.clone()]).await;

                    // THEN
                    assert_eq!(stamps, vec![40]);
                    assert_eq!(
                        stamp(&target.server_db, &target.db_pool, &resource)
                            .await
                            .unwrap(),
                        40
                    );
                    assert_eq!(target.db_pool.db_stamp(&file).await.unwrap(), None);
                    assert_eq!(
                        target.platform.fs.read("/data/alice/file").unwrap(),
                        b"garbage"
                    );
                }

                #[tokio::test]
                async fn snapshot_resource_of_a_db_should_wait_for_its_lock() {
                    // GIVEN
                    let state = source().await;
                    let machine = machine(&state);
                    let file = DbName::new("alice", "file");
                    let lock = state.db_pool.db_lock(&file).lock_owned().await;
                    let snapshot = tokio::spawn({
                        let machine = machine.clone();
                        async move {
                            machine
                                .snapshot_resource_async(
                                    &Resource::Db(file),
                                    Path::new("/resource"),
                                )
                                .await
                        }
                    });
                    for _ in 0..10 {
                        tokio::task::yield_now().await;
                    }
                    assert!(!snapshot.is_finished());

                    // WHEN
                    drop(lock);

                    // THEN
                    assert_eq!(snapshot.await.unwrap().unwrap(), 21);
                }

                #[tokio::test]
                async fn snapshot_resource_of_a_removed_resource_should_carry_its_tombstone() {
                    // GIVEN
                    let (source, target) = (source().await, source().await);
                    run(
                        &source,
                        30,
                        vec![
                            DbDelete {
                                owner: "alice".to_string(),
                                db: "mydb".to_string(),
                            }
                            .into(),
                            DashboardRemove {
                                owner: "alice".to_string(),
                                name: "dash".to_string(),
                            }
                            .into(),
                        ],
                    )
                    .await;
                    let name = DbName::new("alice", "mydb");
                    let removed = vec![
                        Resource::Db(name.clone()),
                        Resource::DbMeta(name.clone()),
                        Resource::Dashboard("alice".to_string(), "dash".to_string()),
                        Resource::User("bob".to_string()),
                    ];

                    // WHEN
                    let stamps = resync(&source, &target, removed).await;

                    // THEN
                    assert_eq!(&stamps[..3], &[30, 30, 31]);
                    assert_eq!(summary(&target).await, summary(&source).await);
                    assert_eq!(
                        target.db_pool.names().await,
                        vec![DbName::new("alice", "file")]
                    );
                }
            }

            mod install_resource {
                use super::*;

                #[tokio::test]
                async fn install_resource_with_inaccessible_staging_should_report_the_error_and_allow_retry()
                 {
                    // GIVEN
                    let source = source().await;
                    let target = other().await;
                    let name = DbName::new("alice", "file");
                    let resource = Resource::Db(name.clone());
                    let path = Path::new("/resource");
                    let machine = machine(&target);
                    let missing = machine
                        .install_resource_async(&resource, path)
                        .await
                        .unwrap_err();
                    assert!(!missing.is_deterministic());
                    let stamp = super::machine(&source)
                        .snapshot_resource_async(&resource, path)
                        .await
                        .unwrap();
                    transfer(&source, &target, "/resource");
                    target.platform.fs.create_dir_all("/data/.install").unwrap();

                    for cleanup_before in [true, false] {
                        let error = Some(ErrorKind::PermissionDenied);
                        let faults = if cleanup_before {
                            [error, None]
                        } else {
                            [None, error]
                        };
                        target
                            .platform
                            .fs
                            .set_io_errors(FsOp::Remove, "/data/.install", faults);

                        // WHEN
                        let failed = machine
                            .install_resource_async(&resource, path)
                            .await
                            .unwrap_err();
                        target.platform.fs.clear_faults();

                        // THEN
                        assert!(!failed.is_deterministic());
                        assert!(target.platform.fs.exists("/data/.install").unwrap());
                    }

                    machine
                        .install_resource_async(&resource, path)
                        .await
                        .unwrap();
                    assert_eq!(target.db_pool.db_stamp(&name).await.unwrap(), Some(stamp));
                    assert!(!target.platform.fs.exists("/data/.install").unwrap());
                }

                #[tokio::test]
                async fn install_resource_of_a_removed_database_with_a_failed_purge_should_allow_retry()
                 {
                    // GIVEN
                    let source = test_state().await;
                    let target = prepared().await;
                    let name = DbName::new("alice", "mydb");
                    let resource = Resource::Db(name.clone());
                    source.server_db.set_tombstone(&resource, 42).await.unwrap();
                    let path = Path::new("/resource");
                    let stamp = machine(&source)
                        .snapshot_resource_async(&resource, path)
                        .await
                        .unwrap();
                    transfer(&source, &target, "/resource");
                    let machine = machine(&target);

                    // WHEN
                    target.platform.fs.set_io_error(
                        FsOp::Metadata,
                        "/data/alice/mydb",
                        ErrorKind::PermissionDenied,
                    );
                    let error = machine
                        .install_resource_async(&resource, path)
                        .await
                        .unwrap_err();
                    target.platform.fs.clear_faults();

                    // THEN
                    assert!(!error.is_deterministic());
                    assert_eq!(
                        target.server_db.tombstone(resource.clone()).await.unwrap(),
                        0
                    );
                    machine
                        .install_resource_async(&resource, path)
                        .await
                        .unwrap();
                    assert!(!target.db_pool.names().await.contains(&name));
                    assert_eq!(target.server_db.tombstone(resource).await.unwrap(), stamp);
                    assert_eq!(stamp, 42);
                }

                #[tokio::test]
                async fn install_resource_with_truncated_or_undecodable_metadata_should_keep_the_state()
                 {
                    // GIVEN
                    let state = source().await;
                    let machine = machine(&state);
                    let before = summary(&state).await;
                    let path = Path::new("/resource");
                    let mut archive = Writer::new(Vec::new()).unwrap();
                    archive.u64(42).unwrap();
                    let header = archive.finish().unwrap();
                    let mut undecodable = header.clone();
                    undecodable.extend_from_slice(&0_u64.to_le_bytes());

                    for resource in [
                        Resource::User("alice".into()),
                        Resource::DbMeta(DbName::new("alice", "mydb")),
                        Resource::Dashboard("alice".into(), "dash".into()),
                    ] {
                        for data in [&header[..], &undecodable[..]] {
                            // WHEN
                            state.platform.fs.write(path, data).unwrap();
                            let error = machine
                                .install_resource_async(&resource, path)
                                .await
                                .unwrap_err();

                            // THEN
                            assert!(!error.is_deterministic(), "{resource:?}: {error:?}");
                            assert_eq!(summary(&state).await, before);
                        }
                    }
                }

                #[tokio::test]
                async fn install_resource_of_a_broken_file_should_fail() {
                    // GIVEN
                    let target = prepared().await;
                    target.platform.fs.write("/resource", b"agdbsnp1").unwrap();
                    let mut truncated = Writer::new(Vec::new()).unwrap();
                    truncated.u64(42).unwrap();
                    target
                        .platform
                        .fs
                        .write("/truncated", truncated.finish().unwrap())
                        .unwrap();
                    let mut record = b"agdbsnp1".to_vec();
                    record.extend(5_u64.to_le_bytes());
                    record.extend(1_u64.to_le_bytes());
                    record.push(9);
                    target.platform.fs.write("/record", record).unwrap();

                    // WHEN
                    let db = blocking(&machine(&target), |m| {
                        m.install_resource(
                            &Resource::Db(DbName::new("alice", "mydb")),
                            Path::new("/resource"),
                        )
                    })
                    .await;
                    let user = blocking(&machine(&target), |m| {
                        m.install_resource(
                            &Resource::User("alice".to_string()),
                            Path::new("/record"),
                        )
                    })
                    .await;
                    let short_db = machine(&target)
                        .install_resource_async(
                            &Resource::Db(DbName::new("alice", "mydb")),
                            Path::new("/truncated"),
                        )
                        .await
                        .unwrap_err();

                    // THEN
                    assert_eq!(
                        db,
                        Err(MachineError(
                            "storage error: snapshot truncated".to_string()
                        ))
                    );
                    assert!(short_db.description.contains("snapshot truncated"));
                    assert_eq!(
                        user,
                        Err(MachineError(
                            "storage error: invalid snapshot record".to_string()
                        ))
                    );
                }
            }
        }
    }
}
