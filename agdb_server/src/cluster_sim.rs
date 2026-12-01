use crate::raft::Storage as _;
use crate::resync::test_cluster::output;
use crate::server_state::ServerState;
use agdb_api::config_impl::ConfigImpl;
use agplatform::Clock;
use agplatform::Fs as _;
use agplatform::HttpRequest;
use agplatform::Request as _;
use agplatform::RequestOutput;
use agplatform::TestClock;
use agplatform::TransportErrorKind;
use agplatform::interceptor::BoxFuture;
use agplatform::interceptor::Interceptor;
use agplatform::interceptor::Next;
use agplatform::test_platform::TestPlatform;
use axum::Router;
use axum::body::Body;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

pub(crate) type Node = ServerState<TestPlatform>;

pub(crate) const STEP: Duration = Duration::from_millis(10);
// WHY: a step waits for the nodes to catch up so a slow machine does not look like a silent leader.
const SETTLE: Duration = Duration::from_millis(200);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Links {
    cut: HashSet<(usize, usize)>,
    blackhole: HashSet<(usize, usize)>,
    delay: HashMap<(usize, usize), Duration>,
}

#[derive(Default)]
struct Net {
    hosts: Vec<String>,
    routers: Mutex<Vec<Option<Router>>>,
    links: Mutex<Links>,
    step: AtomicU64,
    next_flight: AtomicU64,
    flights: Mutex<HashMap<u64, u64>>,
    delivered: Mutex<Vec<String>>,
    clusters: Mutex<Vec<Option<crate::cluster::Cluster<TestPlatform>>>>,
}

struct Flight<'a> {
    net: &'a Net,
    id: u64,
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        self.net.flights.lock().unwrap().remove(&self.id);
    }
}

impl Net {
    fn reachable(&self, from: usize, to: usize) -> bool {
        !self.links.lock().unwrap().cut.contains(&(from, to))
    }

    // WHY: a lost packet is not refused, the request hangs until its timeout.
    async fn transfer(&self, from: usize, to: usize, clock: &TestClock, timeout: Duration) -> bool {
        let (blackhole, delay) = {
            let links = self.links.lock().unwrap();
            (
                links.blackhole.contains(&(from, to)),
                links.delay.get(&(from, to)).copied(),
            )
        };

        if blackhole {
            clock.sleep(timeout).await;
            return false;
        }

        if let Some(delay) = delay {
            clock.sleep(delay).await;
        }

        self.reachable(from, to)
    }

    fn flight(&self) -> Flight<'_> {
        let id = self.next_flight.fetch_add(1, Ordering::Relaxed);
        self.flights
            .lock()
            .unwrap()
            .insert(id, self.step.load(Ordering::Relaxed));
        Flight { net: self, id }
    }

    fn landed(&self) -> bool {
        let step = self.step.load(Ordering::Relaxed);
        !self.flights.lock().unwrap().values().any(|s| *s == step)
    }

    // WHY: `None` is a request that never arrived or whose response was lost, the caller sees a transport error.
    async fn deliver(
        &self,
        from: usize,
        request: &HttpRequest,
        clock: &TestClock,
    ) -> Option<RequestOutput> {
        let url = request.url();
        let host = format!("{}:{}", url.host_str()?, url.port_or_known_default()?);
        let to = self.hosts.iter().position(|h| *h == host)?;

        if !self.reachable(from, to) {
            return None;
        }

        let mut router = self.routers.lock().unwrap()[to].clone()?;
        let mut builder = axum::http::Request::builder()
            .method(request.method().clone())
            .uri(match url.query() {
                Some(query) => format!("{}?{query}", url.path()),
                None => url.path().to_string(),
            });

        for (name, value) in request.headers() {
            builder = builder.header(name, value);
        }

        let sent = self.step.load(Ordering::Relaxed);
        let route = format!(
            "{} {} {from}->{to}{}",
            request.method(),
            url.path(),
            request
                .body()
                .and_then(|body| crate::wire::decode::<
                    crate::raft::Request<crate::action::ClusterAction>,
                >(body)
                .ok())
                .map(|r| format!(" {}", r.summary()))
                .unwrap_or_default()
        );
        self.delivered
            .lock()
            .unwrap()
            .push(format!("{route} @{sent}"));
        let body = Body::from(request.body().map(<[u8]>::to_vec).unwrap_or_default());
        let request_timeout = request.timeout().unwrap_or(REQUEST_TIMEOUT);
        let _flight = self.flight();
        let call = async {
            if !self.transfer(from, to, clock, request_timeout).await {
                return None;
            }

            let response = tower::Service::call(&mut router, builder.body(body).ok()?)
                .await
                .ok()?;
            let response = output(response).await;
            self.transfer(to, from, clock, request_timeout)
                .await
                .then_some(response)
        };
        let response = tokio::select! {
            response = call => response,
            _ = clock.sleep(request_timeout) => None,
        };
        self.delivered.lock().unwrap().push(format!(
            "= {} {route} @{sent}..{}",
            response.as_ref().map_or("lost".to_string(), |r| format!(
                "{}{}",
                r.status,
                crate::wire::decode::<crate::raft::Response>(&r.body)
                    .map(|r| format!(" {:?}", r.result))
                    .unwrap_or_default()
            )),
            self.step.load(Ordering::Relaxed)
        ));

        response
    }
}

