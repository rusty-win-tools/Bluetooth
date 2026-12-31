use crate::{
    battery,
    devices::{AudioSource, Device, Inventory, Key, Kind, audio_id, percentage},
    winrt::Wait,
};
use anyhow::{Context, Result};
use std::{collections::HashSet, time::Instant};
use windows::{
    Devices::{
        Bluetooth::{BluetoothAdapter, BluetoothDevice, BluetoothLEDevice},
        Enumeration::{DeviceInformation, DeviceInformationCollection, DeviceInformationKind},
        Radios::RadioState,
    },
    Foundation::IPropertyValue,
    Media::Audio::AudioPlaybackConnection,
    core::{HSTRING, Interface},
};
use windows_collections::IIterable;

const ADDRESS: &str = "System.Devices.Aep.DeviceAddress";
const CONNECTED: &str = "System.Devices.Aep.IsConnected";
const PAIRED: &str = "System.Devices.Aep.IsPaired";
const CONTAINER: &str = "System.Devices.Aep.ContainerId";
const DEVICE_CONTAINER: &str = "System.Devices.ContainerId";
const BATTERY: &str = "System.Devices.BatteryLife";

fn property(device: &DeviceInformation, key: &str) -> Option<IPropertyValue> {
    device
        .Properties()
        .ok()?
        .Lookup(&HSTRING::from(key))
        .ok()?
        .cast()
        .ok()
}

fn container(device: &DeviceInformation) -> Option<u128> {
    [CONTAINER, DEVICE_CONTAINER].iter().find_map(|name| {
        let value = property(device, name)?;
        let guid = value.GetGuid().ok().map(|id| id.to_u128()).or_else(|| {
            let id = value.GetString().ok()?.to_string_lossy();
            let hex = id.trim_matches(['{', '}']).replace('-', "");
            (hex.len() == 32)
                .then(|| u128::from_str_radix(&hex, 16).ok())
                .flatten()
        })?;
        (guid != 0 && guid != u64::MAX as u128).then_some(guid)
    })
}

fn address(device: &DeviceInformation) -> Option<String> {
    let address = property(device, ADDRESS)?
        .GetString()
        .ok()?
        .to_string_lossy();
    (!address.is_empty()).then_some(address)
}

fn charge(device: &DeviceInformation) -> Option<u8> {
    let value = property(device, BATTERY)?;
    let level = value
        .GetUInt32()
        .or_else(|_| value.GetUInt16().map(u32::from))
        .or_else(|_| value.GetUInt8().map(u32::from))
        .ok()?;
    percentage(level)
}

fn query(
    wait: &Wait<'_>,
    selector: &HSTRING,
    endpoints: bool,
) -> Result<DeviceInformationCollection> {
    wait.check()?;
    let props: IIterable<HSTRING> = [
        ADDRESS,
        CONNECTED,
        PAIRED,
        CONTAINER,
        DEVICE_CONTAINER,
        BATTERY,
    ]
    .into_iter()
    .map(HSTRING::from)
    .collect::<Vec<_>>()
    .into();
    let operation = if endpoints {
        DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
            selector,
            &props,
            DeviceInformationKind::AssociationEndpoint,
        )?
    } else {
        DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(selector, &props)?
    };
    wait.get(operation)
}

fn paired(wait: &Wait<'_>, kind: Kind) -> Result<Vec<Device>> {
    let selector = match kind {
        Kind::Classic => BluetoothDevice::GetDeviceSelectorFromPairingState(true)?,
        Kind::Le => BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)?,
    };
    let mut found = vec![];
    let mut ids = HashSet::new();
    for info in query(wait, &selector, true)? {
        wait.check()?;
        if property(&info, PAIRED).and_then(|p| p.GetBoolean().ok()) == Some(false) {
            continue;
        }
        let id = info.Id()?.to_string_lossy();
        if id.is_empty() || !ids.insert(id.clone()) {
            continue;
        }
        let name = info.Name().unwrap_or_default().to_string_lossy();
        let mut name: String = name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(160)
            .collect();
        if name.trim().is_empty() {
            name = format!("Unnamed {} device", kind.label());
        }
        found.push(Device {
            key: Key { id, kind },
            name,
            address: address(&info),
            container: container(&info),
            connected: property(&info, CONNECTED).and_then(|p| p.GetBoolean().ok()),
            system_battery: charge(&info),
            audio_source: None,
        });
    }
    Ok(found)
}

fn audio_sources(wait: &Wait<'_>) -> Result<Vec<AudioSource>> {
    let selector = AudioPlaybackConnection::GetDeviceSelector()?;
    let endpoints = selector.to_string_lossy().contains("System.Devices.Aep.");
    let mut sources = vec![];
    for info in query(wait, &selector, endpoints)? {
        sources.push(AudioSource {
            id: info.Id()?.to_string_lossy(),
            address: address(&info),
            container: container(&info),
        });
    }
    Ok(sources)
}

fn radio(wait: &Wait<'_>) -> Result<String> {
    wait.check()?;
    let adapter = wait
        .get(BluetoothAdapter::GetDefaultAsync()?)
        .context("No default Bluetooth adapter available")?;
    let capabilities = match (
        adapter.IsClassicSupported()?,
        adapter.IsLowEnergySupported()?,
    ) {
        (true, true) => "Classic + LE",
        (false, true) => "LE",
        (true, false) => "Classic",
        _ => "No supported transport",
    };
    let power = match wait.get(adapter.GetRadioAsync()?)?.State()? {
        RadioState::On => "On",
        RadioState::Off => "Off",
        RadioState::Disabled => "Disabled",
        _ => "Unknown",
    };
    Ok(format!("{power}  ·  {capabilities}"))
}

pub fn refresh(wait: &Wait<'_>) -> Result<Inventory> {
    let mut warnings = vec![];
    let mut devices = vec![];
    for kind in [Kind::Classic, Kind::Le] {
        wait.check()?;
        match paired(wait, kind) {
            Ok(found) => devices.extend(found),
            Err(e) => warnings.push(format!("{} enumeration unavailable: {e:#}", kind.label())),
        }
    }
    wait.check()?;
    if devices.iter().any(|d| d.key.kind == Kind::Classic) {
        match audio_sources(wait) {
            Ok(sources) => {
                for device in &mut devices {
                    device.audio_source = audio_id(device, &sources);
                }
            }
            Err(e) => warnings.push(format!("Windows audio receiver unavailable: {e:#}")),
        }
    }
    let missing = devices
        .iter()
        .filter(|d| d.system_battery.is_none())
        .filter_map(|d| d.container)
        .collect();
    match battery::driver_levels(&missing, wait) {
        Ok(levels) => {
            for device in &mut devices {
                if device.system_battery.is_none() {
                    device.system_battery = device.container.and_then(|c| levels.get(&c).copied());
                }
            }
        }
        Err(e) => warnings.push(format!("Driver battery properties unavailable: {e:#}")),
    }
    let radio = radio(wait).unwrap_or_else(|e| {
        warnings.push(format!("Cannot read radio: {e:#}"));
        "Unknown".to_owned()
    });
    wait.check()?;
    devices.sort_by_cached_key(|d| {
        (
            d.connected != Some(true),
            d.name.to_lowercase(),
            d.key.kind.label(),
        )
    });
    Ok(Inventory {
        devices,
        warnings,
        radio,
        refreshed: Instant::now(),
    })
}
