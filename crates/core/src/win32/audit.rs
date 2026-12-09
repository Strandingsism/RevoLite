//! Pure Win32 strictly read-only deep hardware audit collectors:
//! - Full `HKLM\SOFTWARE\OEM\GamingCenter2\ItemSupport` registry enumeration
//! - Present ITE (`VID_048D`) HID peripheral enumeration via `cfgmgr32`
//! - Non-blocking WMI `AcpiTest_EventULong` + EC hotkey change watcher

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use windows::core::{BSTR, PCWSTR, PWSTR, VARIANT};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW,
    CM_Locate_DevNodeW, CM_GETIDLIST_FILTER_PRESENT, CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_FriendlyName, DEVPROPTYPE,
};
use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_PKT_PRIVACY, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_BINARY,
    REG_DWORD, REG_EXPAND_SZ, REG_QWORD, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_NONSYSTEM_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
};

use crate::audit::{
    parse_vid_pid, AuditEventRecord, EventWatchSummary, HidDeviceInfo, HOTKEY_WATCH_EC_ADDRS,
};
use crate::spec::lookup_register;
use crate::traits::EcBus;

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Enumerates all values under `HKLM\SOFTWARE\OEM\GamingCenter2\ItemSupport` (strictly read-only).
pub fn enumerate_item_support_registry() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let wkey = wide(r"SOFTWARE\OEM\GamingCenter2\ItemSupport");
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(wkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if status.is_err() {
        return map;
    }

    let mut index: u32 = 0;
    loop {
        let mut name_buf = vec![0u16; 256];
        let mut name_len = name_buf.len() as u32;
        let mut val_type: u32 = 0;
        let mut data_buf = vec![0u8; 1024];
        let mut data_len = data_buf.len() as u32;

        let res = unsafe {
            RegEnumValueW(
                hkey,
                index,
                PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                Some(&mut val_type),
                Some(data_buf.as_mut_ptr()),
                Some(&mut data_len),
            )
        };

        if res == ERROR_NO_MORE_ITEMS {
            break;
        }
        if res == ERROR_MORE_DATA {
            data_buf.resize(data_len as usize + 4, 0);
            name_len = name_buf.len() as u32;
            let retry = unsafe {
                RegEnumValueW(
                    hkey,
                    index,
                    PWSTR(name_buf.as_mut_ptr()),
                    &mut name_len,
                    None,
                    Some(&mut val_type),
                    Some(data_buf.as_mut_ptr()),
                    Some(&mut data_len),
                )
            };
            if retry.is_err() {
                index = index.saturating_add(1);
                continue;
            }
        } else if res.is_err() {
            break;
        }

        let name = String::from_utf16_lossy(&name_buf[..name_len as usize])
            .trim_end_matches('\0')
            .to_string();
        let data = &data_buf[..data_len as usize];
        let formatted = match REG_VALUE_TYPE(val_type) {
            REG_SZ | REG_EXPAND_SZ => {
                let u16s: Vec<u16> = data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&c| u16::from_le_bytes(c))
                    .take_while(|&ch| ch != 0)
                    .collect();
                String::from_utf16_lossy(&u16s).trim().to_string()
            }
            REG_DWORD if data.len() >= 4 => {
                let v = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
                v.to_string()
            }
            REG_QWORD if data.len() >= 8 => {
                let v = u64::from_le_bytes([
                    data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7],
                ]);
                v.to_string()
            }
            REG_BINARY => {
                let hex: String = data.iter().map(|b| format!("{b:02X}")).collect();
                format!("0x{hex}")
            }
            other => format!("<type={}>", other.0),
        };

        if !name.is_empty() {
            map.insert(name, formatted);
        }
        index = index.saturating_add(1);
    }

    unsafe {
        let _ = RegCloseKey(hkey);
    }
    map
}

