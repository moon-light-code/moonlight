//! Read-only Windows audio checks. Match physical controllers by container,
//! including disabled outputs, without opening HID handles or playing sound.
pub(crate) mod feedback;

use anyhow::{Result, ensure};
use serde::Serialize;
use windows::Win32::{
    Devices::{
        DeviceAndDriverInstallation::*,
        FunctionDiscovery::PKEY_Device_ContainerId,
        Properties::{DEVPKEY_Device_ContainerId, DEVPROP_TYPE_GUID, DEVPROPTYPE},
    },
    Foundation::RPC_E_CHANGED_MODE,
    Media::Audio::{Endpoints::IAudioEndpointVolume, *},
    System::Com::{
        StructuredStorage::{PropVariantClear, PropVariantToGUID},
        *,
    },
};
use windows::core::{GUID, HSTRING, PCWSTR, w};

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum State {
    Bluetooth,
    Missing,
    Disabled,
    Active,
    Unknown,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PadAudio {
    edge: bool,
    state: State,
    channels: Option<u16>,
    rate: Option<u32>,
    muted: Option<bool>,
    volume: Option<u8>,
    primary: bool,
    // Per-launch sequence number. Neither PnP IDs nor device paths go to the UI.
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<u32>,
}

impl PadAudio {
    fn new(edge: bool, state: State) -> Self {
        Self {
            edge,
            state,
            channels: None,
            rate: None,
            muted: None,
            volume: None,
            primary: false,
            session: None,
        }
    }
}

// Match Sony physical USB devices and Bluetooth HID collections. Ignore
// composite USB interfaces, virtual HID mirrors and unrelated audio devices.
fn controller(instance: &str) -> Option<(bool, bool)> {
    let upper = instance.to_ascii_uppercase();
    let mut parts = upper.split('\\');
    let bus = parts.next()?;
    let device = parts.next()?;
    let (bt, product) = if bus == "USB" && !device.contains("&MI_") {
        (false, device.strip_prefix("VID_054C&PID_")?)
    } else if bus == "HID" && device.starts_with("{00001124-") {
        (true, device.split_once("_VID&0002054C_PID&")?.1)
    } else {
        return None;
    };
    match product.split('&').next()? {
        "0CE6" => Some((false, bt)),
        "0DF2" => Some((true, bt)),
        _ => None,
    }
}

#[tauri::command]
pub(crate) async fn dualsense_audio(
    state: tauri::State<'_, crate::Launcher>,
) -> crate::Reply<Vec<PadAudio>> {
    let feedback = state.feedback.clone();
    tauri::async_runtime::spawn_blocking(move || crate::reply(inspect(&feedback)))
        .await
        .map_err(|error| error.to_string())?
}

fn devices(bus: PCWSTR) -> Result<Vec<String>> {
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    // The list can grow between calls during a hotplug.
    for _ in 0..3 {
        let mut size = 0;
        // SAFETY: bus is a static null-terminated USB or HID literal.
        unsafe {
            ensure!(
                CM_Get_Device_ID_List_SizeW(&mut size, bus, flags) == CR_SUCCESS,
                "Device list size unavailable"
            );
            let mut buf = vec![0; size as usize];
            match CM_Get_Device_ID_ListW(bus, &mut buf, flags) {
                CR_BUFFER_SMALL => continue,
                CR_SUCCESS => {
                    return Ok(buf
                        .split(|&c| c == 0)
                        .take_while(|s| !s.is_empty())
                        .map(String::from_utf16_lossy)
                        .collect());
                }
                _ => anyhow::bail!("Device list unavailable"),
            }
        }
    }
    anyhow::bail!("Device list changed")
}

fn container(instance: &str) -> Option<GUID> {
    let mut node = 0;
    let mut guid = GUID::zeroed();
    let mut ty = DEVPROPTYPE::default();
    let mut size = size_of::<GUID>() as u32;
    // SAFETY: The writable buffer is exactly the size of the GUID.
    unsafe {
        if CM_Locate_DevNodeW(
            &mut node,
            &HSTRING::from(instance),
            CM_LOCATE_DEVNODE_NORMAL,
        ) != CR_SUCCESS
            || CM_Get_DevNode_PropertyW(
                node,
                &DEVPKEY_Device_ContainerId,
                &mut ty,
                Some((&raw mut guid).cast()),
                &mut size,
                0,
            ) != CR_SUCCESS
            || ty != DEVPROP_TYPE_GUID
            || size as usize != size_of::<GUID>()
            || guid == GUID::zeroed()
        {
            return None;
        }
    }
    Some(guid)
}

fn output_container(device: &IMMDevice) -> Option<GUID> {
    // SAFETY: clear the property even when it cannot be decoded.
    unsafe {
        let mut prop = device
            .OpenPropertyStore(STGM_READ)
            .ok()?
            .GetValue(&PKEY_Device_ContainerId)
            .ok()?;
        let id = PropVariantToGUID(&prop).ok();
        let _ = PropVariantClear(&mut prop);
        id
    }
}

fn read_output(device: &IMMDevice, pad: &mut PadAudio) {
    // SAFETY: read only the shared mix format and endpoint controls.
    // No stream is initialized. Release the COM task allocation once.
    unsafe {
        if let Ok(client) = device.Activate::<IAudioClient>(CLSCTX_ALL, None)
            && let Ok(ptr) = client.GetMixFormat()
            && !ptr.is_null()
        {
            pad.channels = Some((*ptr).nChannels);
            pad.rate = Some((*ptr).nSamplesPerSec);
            CoTaskMemFree(Some(ptr.cast()));
        }
        if let Ok(volume) = device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
            pad.muted = volume.GetMute().ok().map(|v| v.as_bool());
            pad.volume = volume
                .GetMasterVolumeLevelScalar()
                .ok()
                .map(|v| (v * 100.).ceil() as u8);
        }
    }
}