struct Route {
    from: usize,
    net: Arc<Net>,
    clock: TestClock,
}

impl Interceptor<HttpRequest> for Route {
    fn handle<'a>(
        &'a self,
        mut next: Next<'a, HttpRequest>,
    ) -> BoxFuture<'a, agplatform::Result<RequestOutput>> {
        Box::pin(async move {
            let delivered = self
                .net
                .deliver(self.from, next.run().subject(), &self.clock)
                .await;

            if let Some(output) = delivered {
                next.set_replay_output(output);
            }

            next.forward().await
        })
    }
}

struct Running {
    state: Node,
    shutdown: broadcast::Sender<()>,
    task: JoinHandle<()>,
}

pub(crate) struct SimNode {
    pub(crate) platform: Arc<TestPlatform>,
    config: crate::config::Config,
    running: Option<Running>,
}

impl SimNode {
    pub(crate) fn state(&self) -> &Node {
        &self.running.as_ref().expect("the node is stopped").state
    }

    pub(crate) fn is_running(&self) -> bool {
        self.running.is_some()
    }
}

pub(crate) struct Sim {
    pub(crate) clock: TestClock,
    pub(crate) nodes: Vec<SimNode>,
    net: Arc<Net>,
    history: Mutex<Vec<Vec<View>>>,
}

pub(crate) type View = Option<(u64, Option<u64>)>;

impl Drop for Sim {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let name = std::thread::current()
                .name()
                .unwrap_or("sim")
                .replace("::", "_");
            let _ = std::fs::write(
                std::env::temp_dir().join(format!("{name}.trace")),
                format!("{}\n{}", self.positions(), self.trace(usize::MAX)),
            );
        }
    }
}

impl Sim {
    pub(crate) async fn with(n: usize, config: impl Fn(&mut ConfigImpl)) -> Self {
        let clock = TestClock::new();
        let addresses: Vec<String> = (0..n).map(|i| format!("http://node{i}:3000")).collect();
        let net = Arc::new(Net {
            hosts: (0..n).map(|i| format!("node{i}:3000")).collect(),
            routers: Mutex::new(vec![None; n]),
            clusters: Mutex::new(vec![None; n]),
            ..Default::default()
        });
        let mut nodes = Vec::new();

        for (index, address) in addresses.iter().enumerate() {
            let platform =
                Arc::new(agplatform::test_platform::test_platform().with_clock(clock.clone()));
            platform
                .request
                .set_transport_error("http://", TransportErrorKind::Connect);
            platform.request.add_interceptor(Route {
                from: index,
                net: net.clone(),
                clock: clock.clone(),
            });
            let mut node_config = ConfigImpl {
                address: address.clone(),
                data_dir: "/data".to_string(),
                cluster: addresses.clone(),
                cluster_node_id: index,
                ..crate::config::default_config()
            };
            config(&mut node_config);
            nodes.push(SimNode {
                platform,
                config: Arc::new(node_config),
                running: None,
            });
        }

        let mut sim = Self {
            clock,
            nodes,
            net,
            history: Mutex::default(),
        };

        for index in 0..n {
            sim.start(index).await;
        }

        sim
    }

    pub(crate) async fn new(n: usize) -> Self {
        Self::with(n, |_| {}).await
    }

    pub(crate) fn node(&self, index: usize) -> &Node {
        self.nodes[index].state()
    }

    pub(crate) async fn start(&mut self, index: usize) {
        let node = &mut self.nodes[index];
        let data_dir = std::path::Path::new(&node.config.data_dir);
        crate::resync::recover_snapshot_install(
            agplatform::Platform::fs(node.platform.as_ref()),
            data_dir,
        )
        .unwrap();
        crate::resync::remove_resync_temp_dirs(
            agplatform::Platform::fs(node.platform.as_ref()),
            data_dir,
        )
        .unwrap();
        let state =
            crate::server_state::test_state_on(node.platform.clone(), node.config.clone()).await;
        let router = crate::app::router(
            state.cluster.clone(),
            state.config.clone(),
            state.db_pool.clone(),
            state.server_db.clone(),
            state.shutdown_sender.clone(),
            state.platform.clone(),
        )
        .unwrap();
        let shutdown = state.shutdown_sender.clone();
        let task = tokio::spawn(crate::cluster::start_with_shutdown(
            state.cluster.clone(),
            state.config.clone(),
            shutdown.subscribe(),
        ));
        self.net.routers.lock().unwrap()[index] = Some(router);
        self.net.clusters.lock().unwrap()[index] = Some(state.cluster.clone());
        node.running = Some(Running {
            state,
            shutdown,
            task,
        });
    }

