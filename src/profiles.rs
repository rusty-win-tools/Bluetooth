use crate::devices::{Device, Key, Kind};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    path::Path,
};

const FILE: &str = "profiles.json";
const LIMIT: usize = 2 * 1024 * 1024;
pub const MAX_PROFILES: usize = 24;
pub const MAX_STEPS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Action {
    KeepLe,
    ReceiveAudio,
    Release,
    Check,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::KeepLe => "Keep LE link",
            Self::ReceiveAudio => "Receive audio",
            Self::Release => "Release session",
            Self::Check => "Check only",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Step {
    pub key: Key,
    pub name: String,
    pub action: Action,
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Profile {
    pub name: String,
    pub steps: Vec<Step>,
}

fn valid_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control)
}

impl Profile {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            valid_text(&self.name, 48) && self.name == self.name.trim(),
            "Use a profile name of 1–48 characters."
        );
        ensure!(
            (1..=MAX_STEPS).contains(&self.steps.len()),
            "Choose 1–{MAX_STEPS} devices."
        );
        let mut keys = HashSet::new();
        for step in &self.steps {
            ensure!(
                valid_text(&step.key.id, 2048) && valid_text(&step.name, 160),
                "Invalid device identity."
            );
            ensure!(
                keys.insert(&step.key),
                "Choose just one action per device endpoint."
            );
            ensure!(
                !matches!(
                    (step.action, step.key.kind),
                    (Action::KeepLe, Kind::Classic) | (Action::ReceiveAudio, Kind::Le)
                ),
                "Action does not match the Bluetooth transport."
            );
        }
        Ok(())
    }

    pub fn set(&mut self, device: &Device, action: Option<Action>) {
        let existing = self.steps.iter().position(|s| s.key == device.key);
        match (existing, action) {
            (Some(i), None) => {
                self.steps.remove(i);
            }
            (Some(i), Some(action)) => self.steps[i] = device.step(action),
            (None, Some(action)) => self.steps.push(device.step(action)),
            _ => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Library {
    version: u8,
    pub profiles: Vec<Profile>,
}

impl Default for Library {
    fn default() -> Self {
        Self {
            version: 1,
            profiles: vec![],
        }
    }
}

impl Library {
    fn validate(&self) -> Result<()> {
        ensure!(self.version == 1, "This profile format is not supported.");
        ensure!(
            self.profiles.len() <= MAX_PROFILES,
            "Keep at most {MAX_PROFILES} profiles."
        );
        let mut names = HashSet::new();
        for profile in &self.profiles {
            profile.validate()?;
            ensure!(
                names.insert(profile.name.to_lowercase()),
                "That profile name is already in use."
            );
        }
        Ok(())
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= LIMIT, "Profile library exceeds 2 MiB.");
        let library: Self = serde_json::from_slice(bytes)?;
        library.validate()?;
        Ok(library)
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let file = match fs::File::open(dir.join(FILE)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let mut bytes = vec![];
        file.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
        Self::decode(&bytes)
    }

    pub fn change(
        &mut self,
        dir: &Path,
        index: Option<usize>,
        profile: Option<Profile>,
    ) -> Result<()> {
        let mut next = self.clone();
        match (index, profile) {
            (None, Some(profile)) => next.profiles.push(profile),
            (Some(i), Some(profile)) => {
                *next
                    .profiles
                    .get_mut(i)
                    .context("Profile no longer exists.")? = profile
            }
            (Some(i), None) if i < next.profiles.len() => {
                next.profiles.remove(i);
            }
            _ => bail!("Profile no longer exists."),
        }
        next.validate()?;
        let bytes = serde_json::to_vec_pretty(&next)?;
        ensure!(bytes.len() <= LIMIT, "Profile library exceeds 2 MiB.");
        ensure!(
            Self::load(dir)? == *self,
            "Profiles changed on disk. Reopen the app to reload them."
        );
        pulse_ui::save(&dir.join(FILE), bytes)?;
        *self = next;
        Ok(())
    }
}

pub struct Outcome {
    pub step: Step,
    pub detail: Result<String, String>,
}

pub enum Operation<'a> {
    Open(&'a Device),
    Release(&'a Key),
}

pub fn apply(
    profile: &Profile,
    devices: &[Device],
    cancelled: impl Fn() -> bool,
    mut execute: impl FnMut(Operation<'_>) -> Result<String>,
) -> Result<Vec<Outcome>> {
    profile.validate()?;
    let mut outcomes = Vec::with_capacity(profile.steps.len());
    for step in &profile.steps {
        let outcome = (|| -> Result<String> {
            ensure!(!cancelled(), "Cancelled before this step.");
            if step.action == Action::Release {
                return execute(Operation::Release(&step.key));
            }
            let target = devices
                .iter()
                .find(|d| d.key == step.key)
                .context("Not in the current paired list. Refresh or edit this profile.")?;
            if step.action == Action::Check {
                return Ok(format!(
                    "Windows: {}. No change requested.",
                    target.connection()
                ));
            }
            ensure!(
                target.control() == Some(step.action),
                "Windows no longer offers this connection on the device."
            );
            execute(Operation::Open(target))
        })();
        outcomes.push(Outcome {
            step: step.clone(),
            detail: outcome.map_err(|e| format!("{e:#}")),
        });
    }
    Ok(outcomes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::sample;
    use std::cell::Cell;

    #[test]
    fn library_roundtrip_preserves_order_and_rejects_duplicate_names_and_unsafe_steps() {
        let mut profile = Profile {
            name: "Studio".into(),
            ..Default::default()
        };
        let le = sample(Kind::Le, "le1");
        let classic = sample(Kind::Classic, "classic");
        profile.set(&le, Some(Action::KeepLe));
        profile.set(&classic, Some(Action::Check));
        profile.set(&le, Some(Action::Release));
        assert_eq!(
            profile.steps,
            [le.step(Action::Release), classic.step(Action::Check)]
        );
        let mut library = Library::default();
        library.profiles.push(profile.clone());
        assert_eq!(
            Library::decode(&serde_json::to_vec(&library).unwrap()).unwrap(),
            library
        );
        profile.name = "STUDIO".into();
        library.profiles.push(profile.clone());
        assert!(Library::decode(&serde_json::to_vec(&library).unwrap()).is_err());
        profile.steps.push(le.step(Action::KeepLe));
        assert!(profile.validate().is_err());
        profile.steps = vec![classic.step(Action::KeepLe)];
        assert!(profile.validate().is_err());
        assert!(Library::decode(br#"{"version":2,"profiles":[]}"#).is_err());
    }

    #[test]
    fn profiles_match_ids_not_names_and_skip_missing_or_unsupported_devices() {
        let current = sample(Kind::Le, "current");
        let stale = sample(Kind::Le, "missing");
        let classic = sample(Kind::Classic, "speaker");
        let check = sample(Kind::Le, "observe");
        let profile = Profile {
            name: "Desk".into(),
            steps: vec![
                stale.step(Action::KeepLe),
                classic.step(Action::ReceiveAudio),
                current.step(Action::KeepLe),
                check.step(Action::Check),
            ],
        };
        let mut opened = vec![];
        let result = apply(
            &profile,
            &[current, classic, check],
            || false,
            |op| {
                let Operation::Open(d) = op else {
                    panic!("Unexpected release")
                };
                opened.push(d.key.id.clone());
                Ok("Requested".into())
            },
        )
        .unwrap();
        assert_eq!(opened, ["current"]);
        assert_eq!(
            result.iter().map(|r| r.detail.is_ok()).collect::<Vec<_>>(),
            [false, false, true, true]
        );
    }

    #[test]
    fn mixed_profile_opens_current_audio_interface_and_observes_unknown_status_without_connecting()
    {
        let mut phone = sample(Kind::Classic, "phone");
        phone.audio_source = Some("previous-interface".into());
        let mut keyboard = sample(Kind::Classic, "keyboard");
        keyboard.connected = None;
        let profile = Profile {
            name: "Listen".into(),
            steps: vec![
                phone.step(Action::ReceiveAudio),
                keyboard.step(Action::Check),
            ],
        };
        phone.audio_source = Some("current-interface".into());
        let mut opened = vec![];
        let results = apply(
            &profile,
            &[keyboard, phone],
            || false,
            |op| {
                let Operation::Open(device) = op else {
                    bail!("Unexpected release")
                };
                opened.push(device.audio_source.clone().unwrap());
                Ok("Audio open".into())
            },
        )
        .unwrap();
        assert_eq!(opened, ["current-interface"]);
        assert!(results[1].detail.as_ref().unwrap().contains("Unknown"));
    }

    #[test]
    fn a_failed_step_does_not_block_release_and_cancel_prevents_later_opens() {
        let a = sample(Kind::Le, "a");
        let b = sample(Kind::Le, "b");
        let old = sample(Kind::Le, "old");
        let profile = Profile {
            name: "Move".into(),
            steps: vec![
                a.step(Action::KeepLe),
                old.step(Action::Release),
                b.step(Action::KeepLe),
            ],
        };
        let stop = Cell::new(false);
        let results = apply(
            &profile,
            &[a, b],
            || stop.get(),
            |op| match op {
                Operation::Open(d) => {
                    assert_eq!(d.key.id, "a");
                    bail!("Not supported")
                }
                Operation::Release(key) => {
                    assert_eq!(key, &old.key);
                    stop.set(true);
                    Ok("Released".into())
                }
            },
        )
        .unwrap();
        assert!(results[0].detail.is_err());
        assert!(results[1].detail.is_ok());
        assert!(
            results[2]
                .detail
                .as_ref()
                .unwrap_err()
                .contains("Cancelled")
        );
    }
}
