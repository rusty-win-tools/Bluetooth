#[path = "activity.rs"]
mod activity;

use anyhow::{Context, Result, bail, ensure};
use rusty_bluetooth_engine::{
    connections::{Connections, Held, State},
    devices::{Device, FRESH, Inventory, Key, Kind, LOW, Readings},
    inventory,
    profiles::{self, Action, Library, Profile},
    winrt::{Apartment, Wait},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

enum Job {
    Refresh,
    Apply(Profile),
}

struct Reply {
    inventory: Option<Inventory>,
    results: Option<(String, Vec<profiles::Outcome>)>,
}

fn perform(job: Job, connections: &mut Connections, wait: &Wait<'_>) -> Result<Reply> {
    let Job::Apply(profile) = job else {
        return Ok(Reply {
            inventory: Some(inventory::refresh(wait)?),
            results: None,
        });
    };
    let inventory = if profile
        .steps
        .iter()
        .any(|step| step.action != Action::Release)
    {
        Some(inventory::refresh(wait)?)
    } else {
        None
    };
    let devices = inventory.as_ref().map_or(&[][..], |i| &i.devices);
    let outcomes = profiles::apply(
        &profile,
        devices,
        || wait.cancelled(),
        |operation| connections.run(wait, operation),
    )?;
    Ok(Reply {
        inventory,
        results: Some((profile.name, outcomes)),
    })
}

enum Event {
    Held(Vec<Held>),
    Reply(Result<Reply>),
}

struct Worker {
    commands: Option<Sender<Job>>,
    events: Receiver<Event>,
    cancelled: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn new() -> Result<Self> {
        let (commands, inbox) = mpsc::channel();
        let (out, events) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let thread = thread::Builder::new()
            .name("Paired Bluetooth sessions".into())
            .spawn(move || {
                let _apartment = match Apartment::enter(false) {
                    Ok(value) => value,
                    Err(error) => {
                        let _ = out.send(Event::Reply(Err(
                            error.context("Cannot initialize Windows Bluetooth")
                        )));
                        return;
                    }
                };
                // Keep WinRT handles and their release on one apartment, even between commands.
                let mut connections = Connections::default();
                let mut last = Vec::new();
                loop {
                    let reply = match inbox.recv_timeout(Duration::from_secs(2)) {
                        Ok(job) => Some(perform(job, &mut connections, &Wait(&stop))),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    let held = connections.snapshot();
                    if held != last {
                        last = held.clone();
                        if out.send(Event::Held(held)).is_err() {
                            break;
                        }
                    }
                    if let Some(result) = reply
                        && out.send(Event::Reply(result)).is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(Self {
            commands: Some(commands),
            events,
            cancelled,
            thread: Some(thread),
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.commands.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
pub struct Engine {
    worker: Option<Worker>,
    busy: Option<String>,
    inventory: Option<Inventory>,
    readings: Readings,
    held: Vec<Held>,
    results: Vec<Value>,
    result_name: Option<String>,
    result_at: Option<u64>,
    activity: activity::Activity,
    library: Option<Library>,
}

impl Engine {
    fn start(&mut self, job: Job) -> Result<()> {
        ensure!(self.busy.is_none(), "A Bluetooth task is already running.");
        let label = match &job {
            Job::Refresh => "Reading paired devices".to_owned(),
            Job::Apply(profile) => format!("Applying {}", profile.name),
        };
        if self.worker.is_none() {
            self.worker = Some(Worker::new()?);
        }
        let worker = self.worker.as_ref().context("Bluetooth is unavailable.")?;
        worker.cancelled.store(false, Ordering::Release);
        worker
            .commands
            .as_ref()
            .context("Bluetooth is closing.")?
            .send(job)
            .map_err(|_| anyhow::anyhow!("Bluetooth did not start. Refresh to retry."))?;
        self.busy = Some(label);
        Ok(())
    }

    fn poll(&mut self) -> Result<()> {
        let Some(worker) = &self.worker else {
            return Ok(());
        };
        loop {
            match worker.events.try_recv() {
                Ok(Event::Held(held)) => {
                    self.activity.sessions(&self.held, &held);
                    self.held = held;
                }
                Ok(Event::Reply(reply)) => {
                    self.busy = None;
                    let reply = reply?;
                    if let Some(inventory) = reply.inventory {
                        self.activity.inventory(self.inventory.as_ref(), &inventory);
                        self.readings.retain(&inventory);
                        self.inventory = Some(inventory);
                    }
                    if let Some((profile, outcomes)) = reply.results {
                        self.result_at = Some(activity::timestamp());
                        self.results = outcomes
                            .into_iter()
                            .map(|outcome| {
                                let success = outcome.detail.is_ok();
                                let message = outcome.detail.unwrap_or_else(|error| error);
                                self.activity
                                    .outcome(&profile, &outcome.step, success, &message);
                                json!({"step":outcome.step, "ok":success, "message":message})
                            })
                            .collect();
                        self.result_name = Some(profile);
                    }
                }
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => {
                    self.busy = None;
                    self.worker = None;
                    self.held.clear();
                    bail!("The Bluetooth worker stopped. Refresh to try again.");
                }
            }
        }
    }

    fn row(&self, device: &Device, now: Instant) -> Value {
        let level = self.readings.level(device, now);
        let direct = self.readings.gatt(&device.key);
        json!({
            "key":device.key, "name":device.name, "identity":device.identity(),
            "transport":device.key.kind.label(), "connection":device.connection(),
            "control":device.control(), "windowsLevel":device.system_battery,
            "level":level, "low":level.is_some_and(|p| p <= LOW),
            "direct":direct.map(|(value, _)| value),
            "directMinutes":direct.map(|(_, at)| now.saturating_duration_since(at).as_secs()/60),
            "stale":direct.is_some_and(|(_, at)| now.saturating_duration_since(at) >= FRESH)
        })
    }

    fn snapshot(&self) -> Value {
        let now = Instant::now();
        let inventory = self.inventory.as_ref();
        let devices = inventory
            .into_iter()
            .flat_map(|i| &i.devices)
            .map(|d| self.row(d, now))
            .collect::<Vec<_>>();
        let held = self
            .held
            .iter()
            .map(|session| {
                json!({
                    "step":session.step, "state":session.state.label(),
                    "retry":matches!(session.state, State::Closed | State::Unknown)
                })
            })
            .collect::<Vec<_>>();
        json!({
            "busy":self.busy, "devices":devices, "held":held, "results":self.results,
            "resultName":self.result_name, "resultAt":self.result_at, "revision":self.activity.revision,
            "radio":inventory.map(|i| &i.radio),
            "age":inventory.map(|i| now.saturating_duration_since(i.refreshed).as_secs()),
            "warnings":inventory.map(|i| i.warnings.as_slice()).unwrap_or_default()
        })
    }

    fn profiles(&mut self, op: &str, request: &Value) -> Result<Value> {
        let dir = crate::data_dir()?;
        if self.library.is_none() || op == "profiles" {
            self.library = Some(
                Library::load(&dir)
                    .context("Cannot read profiles.json. It will not be overwritten.")?,
            );
        }
        let library = self.library.as_mut().context("No profile library.")?;
        if op != "profiles" {
            let previous: Option<Profile> = serde_json::from_value(request["original"].clone())?;
            let index = previous
                .map(|original| {
                    library
                        .profiles
                        .iter()
                        .position(|p| p == &original)
                        .context("This profile has changed. Reopen it before saving.")
                })
                .transpose()?;
            let next = if op == "delete" {
                ensure!(
                    request["confirmed"] == true && index.is_some(),
                    "Confirm profile removal."
                );
                None
            } else {
                Some(serde_json::from_value(request["profile"].clone())?)
            };
            library.change(&dir, index, next)?;
        }
        Ok(json!(library.profiles))
    }

    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        let op = request["op"]
            .as_str()
            .context("Choose a Bluetooth action.")?;
        if matches!(op, "profiles" | "save" | "delete") {
            return self.profiles(op, request);
        }
        if op == "activity" {
            return Ok(json!({"revision":self.activity.revision, "rows":self.activity.rows}));
        }
        self.poll()?;
        match op {
            "state" => {}
            "refresh" => self.start(Job::Refresh)?,
            "apply" => {
                ensure!(
                    request["confirmed"] == true,
                    "Review and approve these actions first."
                );
                let profile: Profile = serde_json::from_value(request["profile"].clone())?;
                profile.validate()?;
                self.start(Job::Apply(profile))?;
                self.results.clear();
                self.result_name = None;
                self.result_at = None;
            }
            "clear_activity" => {
                ensure!(
                    request["confirmed"] == true && request["revision"] == self.activity.revision,
                    "Activity changed or was not confirmed. Reopen Activity and review the latest observations."
                );
                self.activity.clear();
            }
            "cancel" => {
                if self.busy.is_some()
                    && let Some(worker) = &self.worker
                {
                    worker.cancelled.store(true, Ordering::Release);
                    self.busy = Some("Cancelling".into());
                }
            }
            "battery" => {
                let key: Key = serde_json::from_value(request["key"].clone())?;
                let device = self
                    .inventory
                    .as_ref()
                    .and_then(|i| i.get(&key))
                    .filter(|d| d.key.kind == Kind::Le)
                    .context("Refresh and choose a paired Low Energy endpoint.")?;
                let level: u8 = serde_json::from_value(request["level"].clone())?;
                ensure!(level <= 100, "Not a valid battery level.");
                self.activity.direct(device, level);
                self.readings.update(key, level, Instant::now());
            }
            _ => bail!("Unknown Bluetooth command."),
        }
        Ok(self.snapshot())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(kind: Kind) -> Device {
        Device {
            key: Key {
                id: "test-id".into(),
                kind,
            },
            name: "Test".into(),
            address: None,
            container: None,
            connected: None,
            system_battery: Some(70),
            audio_source: None,
        }
    }

    #[test]
    fn cannot_apply_unconfirmed_or_incompatible_steps() {
        let mut engine = Engine::default();
        let profile = Profile {
            name: "Test".into(),
            steps: vec![device(Kind::Classic).step(Action::KeepLe)],
        };
        let mut request = json!({"op":"apply", "profile":profile});
        assert!(
            engine
                .handle(&request)
                .unwrap_err()
                .to_string()
                .contains("approve")
        );
        request["confirmed"] = json!(true);
        assert!(engine.handle(&request).is_err());
        assert!(engine.worker.is_none());
    }

    #[test]
    fn gatt_reading_belongs_only_to_an_existing_le_endpoint() {
        let mut engine = Engine {
            inventory: Some(Inventory {
                devices: vec![device(Kind::Le)],
                radio: "Test".into(),
                warnings: vec![],
                refreshed: Instant::now(),
            }),
            ..Default::default()
        };
        let mut request = json!({"op":"battery","key":device(Kind::Classic).key, "level":0});
        assert!(engine.handle(&request).is_err());
        request["key"] = json!(device(Kind::Le).key);
        let result = engine.handle(&request).unwrap();
        assert_eq!(result["devices"][0]["level"], 0);
        assert_eq!(result["devices"][0]["low"], true);
        request["level"] = json!(101);
        assert!(engine.handle(&request).is_err());
        let later = engine.row(&device(Kind::Le), Instant::now() + FRESH);
        assert_eq!(later["level"], 70);
        assert_eq!(later["stale"], true);
        let history = engine.handle(&json!({"op":"activity"})).unwrap();
        assert_eq!(history["rows"].as_array().unwrap().len(), 1);
        assert_eq!(history["rows"][0]["level"], 0);
        assert!(engine.handle(&json!({"op":"clear_activity"})).is_err());
        let mut clear =
            json!({"op":"clear_activity","confirmed":true, "revision":history["revision"]});
        request["level"] = json!(1);
        let latest = engine.handle(&request).unwrap();
        assert!(engine.handle(&clear).is_err());
        assert_eq!(engine.activity.rows.len(), 2);
        clear["revision"] = latest["revision"].clone();
        let cleared = engine.handle(&clear).unwrap();
        assert_eq!(cleared["devices"][0]["level"], 1);
        assert!(engine.activity.rows.is_empty());
    }

    #[test]
    fn history_records_real_changes_and_does_not_infer_unpairing_on_partial_failure() {
        let mut activity = activity::Activity::default();
        let inventory = Inventory {
            devices: vec![device(Kind::Classic), device(Kind::Le)],
            radio: "Test".into(),
            warnings: vec![],
            refreshed: Instant::now(),
        };
        activity.inventory(None, &inventory);
        let latest = activity.revision;
        activity.inventory(Some(&inventory), &inventory);
        assert_eq!(latest, activity.revision);
        let mut partial = Inventory {
            devices: vec![device(Kind::Le)],
            radio: "Test".into(),
            warnings: vec!["Classic unavailable".into()],
            refreshed: Instant::now(),
        };
        activity.inventory(Some(&inventory), &partial);
        assert_eq!(latest, activity.revision);
        partial.devices[0].connected = Some(true);
        activity.inventory(Some(&inventory), &partial);
        assert_eq!(activity.revision, latest + 1);
        for n in 0u16..300 {
            activity.direct(&partial.devices[0], (n % 100) as u8);
        }
        assert_eq!(activity.rows.len(), 256);
    }
}