    pub(crate) async fn stop(&mut self, index: usize) {
        self.net.routers.lock().unwrap()[index] = None;
        self.net.clusters.lock().unwrap()[index] = None;
        let running = self.nodes[index]
            .running
            .take()
            .expect("the node is stopped");
        let _ = running.shutdown.send(());
        let task = running.task;
        self.until(|_| task.is_finished()).await;
        // WHY: the tasks of the stopped server may outlive it, they must not touch the files of the next one.
        let stopped = format!("/stopped{}", self.net.step.load(Ordering::Relaxed));
        let platform = &self.nodes[index].platform;
        agplatform::Platform::fs(platform.as_ref())
            .create_dir_all(&stopped)
            .unwrap();
        running
            .state
            .cluster
            .storage
            .close_handles(std::path::Path::new(&stopped))
            .await
            .unwrap();
    }

    pub(crate) async fn crash(&mut self, index: usize) {
        self.stop(index).await;
        self.nodes[index].platform.fs.crash();
    }

    pub(crate) fn partition(&self, group: &[usize]) {
        let mut links = self.net.links.lock().unwrap();

        for a in group {
            for b in (0..self.nodes.len()).filter(|b| !group.contains(b)) {
                links.cut.insert((*a, b));
                links.cut.insert((b, *a));
            }
        }
    }

    pub(crate) fn cut(&self, from: usize, to: usize) {
        self.net.links.lock().unwrap().cut.insert((from, to));
    }

    pub(crate) fn blackhole(&self, group: &[usize]) {
        let mut links = self.net.links.lock().unwrap();

        for a in group {
            for b in (0..self.nodes.len()).filter(|b| !group.contains(b)) {
                links.blackhole.insert((*a, b));
                links.blackhole.insert((b, *a));
            }
        }
    }

    pub(crate) fn delay_all(&self, delay: Duration) {
        let mut links = self.net.links.lock().unwrap();

        for a in 0..self.nodes.len() {
            for b in (0..self.nodes.len()).filter(|b| *b != a) {
                links.delay.insert((a, b), delay);
            }
        }
    }

    pub(crate) fn heal(&self) {
        let mut links = self.net.links.lock().unwrap();
        links.cut.clear();
        links.blackhole.clear();
        links.delay.clear();
    }

    fn settled(&self, now: Instant) -> bool {
        self.nodes.iter().filter(|n| n.is_running()).all(|n| {
            let cluster = &n.state().cluster;
            cluster.resync.load(Ordering::Relaxed) || cluster.raft().processed() >= now
        }) && self.net.landed()
    }

    async fn step(&self) {
        self.clock.advance(STEP);
        self.net.step.fetch_add(1, Ordering::Relaxed);
        let now = self.clock.instant();
        let started = std::time::Instant::now();
        tokio::task::yield_now().await;

        while !self.settled(now) && started.elapsed() < SETTLE {
            tokio::time::sleep(Duration::from_micros(200)).await;
        }

        let views = self.views();
        self.history.lock().unwrap().push(views);
    }

    pub(crate) fn watch(&self) -> Vec<View> {
        self.history.lock().unwrap().clear();
        self.views()
    }

    pub(crate) fn history(&self) -> Vec<Vec<View>> {
        self.history.lock().unwrap().clone()
    }

    pub(crate) async fn advance(&self, duration: Duration) {
        for _ in 0..duration.as_millis() / STEP.as_millis() {
            self.step().await;
        }
    }

    #[track_caller]
    pub(crate) fn until(&self, mut done: impl FnMut(&Self) -> bool) -> impl Future<Output = ()> {
        let caller = std::panic::Location::caller();

        async move {
            for _ in 0..60_000 {
                if done(self) {
                    return;
                }
                self.step().await;
            }
            panic!("timed out waiting at {caller}");
        }
    }

    pub(crate) fn leader_handle(
        &self,
    ) -> impl Fn() -> Option<crate::cluster::Cluster<TestPlatform>> + Send + 'static {
        let net = self.net.clone();