fn read_devnode_string_prop(
    devinst: u32,
    key: &windows::Win32::Devices::Properties::DEVPROPKEY,
) -> Option<String> {
    let mut prop_type = DEVPROPTYPE(0);
    let mut size: u32 = 0;
    unsafe {
        let _ = CM_Get_DevNode_PropertyW(devinst, key, &mut prop_type, None, &mut size, 0);
        if size < 2 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if CM_Get_DevNode_PropertyW(
            devinst,
            key,
            &mut prop_type,
            Some(buf.as_mut_ptr()),
            &mut size,
            0,
        ) != CR_SUCCESS
        {
            return None;
        }
        let u16s: Vec<u16> = buf
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .take_while(|&ch| ch != 0)
            .collect();
        let s = String::from_utf16_lossy(&u16s).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

/// Enumerates present ITE (`VID_048D`) HID devices via `cfgmgr32` without opening any HID handle.
pub fn enumerate_ite_hid_devices() -> Vec<HidDeviceInfo> {
    let mut out = Vec::new();
    unsafe {
        let mut len: u32 = 0;
        if CM_Get_Device_ID_List_SizeW(&mut len, PCWSTR::null(), CM_GETIDLIST_FILTER_PRESENT)
            != CR_SUCCESS
            || len == 0
        {
            return out;
        }
        let mut list = vec![0u16; len as usize];
        if CM_Get_Device_ID_ListW(PCWSTR::null(), &mut list, CM_GETIDLIST_FILTER_PRESENT)
            != CR_SUCCESS
        {
            return out;
        }

        for slice in list.split(|&c| c == 0) {
            if slice.is_empty() {
                continue;
            }
            let dev_id = String::from_utf16_lossy(slice);
            let upper = dev_id.to_ascii_uppercase();
            if !upper.starts_with(r"HID\VID_048D&") && !upper.starts_with(r"USB\VID_048D&") {
                continue;
            }
            let Some((vid, pid)) = parse_vid_pid(&dev_id) else {
                continue;
            };

            let mut wide_id: Vec<u16> = slice.to_vec();
            wide_id.push(0);
            let mut devinst: u32 = 0;
            let (description, friendly_name) = if CM_Locate_DevNodeW(
                &mut devinst,
                PCWSTR(wide_id.as_ptr()),
                CM_LOCATE_DEVNODE_NORMAL,
            ) == CR_SUCCESS
            {
                (
                    read_devnode_string_prop(devinst, &DEVPKEY_Device_DeviceDesc),
                    read_devnode_string_prop(devinst, &DEVPKEY_Device_FriendlyName),
                )
            } else {
                (None, None)
            };

            out.push(HidDeviceInfo {
                device_id: dev_id,
                vid,
                pid,
                description,
                friendly_name,
            });
        }
    }

    out.sort_by(|a, b| a.device_id.cmp(&b.device_id));
    out.dedup_by(|a, b| a.device_id == b.device_id);
    out
}

unsafe fn open_wmi_event_stream() -> std::result::Result<IEnumWbemClassObject, String> {
    let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)
        .map_err(|e| format!("CoCreateInstance(WbemLocator) failed: {e}"))?;
    let services = locator
        .ConnectServer(
            &BSTR::from(r"root\WMI"),
            &BSTR::new(),
            &BSTR::new(),
            &BSTR::new(),
            0,
            &BSTR::new(),
            None,
        )
        .map_err(|e| format!("ConnectServer(root\\WMI) failed: {e}"))?;

    let _ = CoSetProxyBlanket(
        &services,
        RPC_C_AUTHN_WINNT,
        RPC_C_AUTHZ_NONE,
        None,
        RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
        RPC_C_IMP_LEVEL_IMPERSONATE,
        None,
        EOAC_NONE,
    );

    services
        .ExecNotificationQuery(
            &BSTR::from("WQL"),
            &BSTR::from("SELECT * FROM AcpiTest_EventULong"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
        .map_err(|e| format!("ExecNotificationQuery(AcpiTest_EventULong) failed: {e}"))
}

unsafe fn read_all_wmi_properties(obj: &IWbemClassObject) -> BTreeMap<String, String> {
    let mut props = BTreeMap::new();
    if obj.BeginEnumeration(WBEM_FLAG_NONSYSTEM_ONLY.0).is_ok() {
        loop {
            let mut name = BSTR::new();
            let mut val = VARIANT::default();
            let hr = obj.Next(
                0,
                &mut name,
                &mut val,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            if hr.is_err() || name.is_empty() {
                break;
            }
            props.insert(name.to_string(), val.to_string());
        }
        let _ = obj.EndEnumeration();
    }
    props
}

/// Watches `root\WMI:AcpiTest_EventULong` and focused hotkey/mode EC registers for `duration_s`
/// seconds using short non-blocking timeouts (strictly read-only, never hangs).
pub fn watch_hardware_events_readonly(
    ec_bus: &dyn EcBus,
    duration_s: u64,
    mut on_event: impl FnMut(&AuditEventRecord),
) -> EventWatchSummary {
    let start = Instant::now();
    let deadline = start + Duration::from_secs(duration_s);
    let mut events = Vec::new();

    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let should_uninit = com_hr.is_ok();
    let com_usable = com_hr.is_ok() || com_hr == RPC_E_CHANGED_MODE;

    let (wmi_stream, wmi_error) = if com_usable {
        match unsafe { open_wmi_event_stream() } {
            Ok(stream) => (Some(stream), None),
            Err(err) => (None, Some(err)),
        }
    } else {
        (
            None,
            Some(format!("CoInitializeEx failed (0x{:08X})", com_hr.0 as u32)),
        )
    };
    let wmi_ok = wmi_stream.is_some();

    let mut prev_ec: Option<Vec<u8>> = if ec_bus.is_available() {
        ec_bus.read_bytes(HOTKEY_WATCH_EC_ADDRS).ok()
    } else {
        None
    };

    while Instant::now() < deadline {
        if let Some(ref stream) = wmi_stream {
            let mut objs = [None];
            let mut returned = 0u32;
            let _ = unsafe { stream.Next(200, &mut objs, &mut returned) };
            if returned > 0 {
                if let Some(obj) = objs[0].take() {
                    let props = unsafe { read_all_wmi_properties(&obj) };
                    let rec = AuditEventRecord::WmiEvent {
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        properties: props,
                    };
                    on_event(&rec);
                    events.push(rec);
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(200));
        }

        if let Some(ref mut prev) = prev_ec {
            if let Ok(curr) = ec_bus.read_bytes(HOTKEY_WATCH_EC_ADDRS) {
                if curr.len() == prev.len() {
                    let elapsed_ms = start.elapsed().as_millis() as u64;
                    for (i, (&before, &after)) in prev.iter().zip(curr.iter()).enumerate() {
                        if before != after {
                            let addr = HOTKEY_WATCH_EC_ADDRS[i];
                            let rec = AuditEventRecord::EcChange {
                                elapsed_ms,
                                addr,
                                hex_addr: format!("0x{addr:04X}"),
                                reg_name: lookup_register(addr).map(|m| m.name.to_string()),
                                before,
                                after,
                            };
                            on_event(&rec);
                            events.push(rec);
                        }
                    }
                    *prev = curr;
                }
            }
        }
    }

    drop(wmi_stream);
    if should_uninit {
        unsafe {
            CoUninitialize();
        }
    }

    EventWatchSummary {
        duration_s,
        wmi_event_subscription_ok: wmi_ok,
        wmi_event_error: wmi_error,
        events,
    }
}
