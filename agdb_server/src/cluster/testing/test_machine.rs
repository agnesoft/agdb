//! A state machine for tests.
//!
//! The state is four resources: the entry `data` appends `(index, data)` to the resource `data % 4`
//! and stamps it with the index. Gates hold the applies or the installs to simulate a slow machine,
//! applying a chosen index faults or panics once, or faults until it is abandoned, or fails, both
//! of which stamp its resource without the entry, and installs can be made to fail. Snapshots are files on the file
//! system of a test platform.

use crate::cluster::state_machine::Access;
use crate::cluster::state_machine::MachineError;
use crate::cluster::state_machine::Outcome;
use crate::cluster::state_machine::StateMachine;
use agplatform::Fs;
use agplatform::Platform;
use agplatform::test_platform::TestPlatform;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;

pub(crate) const RESOURCES: u64 = 4;

pub(crate) type Resource = (u64, Vec<(u64, u64)>);

#[derive(Default)]
pub(crate) struct Gate {
    held: Mutex<bool>,
    released: Condvar,
}

impl Gate {
    pub(crate) fn hold(&self, held: bool) {
        *self.held.lock().unwrap() = held;
        self.released.notify_all();
    }

    pub(crate) fn pass(&self) {
        let mut held = self.held.lock().unwrap();

        while *held {
            held = self.released.wait(held).unwrap();
        }
    }
}

pub(crate) struct TestMachine {
    platform: Arc<TestPlatform>,
    resources: Mutex<BTreeMap<u64, Resource>>,
    faults: Mutex<BTreeSet<u64>>,
    barriers: Mutex<BTreeSet<u64>>,
    stuck: Mutex<BTreeSet<u64>>,
    failures: Mutex<BTreeSet<u64>>,
    panics: Mutex<BTreeSet<u64>>,
    fail_install: Mutex<bool>,
    pub(crate) applies: Gate,
    pub(crate) installs: Gate,
}

fn put(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn take(data: &[u8], at: &mut usize) -> u64 {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&data[*at..*at + 8]);
    *at += 8;
    u64::from_le_bytes(bytes)
}

fn encode_resource(out: &mut Vec<u8>, (stamp, entries): &Resource) {
    put(out, *stamp);
    put(out, entries.len() as u64);

    for (index, data) in entries {
        put(out, *index);
        put(out, *data);
    }
}

fn decode_resource(data: &[u8], at: &mut usize) -> Resource {
    let stamp = take(data, at);
    let len = take(data, at);
    let entries = (0..len).map(|_| (take(data, at), take(data, at))).collect();
    (stamp, entries)
}

impl TestMachine {
    pub(crate) fn new(platform: Arc<TestPlatform>) -> Self {
        Self {
            platform,
            resources: Mutex::default(),
            faults: Mutex::default(),
            barriers: Mutex::default(),
            stuck: Mutex::default(),
            failures: Mutex::default(),
            panics: Mutex::default(),
            fail_install: Mutex::default(),
            applies: Gate::default(),
            installs: Gate::default(),
        }
    }

    pub(crate) fn fault_at(&self, index: u64) {
        self.faults.lock().unwrap().insert(index);
    }

    pub(crate) fn mark_barrier(&self, data: u64) {
        self.barriers.lock().unwrap().insert(data);
    }

    pub(crate) fn stick_at(&self, index: u64) {
        self.stuck.lock().unwrap().insert(index);
    }

    pub(crate) fn fail_at(&self, index: u64) {
        self.failures.lock().unwrap().insert(index);
    }

    pub(crate) fn panic_at(&self, index: u64) {
        self.panics.lock().unwrap().insert(index);
    }

    pub(crate) fn fail_installs(&self, fail: bool) {
        *self.fail_install.lock().unwrap() = fail;
    }

    pub(crate) fn clear(&self) {
        self.resources.lock().unwrap().clear();
    }