        move || {
            net.clusters
                .lock()
                .unwrap()
                .iter()
                .flatten()
                .find(|c| c.raft().leader() == Some(c.index as u64))
                .cloned()
        }
    }

    pub(crate) fn positions(&self) -> String {
        self.nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                let cluster = &n.running.as_ref()?.state.cluster;
                Some(format!(
                    "node {i}: index {} term {} commit {} executed {}",
                    cluster.storage.log_index(),
                    cluster.storage.log_term(),
                    cluster.storage.log_commit(),
                    cluster.executed.borrow().prefix()
                ))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(crate) fn trace(&self, last: usize) -> String {
        let delivered = self.net.delivered.lock().unwrap();
        delivered[delivered.len().saturating_sub(last)..].join("\n")
    }

    pub(crate) fn mark(&self) -> usize {
        self.net.delivered.lock().unwrap().len()
    }

    pub(crate) fn requests_since(&self, mark: usize, pattern: &str) -> usize {
        self.net.delivered.lock().unwrap()[mark..]
            .iter()
            .filter(|r| r.starts_with(pattern))
            .count()
    }

    pub(crate) fn requests(&self, pattern: &str) -> usize {
        self.net
            .delivered
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.contains(pattern))
            .count()
    }

    pub(crate) fn executed(&self) -> Vec<u64> {
        self.nodes
            .iter()
            .filter(|n| n.is_running())
            .map(|n| n.state().cluster.executed.borrow().prefix())
            .collect()
    }

    pub(crate) fn executed_all(&self) -> bool {
        self.nodes.iter().filter(|n| n.is_running()).all(|n| {
            let cluster = &n.state().cluster;
            cluster.executed.borrow().prefix() >= cluster.storage.log_commit()
        })
    }

    pub(crate) fn views(&self) -> Vec<View> {
        self.nodes
            .iter()
            .map(|n| {
                n.running.as_ref().map(|r| {
                    let raft = r.state.cluster.raft();
                    (raft.term(), raft.leader())
                })
            })
            .collect()
    }

    pub(crate) fn leader(&self) -> Option<usize> {
        let views: Vec<_> = self.views().into_iter().flatten().collect();
        let first = views.first()?;
        let leader = first.1?;

        (views.iter().all(|view| view == first) && self.nodes[leader as usize].is_running())
            .then_some(leader as usize)
    }

    pub(crate) async fn wait_for_leader(&self) -> usize {
        self.until(|sim| sim.leader().is_some()).await;
        self.leader().unwrap()
    }

    pub(crate) async fn shutdown(mut self) {
        for index in 0..self.nodes.len() {
            if self.nodes[index].is_running() {
                self.stop(index).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::db_add::DbAdd;
    use crate::action::db_exec::DbExec;
    use crate::resync::test_cluster::hold_cluster_log;
    use agdb::QueryBuilder;
    use agdb_api::DbKind;
    use agdb_api::Queries;
    use axum::http::StatusCode;
    use std::sync::atomic::AtomicBool;

    const MINUTE: Duration = Duration::from_secs(60);
    const TERM: Duration = Duration::from_millis(3000);

    struct Load {
        stop: Arc<AtomicBool>,
        task: JoinHandle<u64>,
    }

    impl Load {
        fn start(sim: &Sim) -> Self {
            let leader = sim.leader_handle();
            let clock = sim.clock.clone();
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let task = tokio::spawn(async move {
                let mut done = 0;

                while !stopped.load(Ordering::Relaxed) {
                    if let Some(leader) = leader() {
                        // WHY: a client gives up on a write that does not finish, e.g. on a leader that stopped.
                        tokio::select! {
                            result = leader.exec(insert()) => done += u64::from(result.is_ok()),
                            _ = clock.sleep(TERM * 5) => {}
                        }
                    }

                    tokio::time::sleep(Duration::from_millis(1)).await;
                }

                done
            });

            Self { stop, task }
        }

        async fn stop(self, sim: &Sim) -> u64 {
            self.stop.store(true, Ordering::Relaxed);
            let task = self.task;
            sim.until(|_| task.is_finished()).await;
            task.await.unwrap()
        }
    }

    fn insert() -> DbExec {
        DbExec {
            user: "admin".to_string(),
            owner: "admin".to_string(),
            db: "db".to_string(),
            queries: Queries(vec![QueryBuilder::insert().nodes().count(1).query().into()]),
        }
    }

    async fn cluster(n: usize) -> (Sim, usize) {
        cluster_with(n, |_| {}).await
    }

    async fn cluster_with(n: usize, config: impl Fn(&mut ConfigImpl)) -> (Sim, usize) {
        let sim = Sim::with(n, config).await;
        let leader = sim.wait_for_leader().await;
        let cluster = sim.node(leader).cluster.clone();
        let added = tokio::spawn(async move {
            cluster
                .exec(DbAdd {
                    owner: "admin".to_string(),
                    db: "db".to_string(),
                    db_type: DbKind::Mapped,
                })
                .await
        });
        sim.until(|_| added.is_finished()).await;
        added.await.unwrap().unwrap();
        converged(&sim).await;
        (sim, leader)
    }

    async fn counts(sim: &Sim) -> Vec<Option<u64>> {
        let mut counts = Vec::new();

        for node in &sim.nodes {
            counts.push(match &node.running {
                Some(running) => running
                    .state
                    .db_pool
                    .exec(
                        "admin",
                        "db",
                        Queries(vec![QueryBuilder::select().node_count().query().into()]),
                    )
                    .await
                    .ok()
                    .map(|results| results[0].result),
                None => None,
            });
        }

        counts
    }

    async fn converged(sim: &Sim) -> u64 {
        let mut executed = sim.executed();
        let mut progressed = Instant::now();
        let mut steps = 0;

        while steps < 6_000 {
            let counts = counts(sim).await;
            let running = sim.nodes.iter().filter(|n| n.is_running()).count();
            let first = counts.iter().flatten().next().copied();
            let same = counts.iter().flatten().count() == running
                && counts.iter().flatten().all(|c| Some(*c) == first);

            if same && sim.executed_all() {
                return counts.into_iter().flatten().next().unwrap();
            }

            let now = sim.executed();

            if now != executed {
                executed = now;
                progressed = Instant::now();
            }

            // WHY: executing costs CPU not time, a loaded machine must not run the clock past it.
            if !sim.executed_all() && progressed.elapsed() < SETTLE * 3 {
                tokio::time::sleep(STEP).await;
            } else {
                steps += 1;
                sim.step().await;
            }
        }

        panic!(
            "the cluster did not converge: {:?} {:?}\n{}\n{}",
            counts(sim).await,
            sim.views(),
            sim.positions(),
            sim.trace(200)
        );
    }

    fn appends_sent_again(sim: &Sim, mark: usize, from: usize, to: usize) -> Vec<String> {
        let prefix = format!("POST /api/v1/cluster {from}->{to} Append(");
        let mut sent = 0;
        sim.net.delivered.lock().unwrap()[mark..]
            .iter()
            .filter(|request| request.starts_with(&prefix))
            .filter(|request| {
                let entries = request[prefix.len()..]
                    .split(')')
                    .next()
                    .and_then(|n| n.parse::<u64>().ok());
                let last = request
                    .split(" log ")
                    .nth(1)
                    .and_then(|log| log.split('/').next())
                    .and_then(|i| i.parse::<u64>().ok());
                let (Some(entries), Some(last)) = (entries, last) else {
                    return false;
                };
                let again = sent > 0 && last + 1 - entries <= sent;
                sent = sent.max(last);
                again
            })
            .cloned()
            .collect()
    }

    #[track_caller]
    fn assert_stable(sim: &Sim, views: &[View], faulted: &[usize]) {
        for (step, sample) in sim.history().iter().enumerate() {
            for (index, (before, now)) in views.iter().zip(sample).enumerate() {
                if !faulted.contains(&index)
                    && let (Some(before), Some(now)) = (before, now)
                {
                    assert_eq!(
                        before, now,
                        "node {index} changed its view at step {step}: {views:?} -> {sample:?}"
                    );
                }
            }
        }

        for (index, (before, now)) in views.iter().zip(sim.views()).enumerate() {
            if let (Some(before), Some(now)) = (before, now) {
                assert_eq!(
                    *before,
                    now,
                    "node {index} did not return to its view: {views:?} -> {:?}",
                    sim.views()
                );
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_idle() {
        // GIVEN
        let sim = Sim::new(3).await;
        let leader = sim.wait_for_leader().await;
        let views = sim.watch();

        // WHEN
        sim.advance(MINUTE).await;

        // THEN
        assert_eq!(sim.views(), views);
        assert_eq!(sim.leader(), Some(leader));
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_under_write_load() {
        // GIVEN
        let (sim, _) = cluster(3).await;
        let views = sim.watch();

        // WHEN
        let load = Load::start(&sim);
        sim.advance(TERM * 10).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(inserted > 100, "{inserted}");
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &[]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_a_follower_cluster_log_is_held() {
        // GIVEN
        let (sim, leader) = cluster(3).await;
        let follower = (leader + 1) % 3;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        let gates = hold_cluster_log(&sim.nodes[follower].platform, "/data");
        sim.advance(TERM * 3).await;
        drop(gates);
        sim.advance(TERM).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &[]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_not_send_an_append_again_while_a_follower_stores_it_slowly() {
        // GIVEN
        let (sim, leader) = cluster(3).await;
        let follower = (leader + 1) % 3;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;
        let held = sim.mark();

        // WHEN
        let gates = hold_cluster_log(&sim.nodes[follower].platform, "/data");
        // WHY: longer than two heartbeats, shorter than a term.
        sim.advance(TERM * 5 / 6).await;
        drop(gates);
        sim.advance(TERM).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert_eq!(
            appends_sent_again(&sim, held, leader, follower),
            Vec::<String>::new()
        );

        // AND
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &[]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_the_leader_cluster_log_is_held() {
        // GIVEN
        let (sim, leader) = cluster(3).await;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        let gates = hold_cluster_log(&sim.nodes[leader].platform, "/data");
        sim.advance(TERM * 3).await;
        drop(gates);
        sim.advance(TERM).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &[]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_a_follower_restarts() {
        // GIVEN
        let (mut sim, leader) = cluster(3).await;
        let follower = (leader + 1) % 3;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        sim.stop(follower).await;
        sim.advance(TERM * 2).await;
        sim.start(follower).await;
        sim.advance(TERM * 2).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &[follower]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_converge_after_a_follower_crashes_repeatedly_under_load() {
        // GIVEN: every write durable, so a crash can land between an exec and its executed flag
        let (mut sim, leader) = cluster_with(3, |config| {
            config.storage.sync_mode = agdb::SyncMode::Strict;
        })
        .await;
        let follower = (leader + 1) % 3;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        for _ in 0..5 {
            sim.crash(follower).await;
            sim.advance(TERM / 3).await;
            sim.start(follower).await;
            sim.advance(TERM).await;
        }
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &[follower]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_a_follower_crashes() {
        // GIVEN
        let (mut sim, leader) = cluster(3).await;
        let follower = (leader + 2) % 3;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        sim.crash(follower).await;
        sim.advance(TERM * 2).await;
        sim.start(follower).await;
        sim.advance(TERM * 2).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &[follower]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_a_follower_is_partitioned() {
        // GIVEN
        let (sim, leader) = cluster(3).await;
        let follower = (leader + 1) % 3;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        sim.partition(&[follower]);
        sim.advance(TERM * 3).await;
        sim.heal();
        sim.advance(TERM * 2).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &[follower]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_it_cannot_reach_a_follower() {
        // GIVEN
        let (sim, leader) = cluster(3).await;
        let follower = (leader + 1) % 3;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        sim.cut(leader, follower);
        sim.advance(TERM * 3).await;
        sim.heal();
        sim.advance(TERM * 2).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &[follower]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_a_follower_cannot_answer_it() {
        // GIVEN
        let (sim, leader) = cluster(3).await;
        let follower = (leader + 1) % 3;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        sim.cut(follower, leader);
        sim.advance(TERM * 3).await;
        sim.heal();
        sim.advance(TERM * 2).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &[]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_converge_after_a_follower_resyncs_a_failed_db_under_load() {
        // GIVEN
        let (sim, leader) = cluster(3).await;
        let follower = (leader + 1) % 3;
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        let download = sim.nodes[follower].platform.fs.set_pending(
            agplatform::test_platform::test_fs::FsOp::Write,
            "/data.resync/admin/db",
        );
        sim.nodes[follower].platform.fs.set_io_errors(
            agplatform::test_platform::test_fs::FsOp::Write,
            "/data/admin/db",
            [Some(std::io::ErrorKind::Other), None],
        );
        sim.advance(TERM * 2).await;
        drop(download);
        sim.advance(TERM * 2).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(converged(&sim).await >= inserted);
        assert!(sim.requests("GET /api/v1/cluster/snapshot/admin/db") > 0);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_leader_with_an_interrupted_exec_should_pull_its_db_from_a_follower_that_ran_it()
     {
        // GIVEN: the leader stops during an exec its followers ran and only it can lead afterwards
        let (mut sim, leader) = cluster_with(3, |config| {
            config.storage.sync_mode = agdb::SyncMode::Strict;
        })
        .await;
        let (ran, behind) = ((leader + 1) % 3, (leader + 2) % 3);
        let before = converged(&sim).await;
        let start = sim.node(leader).cluster.storage.log_commit();
        let exec = sim.nodes[leader].platform.fs.set_pending(
            agplatform::test_platform::test_fs::FsOp::Write,
            "/data/admin/db",
        );
        let cluster = sim.node(leader).cluster.clone();
        let interrupted = tokio::spawn(async move { cluster.exec(insert()).await });
        let index = {
            let cluster = sim.node(leader).cluster.clone();
            sim.until(|_| {
                let commit = cluster.storage.log_commit();
                commit > start && commit > cluster.executed.borrow().prefix()
            })
            .await;
            cluster.storage.log_commit()
        };
        sim.until(|sim| {
            [ran, behind]
                .iter()
                .all(|n| sim.node(*n).cluster.executed.borrow().prefix() >= index)
        })
        .await;
        sim.stop(ran).await;
        let cluster = sim.node(leader).cluster.clone();
        let later = tokio::spawn(async move { cluster.exec(insert()).await });
        sim.until(|sim| sim.node(behind).cluster.storage.log_commit() > index)
            .await;
        sim.stop(behind).await;
        sim.nodes[leader].platform.fs.crash();
        drop(exec);
        sim.stop(leader).await;
        interrupted.abort();
        later.abort();

        // WHEN
        sim.start(leader).await;
        sim.start(ran).await;
        sim.wait_for_leader().await;

        // THEN
        assert_eq!(sim.leader(), Some(leader));
        let pull = format!("GET /api/v1/cluster/snapshot/admin/db {leader}->{ran}");
        sim.until(|sim| sim.requests(&pull) > 0).await;
        assert_eq!(converged(&sim).await, before + 2);
        assert_eq!(sim.requests("GET /api/v1/cluster/snapshot "), 0);

        // AND
        sim.start(behind).await;
        assert_eq!(converged(&sim).await, before + 2);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_a_follower_resyncs_under_load() {
        // GIVEN
        let (mut sim, leader) = cluster_with(3, |c| c.cluster_max_log_entries = 20).await;
        let follower = (leader + 1) % 3;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.stop(follower).await;
        sim.advance(TERM * 2).await;

        // WHEN
        sim.start(follower).await;
        sim.advance(TERM * 3).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(converged(&sim).await >= inserted);
        assert!(sim.requests("GET /api/v1/cluster/snapshot") > 0);
        assert_stable(&sim, &views, &[follower]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_the_leader_executes_slowly() {
        // GIVEN
        let (sim, leader) = cluster(3).await;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        let gate = sim.nodes[leader].platform.fs.set_pending(
            agplatform::test_platform::test_fs::FsOp::Write,
            "/data/admin/",
        );
        sim.advance(TERM * 3).await;
        drop(gate);
        sim.advance(TERM).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &[]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_elect_one_leader_when_the_leader_stops_and_keep_it_when_it_returns() {
        // GIVEN
        let (mut sim, leader) = cluster(3).await;
        let term = sim.views()[leader].unwrap().0;
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        sim.stop(leader).await;
        let elected = sim.wait_for_leader().await;
        let views = sim.watch();
        sim.start(leader).await;
        sim.advance(TERM * 3).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert_ne!(elected, leader);
        assert_eq!(views[elected].unwrap().0, term + 1);
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &[leader]);
        assert_eq!(sim.leader(), Some(elected));
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_replace_an_isolated_leader_once() {
        // GIVEN
        let (sim, leader) = cluster(3).await;
        let term = sim.views()[leader].unwrap().0;
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        sim.partition(&[leader]);
        sim.until(|sim| {
            let views = sim.views();
            (0..3).filter(|i| *i != leader).all(|i| {
                views[i].is_some_and(|(t, l)| t > term && l.is_some_and(|l| l as usize != leader))
            })
        })
        .await;
        sim.advance(TERM * 2).await;
        let views = sim.watch();
        sim.heal();
        sim.advance(TERM * 3).await;
        let inserted = load.stop(&sim).await;

        // THEN
        let elected = views[(leader + 1) % 3].unwrap();
        assert_eq!(elected.0, term + 1);
        // WHY: an isolated leader stays leader of its term, it cannot commit (user decision 2026-11-30).
        assert_eq!(views[leader], Some((term, Some(leader as u64))));
        assert!(converged(&sim).await >= inserted);
        assert_eq!(sim.leader(), elected.1.map(|l| l as usize));
        assert!(sim.views().iter().flatten().all(|v| *v == elected));
        let mut majority = views.clone();
        majority[leader] = None;
        assert_stable(&sim, &majority, &[]);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_isolated_leader_should_refuse_writes_once_it_has_not_heard_a_majority_for_a_term()
     {
        // GIVEN
        let (sim, leader) = cluster(3).await;
        let isolated = sim.node(leader).cluster.clone();
        sim.partition(&[leader]);
        // WHY: past the term timeout, within the time a client waits.
        sim.advance(TERM * 7 / 6).await;

        // WHEN
        let write = tokio::spawn(async move { isolated.exec(insert()).await });
        sim.advance(Duration::from_millis(100)).await;

        // THEN
        assert!(write.is_finished());
        let status = write.await.unwrap().err().map(|e| e.status);
        assert_eq!(status, Some(StatusCode::SERVICE_UNAVAILABLE));

        // AND
        sim.heal();
        let load = Load::start(&sim);
        sim.advance(TERM * 2).await;
        let inserted = load.stop(&sim).await;
        assert!(inserted > 0);
        assert!(converged(&sim).await >= inserted);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_restarted_node_with_the_longest_log_should_lead_without_waiting_a_term() {
        // GIVEN: the only node that can lead restarts into a cluster without a leader
        let (mut sim, leader) = cluster(3).await;
        let followers: Vec<usize> = (0..3).filter(|i| *i != leader).collect();
        let (ahead, behind) = (followers[0], followers[1]);
        sim.stop(behind).await;
        let load = Load::start(&sim);
        sim.advance(TERM).await;
        load.stop(&sim).await;
        sim.until(|sim| sim.executed_all()).await;
        sim.stop(ahead).await;
        sim.stop(leader).await;
        sim.start(behind).await;
        sim.advance(TERM * 2).await;
        assert_eq!(sim.leader(), None);

        // WHEN
        sim.start(ahead).await;
        let started = sim.clock.instant();
        sim.wait_for_leader().await;

        // THEN
        assert_eq!(sim.leader(), Some(ahead));
        // WHY: its election factor is at most one second, the term timeout is three.
        let elected_in = sim.clock.instant().duration_since(started);
        assert!(elected_in < TERM * 2 / 3, "{elected_in:?}");
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_of_five_should_keep_its_leader_while_two_followers_are_partitioned() {
        // GIVEN
        let (sim, leader) = cluster(5).await;
        let minority = [(leader + 1) % 5, (leader + 2) % 5];
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        sim.partition(&minority);
        sim.advance(TERM * 3).await;
        sim.heal();
        sim.advance(TERM * 2).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(converged(&sim).await >= inserted);
        assert_stable(&sim, &views, &minority);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_a_follower_is_blackholed() {
        // GIVEN
        let (sim, leader) = cluster(3).await;
        let follower = (leader + 1) % 3;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        sim.blackhole(&[follower]);
        sim.advance(TERM * 3).await;
        sim.heal();
        sim.advance(TERM * 2).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert_stable(&sim, &views, &[follower]);
        assert!(converged(&sim).await >= inserted);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_send_the_catch_up_to_a_blackholed_follower_within_a_term_after_the_heal()
     {
        // GIVEN: an append to the follower hangs on a connection the blackhole holds
        let (sim, leader) = cluster(3).await;
        let follower = (leader + 1) % 3;
        let load = Load::start(&sim);
        sim.advance(TERM).await;
        sim.blackhole(&[follower]);
        sim.advance(TERM * 3).await;

        // WHEN
        sim.heal();
        let healed = sim.mark();
        let append = format!("POST /api/v1/cluster {leader}->{follower} Append(");
        let mut steps = 0;

        while sim.requests_since(healed, &append) == 0
            && steps < TERM.as_millis() / STEP.as_millis()
        {
            sim.step().await;
            steps += 1;
        }

        // THEN
        assert_ne!(
            sim.requests_since(healed, &append),
            0,
            "{}",
            sim.positions()
        );

        // AND
        let inserted = load.stop(&sim).await;
        assert!(converged(&sim).await >= inserted);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_with_slow_links() {
        // GIVEN
        let (sim, _) = cluster(3).await;
        let views = sim.watch();
        let load = Load::start(&sim);

        // WHEN
        sim.delay_all(Duration::from_millis(1000));
        sim.advance(TERM * 5).await;
        sim.heal();
        sim.advance(TERM).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert_stable(&sim, &views, &[]);
        assert!(converged(&sim).await >= inserted);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_both_followers_restart() {
        // GIVEN
        let (mut sim, leader) = cluster(3).await;
        let followers = [(leader + 1) % 3, (leader + 2) % 3];
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        for follower in followers {
            sim.stop(follower).await;
        }
        sim.advance(TERM * 2).await;
        for follower in followers {
            sim.start(follower).await;
        }
        sim.advance(TERM * 3).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert_stable(&sim, &views, &followers);
        assert!(converged(&sim).await >= inserted);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_a_follower_executes_slowly() {
        // GIVEN
        let (sim, leader) = cluster(3).await;
        let follower = (leader + 1) % 3;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        let gate = sim.nodes[follower].platform.fs.set_pending(
            agplatform::test_platform::test_fs::FsOp::Write,
            "/data/admin/",
        );
        sim.advance(TERM * 3).await;
        drop(gate);
        sim.advance(TERM).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert_stable(&sim, &views, &[]);
        assert!(converged(&sim).await >= inserted);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_keep_its_leader_while_a_follower_snapshot_install_is_held() {
        // GIVEN
        let (mut sim, leader) = cluster_with(3, |c| c.cluster_max_log_entries = 20).await;
        let follower = (leader + 1) % 3;
        let views = sim.watch();
        let load = Load::start(&sim);
        sim.stop(follower).await;
        sim.advance(TERM * 2).await;
        let gate = sim.nodes[follower].platform.fs.set_pending(
            agplatform::test_platform::test_fs::FsOp::Rename,
            "/data.snapshot_install",
        );

        // WHEN
        sim.start(follower).await;
        sim.advance(TERM * 3).await;
        drop(gate);
        sim.advance(TERM * 2).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert!(sim.requests("GET /api/v1/cluster/snapshot") > 0);
        assert_stable(&sim, &views, &[follower]);
        assert!(converged(&sim).await >= inserted);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_elect_once_when_the_leader_restarts_at_once() {
        // GIVEN
        let (mut sim, leader) = cluster(3).await;
        let term = sim.views()[leader].unwrap().0;
        let load = Load::start(&sim);
        sim.advance(TERM).await;

        // WHEN
        sim.stop(leader).await;
        sim.start(leader).await;
        sim.until(|sim| sim.leader().is_some() && sim.views()[leader].unwrap().0 > term)
            .await;
        let views = sim.watch();
        sim.advance(TERM * 3).await;
        let inserted = load.stop(&sim).await;

        // THEN
        assert_eq!(views[leader].unwrap().0, term + 1);
        assert_stable(&sim, &views, &[]);
        assert!(converged(&sim).await >= inserted);
        sim.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cluster_should_elect_once_per_stopped_leader_in_a_rolling_restart() {
        // GIVEN
        let (mut sim, leader) = cluster(3).await;
        let term = sim.views()[leader].unwrap().0;
        let load = Load::start(&sim);
        sim.advance(TERM).await;
        let mut leaders_stopped = 0;

        // WHEN
        for node in 0..3 {
            leaders_stopped += u64::from(sim.leader() == Some(node));
            sim.stop(node).await;
            sim.advance(TERM).await;
            sim.start(node).await;
            sim.wait_for_leader().await;
            sim.advance(TERM * 2).await;
        }
        let inserted = load.stop(&sim).await;

        // THEN
        let views = sim.watch();
        assert!(views.iter().all(|v| *v == views[0]), "{views:?}");
        assert_eq!(views[0].unwrap().0, term + leaders_stopped, "{views:?}");
        assert!(converged(&sim).await >= inserted);
        sim.shutdown().await;
    }
}
