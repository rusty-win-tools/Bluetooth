use crate::{devices::percentage, winrt::Wait};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{HashMap, HashSet};
use windows::{
    Devices::Bluetooth::{
        BluetoothCacheMode, BluetoothLEDevice,
        GenericAttributeProfile::{
            GattCharacteristicUuids, GattCommunicationStatus, GattDeviceService, GattServiceUuids,
        },
    },
    Storage::Streams::DataReader,
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA, SetupDiEnumDeviceInfo,
                SetupDiGetClassDevsW, SetupDiGetDevicePropertyW,
            },
            Properties::{
                DEVPKEY_Device_ContainerId, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID,
                DEVPROP_TYPE_UINT32, DEVPROPTYPE,
            },
        },
        Foundation::{DEVPROPKEY, ERROR_NO_MORE_ITEMS},
    },
    core::{GUID, HRESULT, HSTRING, Owned, PCWSTR},
};
use windows_future::IAsyncOperation;

const BATTERY_PERCENT: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
    pid: 2,
};

fn property(
    set: HDEVINFO,
    device: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
    data: &mut [u8],
) -> Option<(DEVPROPTYPE, u32)> {
    let mut kind = DEVPROPTYPE::default();
    let mut size = 0;
    unsafe {
        SetupDiGetDevicePropertyW(set, device, key, &mut kind, Some(data), Some(&mut size), 0)
            .ok()?;
    }
    Some((kind, size))
}

fn container_id(raw: [u8; 16]) -> u128 {
    let [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p] = raw;
    GUID::from_values(
        u32::from_le_bytes([a, b, c, d]),
        u16::from_le_bytes([e, f]),
        u16::from_le_bytes([g, h]),
        [i, j, k, l, m, n, o, p],
    )
    .to_u128()
}

pub fn driver_levels(wanted: &HashSet<u128>, wait: &Wait<'_>) -> Result<HashMap<u128, u8>> {
    let mut readings = HashMap::<u128, u8>::new();
    if wanted.is_empty() {
        return Ok(readings);
    }
    // Read the local PnP property store only, not a Bluetooth inquiry.
    let set = unsafe {
        Owned::new(SetupDiGetClassDevsW(
            None,
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_ALLCLASSES,
        )?)
    };
    for index in 0.. {
        wait.check()?;
        let mut device = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        if let Err(e) = unsafe { SetupDiEnumDeviceInfo(*set, index, &mut device) } {
            if e.code() == HRESULT::from_win32(ERROR_NO_MORE_ITEMS.0) {
                break;
            }
            return Err(e.into());
        }
        let mut raw = [0; 16];
        if property(*set, &device, &DEVPKEY_Device_ContainerId, &mut raw)
            != Some((DEVPROP_TYPE_GUID, 16))
        {
            continue;
        }
        let container = container_id(raw);
        if !wanted.contains(&container) {
            continue;
        }
        let mut bytes = [0; 4];
        let value = match property(*set, &device, &BATTERY_PERCENT, &mut bytes) {
            Some((DEVPROP_TYPE_BYTE, 1)) => u32::from(bytes[0]),
            Some((DEVPROP_TYPE_UINT32, 4)) => u32::from_le_bytes(bytes),
            _ => continue,
        };
        if let Some(percent) = percentage(value) {
            readings
                .entry(container)
                .and_modify(|old| *old = (*old).min(percent))
                .or_insert(percent);
        }
    }
    Ok(readings)
}

pub type Query = IAsyncOperation<BluetoothLEDevice>;

pub fn begin(id: &str) -> Result<Query> {
    // Initiate access on the UI apartment so Windows can show its consent prompt.
    Ok(BluetoothLEDevice::FromIdAsync(&HSTRING::from(id))?)
}

fn successful(status: GattCommunicationStatus) -> Result<()> {
    match status {
        GattCommunicationStatus::Success => Ok(()),
        GattCommunicationStatus::AccessDenied => {
            bail!("Windows denied access to the battery service.")
        }
        GattCommunicationStatus::Unreachable => {
            bail!("Device unreachable. Wake it and check power, range and pairing.")
        }
        GattCommunicationStatus::ProtocolError => bail!("The device rejected the GATT request."),
        other => bail!("GATT operation failed (status {}).", other.0),
    }
}

fn read_service(wait: &Wait<'_>, service: &GattDeviceService) -> Result<u8> {
    let characteristics = wait.get(service.GetCharacteristicsForUuidWithCacheModeAsync(
        GattCharacteristicUuids::BatteryLevel()?,
        BluetoothCacheMode::Uncached,
    )?)?;
    successful(characteristics.Status()?)?;
    let chars = characteristics.Characteristics()?;
    ensure!(
        chars.Size()? > 0,
        "Battery Level characteristic not exposed."
    );
    let read = wait.get(
        chars
            .GetAt(0)?
            .ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)?,
    )?;
    successful(read.Status()?)?;
    let buffer = read.Value()?;
    ensure!(
        buffer.Length()? == 1,
        "Expected one standard Battery Level byte."
    );
    let byte = DataReader::FromBuffer(&buffer)?.ReadByte()?;
    percentage(u32::from(byte)).context("The device returned an invalid or unknown battery level.")
}

pub fn read(query: Query, wait: &Wait<'_>) -> Result<u8> {
    let device = wait
        .get(query)
        .context("Could not access the paired LE device. Check Windows permissions")?;
    let result = (|| {
        ensure!(
            device.DeviceInformation()?.Pairing()?.IsPaired()?,
            "This device is no longer paired."
        );
        let services = wait.get(device.GetGattServicesForUuidWithCacheModeAsync(
            GattServiceUuids::Battery()?,
            BluetoothCacheMode::Uncached,
        )?)?;
        successful(services.Status()?)?;
        let services = services.Services()?;
        let mut reading = Err(anyhow::anyhow!(
            "No standard GATT Battery Service. Windows or the manufacturer may still report a level."
        ));
        for i in 0..services.Size()? {
            wait.check()?;
            let service = services.GetAt(i)?;
            reading = read_service(wait, &service);
            let _ = service.Close();
            if reading.is_ok() {
                break;
            }
        }
        reading
    })();
    let _ = device.Close();
    result
}

#[test]
fn pnp_container_guid_uses_windows_byte_order() {
    let raw = [
        0x31, 0xa3, 0x2e, 0x9f, 0xbb, 0xaa, 0xdd, 0xcc, 1, 2, 3, 4, 5, 6, 7, 8,
    ];
    assert_eq!(container_id(raw), 0x9f2ea331_aabb_ccdd_0102_030405060708);
}