fn inspect(feedback: &feedback::Control) -> Result<Vec<PadAudio>> {
    let mut pads = Vec::new();
    for instance in devices(w!("USB"))?.into_iter().chain(devices(w!("HID"))?) {
        let Some((edge, bt)) = controller(&instance) else {
            continue;
        };
        let id = container(&instance);
        if id.is_some() && pads.iter().any(|(other, _)| *other == id) {
            continue;
        }
        let state = if bt {
            State::Bluetooth
        } else if id.is_none() {
            State::Unknown
        } else {
            State::Missing
        };
        pads.push((id, PadAudio::new(edge, state)));
    }
    feedback.identify(&mut pads);
    if pads.iter().any(|(_, pad)| pad.state == State::Missing) {
        with_com(|| scan_outputs(&mut pads))?;
    }
    Ok(pads.into_iter().map(|(_, pad)| pad).collect())
}

fn with_com<T>(run: impl FnOnce() -> Result<T>) -> Result<T> {
    // SAFETY: balance every successful initialization, including S_FALSE.
    // A worker in an existing apartment can use that apartment instead.
    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if init != RPC_E_CHANGED_MODE {
        init.ok()?;
    }
    let result = run();
    if init.is_ok() {
        unsafe { CoUninitialize() };
    }
    result
}

fn scan_outputs(pads: &mut [(Option<GUID>, PadAudio)]) -> Result<()> {
    // SAFETY: all interfaces stay on this initialized thread.
    unsafe {
        let audio: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        // A communications-only default is common and does not reroute game audio.
        let defaults = [eConsole, eMultimedia].map(|role| {
            audio
                .GetDefaultAudioEndpoint(eRender, role)
                .ok()
                .as_ref()
                .and_then(output_container)
        });
        let outputs = audio.EnumAudioEndpoints(
            eRender,
            DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0),
        )?;
        for i in 0..outputs.GetCount()? {
            let Ok(device) = outputs.Item(i) else {
                continue;
            };
            let Some(id) = output_container(&device) else {
                continue;
            };
            let Some((_, pad)) = pads.iter_mut().find(|(owner, _)| *owner == Some(id)) else {
                continue;
            };
            if pad.state == State::Bluetooth || pad.state == State::Active {
                continue;
            }
            match device.GetState() {
                Ok(DEVICE_STATE_ACTIVE) => {
                    pad.state = State::Active;
                    pad.primary = defaults.contains(&Some(id));
                    read_output(&device, pad);
                }
                Ok(DEVICE_STATE_DISABLED) => pad.state = State::Disabled,
                _ => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_physical_dualsense_and_edge() {
        assert_eq!(controller(r"USB\VID_054C&PID_0ce6\a"), Some((false, false)));
        assert_eq!(controller(r"USB\VID_054C&PID_0DF2\b"), Some((true, false)));
        assert_eq!(
            controller(r"HID\{00001124-0000-1000-8000-00805f9b34fb}_VID&0002054c_PID&0DF2&Col01\c"),
            Some((true, true))
        );
        for s in [
            r"USB\VID_054C&PID_0DF2&MI_03\a",
            r"HID\VID_054C&PID_0CE6\v",
            r"USB\VID_054C&PID_09CC\d",
            r"USB\VID_1234&PID_0CE6\d",
        ] {
            assert_eq!(controller(s), None);
        }
    }

    #[test]
    #[ignore = "read the current Windows playback configuration"]
    fn live_audio() {
        println!(
            "{}",
            serde_json::to_string(&inspect(&feedback::Control::default()).unwrap()).unwrap()
        );
    }
}
