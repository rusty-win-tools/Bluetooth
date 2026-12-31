use crate::{
    battery,
    connections::{Connections, Held},
    devices::{Inventory, Key},
    inventory,
    profiles::{self, Action, Outcome, Profile},
    winrt::{Apartment, Wait},
};
use anyhow::{Result, anyhow, ensure};
use pulse_ui::{Latest, egui::Context};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub enum Task {
    Refresh,
    Battery(Key, battery::Query),
    Apply(Profile),
    ReleaseAll,
}

impl Task {
    fn label(&self) -> &'static str {
        match self {
            Self::Refresh => "Reading paired devices",
            Self::Battery(..) => "Reading GATT battery",
            Self::Apply(_) => "Applying actions",
            Self::ReleaseAll => "Releasing sessions",
        }
    }
}

pub enum ResultData {
    Inventory(Inventory),
    Battery(Key, u8),
    Applied {
        name: String,
        inventory: Option<Inventory>,
        outcomes: Vec<Outcome>,
    },
}

fn perform(task: Task, connections: &mut Connections, wait: &Wait<'_>) -> Result<ResultData> {
    let profile = match task {
        Task::Refresh => return Ok(ResultData::Inventory(inventory::refresh(wait)?)),
        Task::Battery(key, query) => {
            return Ok(ResultData::Battery(key, battery::read(query, wait)?));
        }
        Task::Apply(profile) => profile,
        Task::ReleaseAll => Profile {
            name: "Release all".into(),
            steps: connections.release_steps(),
        },
    };
    let inventory = if profile.steps.iter().any(|s| s.action != Action::Release) {
        Some(inventory::refresh(wait)?)
    } else {
        None
    };
    let devices = inventory.as_ref().map_or(&[][..], |i| i.devices.as_slice());
    let outcomes = profiles::apply(
        &profile,
        devices,
        || wait.cancelled(),
        |op| connections.run(wait, op),
    )?;
    Ok(ResultData::Applied {
        name: profile.name,
        inventory,
        outcomes,
    })
}

struct Request {
    task: Task,
    cancel: Arc<AtomicBool>,
}

pub struct Busy {
    pub label: &'static str,
    pub started: Instant,
    cancel: Arc<AtomicBool>,
}

impl Busy {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub fn cancelling(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}

pub struct Worker {
    requests: Option<Sender<Request>>,
    replies: Receiver<Result<ResultData>>,
    pub sessions: Arc<Latest<Vec<Held>>>,
    pub busy: Option<Busy>,
    thread: JoinHandle<()>,
}

impl Worker {
    pub fn new(ctx: &Context) -> Result<Self> {
        let (requests, inbox) = mpsc::channel::<Request>();
        let (out, replies) = mpsc::channel();
        let sessions = Latest::new(ctx);
        let snapshots = sessions.clone();
        let ctx = ctx.clone();
        let thread = thread::Builder::new()
            .name("Bluetooth sessions".into())
            .spawn(move || {
                let _apartment = match Apartment::enter(false) {
                    Ok(value) => value,
                    Err(e) => {
                        let _ = out.send(Err(e.context("Cannot initialize the Bluetooth worker")));
                        ctx.request_repaint();
                        return;
                    }
                };
                // The WinRT session handles stay in this apartment until explicit release or exit.
                let mut connections = Connections::default();
                let mut previous = Vec::new();
                loop {
                    let reply = match inbox.recv_timeout(Duration::from_secs(2)) {
                        Ok(request) => Some(perform(
                            request.task,
                            &mut connections,
                            &Wait(&request.cancel),
                        )),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    let current = connections.snapshot();
                    if previous != current {
                        snapshots.post(current.clone());
                        previous = current;
                    }
                    if let Some(reply) = reply {
                        if out.send(reply).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                }
            })?;
        Ok(Self {
            requests: Some(requests),
            replies,
            sessions,
            busy: None,
            thread,
        })
    }

    pub fn start(&mut self, task: Task) -> Result<()> {
        ensure!(self.busy.is_none(), "A Bluetooth task is already running.");
        let cancel = Arc::new(AtomicBool::new(false));
        let label = task.label();
        self.requests
            .as_ref()
            .ok_or_else(|| anyhow!("Closing Bluetooth."))?
            .send(Request {
                task,
                cancel: cancel.clone(),
            })
            .map_err(|_| anyhow!("Bluetooth worker is unavailable. Reopen the app."))?;
        self.busy = Some(Busy {
            label,
            started: Instant::now(),
            cancel,
        });
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Result<ResultData>> {
        let reply = match self.replies.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) if self.busy.is_some() => Err(anyhow!(
                "The Bluetooth worker stopped unexpectedly. Reopen the app."
            )),
            Err(_) => return None,
        };
        self.busy = None;
        Some(reply)
    }

    pub fn shutdown(&mut self) {
        if let Some(job) = &self.busy {
            job.cancel();
        }
        self.requests.take();
    }

    pub fn finished(&self) -> bool {
        self.thread.is_finished()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shutdown();
    }
}
