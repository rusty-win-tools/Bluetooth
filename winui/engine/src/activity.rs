use rusty_bluetooth_engine::{
    connections::Held,
    devices::{Device, Inventory, Key},
    profiles::Step,
};
use serde::Serialize;
use std::{collections::VecDeque, time::SystemTime};

pub fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Serialize)]
pub struct Observation {
    id: u64,
    at: u64,
    key: Key,
    name: String,
    category: &'static str,
    description: String,
    level: Option<u8>,
}

#[derive(Default)]
pub struct Activity {
    pub revision: u64,
    pub rows: VecDeque<Observation>,
}

impl Activity {
    fn add(
        &mut self,
        key: &Key,
        name: &str,
        category: &'static str,
        description: String,
        level: Option<u8>,
    ) {
        self.revision += 1;
        self.rows.push_front(Observation {
            id: self.revision,
            at: timestamp(),
            key: key.clone(),
            name: name.to_owned(),
            category,
            description,
            level,
        });
        self.rows.truncate(256);
    }

    pub fn inventory(&mut self, previous: Option<&Inventory>, current: &Inventory) {
        for device in &current.devices {
            let old = previous.and_then(|inventory| inventory.get(&device.key));
            if old.is_none_or(|d| d.connected != device.connected || d.name != device.name) {
                let label = if old.is_none() {
                    "First observed"
                } else {
                    "Windows status changed"
                };
                self.add(
                    &device.key,
                    &device.name,
                    "Device",
                    format!("{label} · {}", device.connection()),
                    None,
                );
            }
            if old.and_then(|d| d.system_battery) != device.system_battery {
                let label = device.system_battery.map_or_else(
                    || "Windows battery no longer reported".into(),
                    |value| format!("Windows battery · {value}%"),
                );
                self.add(
                    &device.key,
                    &device.name,
                    "Battery",
                    label,
                    device.system_battery,
                );
            }
        }
        // A partial transport failure is not evidence that an endpoint disappeared.
        if current.warnings.is_empty()
            && let Some(previous) = previous
        {
            for old in &previous.devices {
                if current.get(&old.key).is_none() {
                    self.add(
                        &old.key,
                        &old.name,
                        "Device",
                        "Missing from the latest snapshot; pairing may still exist.".into(),
                        None,
                    );
                }
            }
        }
    }

    pub fn direct(&mut self, device: &Device, level: u8) {
        self.add(
            &device.key,
            &device.name,
            "Battery",
            format!("GATT battery · {level}%"),
            Some(level),
        );
    }

    pub fn sessions(&mut self, previous: &[Held], current: &[Held]) {
        for session in current {
            if !previous.contains(session) {
                self.add(
                    &session.step.key,
                    &session.step.name,
                    "Session",
                    session.state.label().into(),
                    None,
                );
            }
        }
        for old in previous {
            if !current.iter().any(|item| item.step.key == old.step.key) {
                self.add(
                    &old.step.key,
                    &old.step.name,
                    "Session",
                    "No longer held by this app.".into(),
                    None,
                );
            }
        }
    }

    pub fn outcome(&mut self, profile: &str, step: &Step, success: bool, message: &str) {
        let status = if success {
            "Completed"
        } else {
            "Not completed"
        };
        self.add(
            &step.key,
            &step.name,
            "Action",
            format!("{profile} · {} · {status}\n{message}", step.action.label()),
            None,
        );
    }

    pub fn clear(&mut self) {
        self.rows.clear();
        self.revision += 1;
    }
}
