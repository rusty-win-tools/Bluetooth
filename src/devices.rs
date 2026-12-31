use crate::profiles::{Action, Step};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Classic,
    Le,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Le => "Low Energy",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Key {
    pub kind: Kind,
    pub id: String,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub key: Key,
    pub name: String,
    pub address: Option<String>,
    pub container: Option<u128>,
    pub connected: Option<bool>,
    pub system_battery: Option<u8>,
    pub audio_source: Option<String>,
}

impl Device {
    pub fn connection(&self) -> &'static str {
        match self.connected {
            Some(true) => "Connected",
            Some(false) => "Disconnected",
            None => "Unknown",
        }
    }

    pub fn identity(&self) -> &str {
        self.address.as_deref().unwrap_or(&self.key.id)
    }

    pub fn control(&self) -> Option<Action> {
        match self.key.kind {
            Kind::Le => Some(Action::KeepLe),
            Kind::Classic if self.audio_source.is_some() => Some(Action::ReceiveAudio),
            Kind::Classic => None,
        }
    }

    pub fn step(&self, action: Action) -> Step {
        Step {
            key: self.key.clone(),
            name: self.name.clone(),
            action,
        }
    }
}

pub struct AudioSource {
    pub id: String,
    pub address: Option<String>,
    pub container: Option<u128>,
}

fn address_id(s: &str) -> Option<String> {
    let compact: String = s.chars().filter(|c| !matches!(c, ':' | '-')).collect();
    (compact.len() == 12
        && compact.chars().all(|c| c.is_ascii_hexdigit())
        && compact != "000000000000")
        .then(|| compact.to_ascii_uppercase())
}

pub fn audio_id(device: &Device, sources: &[AudioSource]) -> Option<String> {
    if device.key.kind != Kind::Classic {
        return None;
    }
    if let Some(exact) = sources.iter().find(|s| s.id == device.key.id) {
        return Some(exact.id.clone());
    }
    let address = device.address.as_deref().and_then(address_id);
    // A Windows audio interface may have a different ID from the Bluetooth endpoint.
    // Never match by name, conflicting addresses, or an ambiguous container.
    let mut matching = sources.iter().filter(|source| {
        if let (Some(a), Some(b)) = (&address, source.address.as_deref().and_then(address_id)) {
            *a == b
        } else {
            device.container.is_some() && source.container == device.container
        }
    });
    let first = matching.next()?;
    matching.next().is_none().then(|| first.id.clone())
}

pub fn percentage(value: u32) -> Option<u8> {
    (value <= 100).then_some(value as u8)
}

pub struct Inventory {
    pub devices: Vec<Device>,
    pub radio: String,
    pub warnings: Vec<String>,
    pub refreshed: Instant,
}

impl Inventory {
    pub fn get(&self, key: &Key) -> Option<&Device> {
        self.devices.iter().find(|d| &d.key == key)
    }
}

pub const LOW: u8 = 20;
pub const FRESH: Duration = Duration::from_secs(300);

#[derive(Default)]
pub struct Readings(HashMap<Key, (u8, Instant)>);

impl Readings {
    pub fn update(&mut self, key: Key, level: u8, at: Instant) {
        self.0.insert(key, (level, at));
    }

    pub fn retain(&mut self, inventory: &Inventory) {
        self.0.retain(|key, _| inventory.get(key).is_some());
    }

    pub fn gatt(&self, key: &Key) -> Option<(u8, Instant)> {
        self.0.get(key).copied()
    }

    pub fn level(&self, device: &Device, now: Instant) -> Option<u8> {
        self.gatt(&device.key)
            .filter(|(_, t)| now.saturating_duration_since(*t) < FRESH)
            .map(|(percent, _)| percent)
            .or(device.system_battery)
    }
}

#[cfg(test)]
pub fn sample(kind: Kind, id: &str) -> Device {
    Device {
        key: Key {
            kind,
            id: id.into(),
        },
        name: "Same name".into(),
        address: None,
        container: None,
        connected: Some(true),
        system_battery: Some(50),
        audio_source: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_unknown_is_not_zero_and_stale_gatt_yields_to_windows() {
        assert_eq!(percentage(0), Some(0));
        assert_eq!(percentage(100), Some(100));
        assert_eq!(percentage(101), None);
        assert_eq!(percentage(u32::MAX), None);
        let mut cache = Readings::default();
        let mut device = sample(Kind::Le, "watch");
        let now = Instant::now();
        cache.update(device.key.clone(), 3, now);
        assert_eq!(cache.level(&device, now), Some(3));
        assert_eq!(cache.level(&device, now + FRESH), Some(50));
        device.system_battery = None;
        assert_eq!(cache.level(&device, now + FRESH), None);
        assert_eq!(cache.level(&sample(Kind::Le, "other"), now), Some(50));
    }

    #[test]
    fn audio_mapping_requires_a_unique_matching_endpoint() {
        let mut device = sample(Kind::Classic, "phone");
        device.container = Some(12);
        device.address = Some("da:01:02:03:04:05".into());
        let mut sources = vec![AudioSource {
            id: "interface1".into(),
            address: Some("DA-01-02-03-04-06".into()),
            container: Some(12),
        }];
        assert!(audio_id(&device, &sources).is_none());
        sources[0].address = Some("DA-01-02-03-04-05".into());
        assert_eq!(audio_id(&device, &sources).as_deref(), Some("interface1"));
        sources.push(AudioSource {
            id: "interface2".into(),
            address: None,
            container: Some(12),
        });
        assert!(audio_id(&device, &sources).is_none());
        sources[1].id = "phone".into();
        assert_eq!(audio_id(&device, &sources).as_deref(), Some("phone"));
        device.key.kind = Kind::Le;
        assert!(audio_id(&device, &sources).is_none());
    }
}
