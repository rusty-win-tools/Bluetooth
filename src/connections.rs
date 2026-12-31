use crate::{
    devices::{Device, Key, Kind},
    profiles::{Action, MAX_STEPS, Operation, Step},
    winrt::Wait,
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashMap;
use windows::{
    Devices::Bluetooth::{
        BluetoothDeviceId,
        GenericAttributeProfile::{GattSession, GattSessionStatus},
    },
    Media::Audio::{
        AudioPlaybackConnection, AudioPlaybackConnectionOpenResultStatus,
        AudioPlaybackConnectionState,
    },
    core::HSTRING,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    LeActive,
    LeWaiting,
    AudioOpen,
    Closed,
    Unknown,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::LeActive => "GATT active",
            Self::LeWaiting => "LE requested · waiting",
            Self::AudioOpen => "Audio connection open",
            Self::Closed => "Closed · release or retry",
            Self::Unknown => "State unavailable",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Held {
    pub step: Step,
    pub state: State,
}

enum Connection {
    Le(GattSession),
    Audio(AudioPlaybackConnection),
}

impl Connection {
    fn state(&self) -> State {
        match self {
            Self::Le(session) => match (session.MaintainConnection(), session.SessionStatus()) {
                (Ok(true), Ok(GattSessionStatus::Active)) => State::LeActive,
                (Ok(true), Ok(GattSessionStatus::Closed)) => State::LeWaiting,
                (Ok(false), _) => State::Closed,
                _ => State::Unknown,
            },
            Self::Audio(audio) => match audio.State() {
                Ok(AudioPlaybackConnectionState::Opened) => State::AudioOpen,
                Ok(AudioPlaybackConnectionState::Closed) => State::Closed,
                _ => State::Unknown,
            },
        }
    }

    fn open(wait: &Wait<'_>, device: &Device) -> Result<Self> {
        wait.check()?;
        match device.key.kind {
            Kind::Le => {
                let id = BluetoothDeviceId::FromId(&HSTRING::from(device.key.id.as_str()))
                    .context("Windows cannot use this endpoint for GATT")?;
                ensure!(id.IsLowEnergyDevice()?, "Not an LE endpoint.");
                let session = wait
                    .get(GattSession::FromDeviceIdAsync(&id)?)
                    .context("Cannot create a GATT session for this device")?;
                let start = (|| -> Result<()> {
                    ensure!(
                        session.CanMaintainConnection()?,
                        "This device or driver cannot maintain an LE connection."
                    );
                    wait.check()?;
                    session.SetMaintainConnection(true)?;
                    ensure!(
                        session.MaintainConnection()?,
                        "Windows did not accept the connection request."
                    );
                    Ok(())
                })();
                if let Err(e) = start {
                    let _ = session.Close();
                    return Err(e);
                }
                Ok(Self::Le(session))
            }
            Kind::Classic => {
                let id = device
                    .audio_source
                    .as_deref()
                    .context("Not a supported audio source.")?;
                let audio = AudioPlaybackConnection::TryCreateFromId(&HSTRING::from(id))
                    .context("This device is unavailable for incoming audio")?;
                let open = (|| -> Result<()> {
                    wait.action(audio.StartAsync()?)?;
                    let result = wait.get(audio.OpenAsync()?)?;
                    match result.Status()? {
                        AudioPlaybackConnectionOpenResultStatus::Success => Ok(()),
                        AudioPlaybackConnectionOpenResultStatus::DeniedBySystem => {
                            bail!("Audio reception was denied by Windows.")
                        }
                        AudioPlaybackConnectionOpenResultStatus::RequestTimedOut => {
                            bail!("The audio source did not respond.")
                        }
                        _ => bail!(
                            "Windows could not open incoming audio ({:?}).",
                            result.ExtendedError()?
                        ),
                    }
                })();
                if let Err(e) = open {
                    let _ = audio.Close();
                    return Err(e);
                }
                Ok(Self::Audio(audio))
            }
        }
    }

    fn close(self) -> Result<()> {
        match self {
            Self::Le(session) => {
                let stop = session.SetMaintainConnection(false);
                let close = session.Close();
                stop?;
                close?;
            }
            Self::Audio(audio) => audio.Close()?,
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Connections(HashMap<Key, (Step, Connection)>);

impl Connections {
    pub fn snapshot(&self) -> Vec<Held> {
        let mut held = self
            .0
            .values()
            .map(|(step, connection)| Held {
                step: step.clone(),
                state: connection.state(),
            })
            .collect::<Vec<_>>();
        held.sort_by(|a, b| {
            a.step
                .name
                .cmp(&b.step.name)
                .then(a.step.key.id.cmp(&b.step.key.id))
        });
        held
    }

    pub fn run(&mut self, wait: &Wait<'_>, operation: Operation<'_>) -> Result<String> {
        wait.check()?;
        match operation {
            Operation::Release(key) => {
                let Some((_, connection)) = self.0.remove(key) else {
                    return Ok("No session held by this app. Nothing to release.".into());
                };
                connection
                    .close()
                    .context("Windows did not confirm release")?;
                Ok("App session released. Windows or another app may stay connected.".into())
            }
            Operation::Open(device) => {
                let key = &device.key;
                if let Some((_, previous)) = self.0.get(key) {
                    let state = previous.state();
                    if !matches!(state, State::Closed | State::Unknown) {
                        return Ok(format!("Already held: {}.", state.label()));
                    }
                }
                if let Some((_, old)) = self.0.remove(key) {
                    old.close().context("Cannot release the previous session")?;
                }
                ensure!(
                    self.0.len() < MAX_STEPS,
                    "Release a session first (maximum {MAX_STEPS})."
                );
                let action = device
                    .control()
                    .context("No app-managed connection supported.")?;
                let connection = Connection::open(wait, device)?;
                let state = connection.state();
                self.0
                    .insert(key.clone(), (device.step(action), connection));
                Ok(state.label().into())
            }
        }
    }

    pub fn release_steps(&self) -> Vec<Step> {
        self.0
            .values()
            .map(|(step, _)| Step {
                action: Action::Release,
                ..step.clone()
            })
            .collect()
    }
}

impl Drop for Connections {
    fn drop(&mut self) {
        for (_, connection) in self.0.drain().map(|(_, value)| value) {
            let _ = connection.close();
        }
    }
}