    pub(crate) fn resources(&self) -> BTreeMap<u64, Resource> {
        self.resources.lock().unwrap().clone()
    }

    fn write(&self, path: &Path, data: Vec<u8>) {
        self.platform.fs().write(path, data).unwrap();
    }

    fn load(&self, path: &Path) -> Result<Vec<u8>, MachineError> {
        self.installs.pass();

        if *self.fail_install.lock().unwrap() {
            return Err(MachineError("install failed".to_string()));
        }

        let fs = self.platform.fs();
        let data = fs.read(path).unwrap();
        fs.remove_file(path).unwrap();
        Ok(data)
    }
}

impl StateMachine<u64> for TestMachine {
    type Resource = u64;
    type Output = usize;

    fn access(&self, data: &u64) -> Access<u64> {
        if self.barriers.lock().unwrap().contains(data) {
            return Access::Barrier;
        }

        Access::Resources {
            read: vec![],
            write: vec![data % RESOURCES],
        }
    }

    fn apply(&self, index: u64, data: &u64) -> Outcome<u64, usize> {
        self.applies.pass();
        let resource = data % RESOURCES;

        if self.faults.lock().unwrap().remove(&index) || self.stuck.lock().unwrap().contains(&index)
        {
            return Outcome::Fault(vec![resource]);
        }

        let panic = self.panics.lock().unwrap().remove(&index);
        assert!(!panic, "the apply panics");

        let mut resources = self.resources.lock().unwrap();
        let (stamp, entries) = resources.entry(resource).or_default();

        if *stamp >= index {
            return Outcome::Skipped;
        }

        *stamp = index;

        if self.failures.lock().unwrap().contains(&index) {
            return Outcome::Failed(entries.len());
        }

        entries.push((index, *data));
        Outcome::Done(entries.len())
    }

    fn abandon(&self, index: u64, data: &u64) -> Outcome<u64, usize> {
        self.stuck.lock().unwrap().remove(&index);
        let mut resources = self.resources.lock().unwrap();
        let (stamp, entries) = resources.entry(data % RESOURCES).or_default();
        *stamp = (*stamp).max(index);
        Outcome::Done(entries.len())
    }

    fn stamp(&self, resource: &u64) -> Result<u64, MachineError> {
        Ok(self
            .resources
            .lock()
            .unwrap()
            .get(resource)
            .map_or(0, |r| r.0))
    }

    fn snapshot(&self, path: &Path) -> Result<(), MachineError> {
        let resources = self.resources.lock().unwrap().clone();
        let mut out = vec![];
        put(&mut out, resources.len() as u64);

        for (resource, state) in &resources {
            put(&mut out, *resource);
            encode_resource(&mut out, state);
        }

        self.write(path, out);
        Ok(())
    }

    fn install(&self, path: &Path) -> Result<(), MachineError> {
        let snapshot = self.load(path)?;
        let mut at = 0;
        let len = take(&snapshot, &mut at);
        let mut resources = BTreeMap::new();

        for _ in 0..len {
            let resource = take(&snapshot, &mut at);
            resources.insert(resource, decode_resource(&snapshot, &mut at));
        }

        *self.resources.lock().unwrap() = resources;
        Ok(())
    }

    fn snapshot_resource(&self, resource: &u64, path: &Path) -> Result<u64, MachineError> {
        let state = self
            .resources
            .lock()
            .unwrap()
            .get(resource)
            .cloned()
            .unwrap_or_default();
        let mut out = vec![];
        encode_resource(&mut out, &state);
        self.write(path, out);
        Ok(state.0)
    }

    fn install_resource(&self, resource: &u64, path: &Path) -> Result<(), MachineError> {
        let data = self.load(path)?;
        let state = decode_resource(&data, &mut 0);
        let mut resources = self.resources.lock().unwrap();
        resources.insert(*resource, state);
        resources.retain(|_, state| *state != Resource::default());
        Ok(())
    }
}
