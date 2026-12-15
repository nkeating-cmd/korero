//! Kōrero 1.58 (D1/D2): which devices a meeting records from, and the
//! watcher that keeps them working while it records.
//!
//! Choices are stored by Windows endpoint ID with the friendly name beside it
//! (`settings::MeetingDevice`). The ID survives Windows renaming a device
//! ("Microphone (2- Logitech BRIO)" after a replug); the name is used only
//! when the ID is gone. `meeting_want` is the one lookup the meeting, the
//! device test and the device names shown in the UI all use.

use cpal::traits::{DeviceTrait, HostTrait};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::AppHandle;

use crate::audio_toolkit::list_input_devices;
use crate::meeting_capture::CpalSource;
use crate::meeting_sink::{Opener, Side, Source, SourceLink, Want};
use crate::settings::MeetingDevice;

/// One device in a picker.
#[derive(Serialize, Deserialize, Clone, Debug, Type, PartialEq, Eq)]
pub struct DeviceEntry {
    pub id: String,
    pub name: String,
    /// Windows' current default for this direction.
    pub is_default: bool,
}

/// What the meeting device pickers show.
#[derive(Serialize, Deserialize, Clone, Debug, Type)]
pub struct MeetingDeviceList {
    pub mics: Vec<DeviceEntry>,
    pub outputs: Vec<DeviceEntry>,
    /// The saved meeting microphone; None = the dictation microphone.
    pub mic: Option<MeetingDevice>,
    /// The saved meeting output; None = follow Windows' default.
    pub output: Option<MeetingDevice>,
    /// The dictation microphone's name (None = Windows' default input).
    pub dictation_mic: Option<String>,
}

/// Find a stored device: by endpoint ID first, by friendly name only if the
/// ID is gone.
pub(crate) fn pick<'a>(stored: &MeetingDevice, list: &'a [DeviceEntry]) -> Option<&'a DeviceEntry> {
    list.iter()
        .find(|d| d.id == stored.id)
        .or_else(|| list.iter().find(|d| d.name == stored.name))
}

/// The device a side should record from, from settings.
pub(crate) fn meeting_want(app: &AppHandle, side: Side) -> Want {
    let s = crate::settings::get_settings(app);
    let stored = match side {
        Side::You => s.meeting_mic,
        Side::Others => s.meeting_output,
    };
    match stored {
        Some(d) => Want::Device {
            id: d.id,
            name: d.name,
        },
        None => Want::Default,
    }
}

/// Run `f` on a fresh thread with COM initialised for WASAPI. Tauri command
/// threads may already be in another COM mode, so enumeration never runs on
/// them directly.
fn on_mta<T: Send>(f: impl FnOnce() -> T + Send) -> Option<T> {
    std::thread::scope(|s| {
        s.spawn(|| {
            #[cfg(windows)]
            let _ = wasapi::initialize_mta();
            f()
        })
        .join()
        .ok()
    })
}

/// Active endpoints for one direction, with their IDs.
#[cfg(windows)]
pub(crate) fn endpoints(output: bool) -> Vec<DeviceEntry> {
    use wasapi::{DeviceEnumerator, Direction};
    on_mta(|| {
        let dir = if output {
            Direction::Render
        } else {
            Direction::Capture
        };
        let Ok(en) = DeviceEnumerator::new() else {
            return Vec::new();
        };
        let default = en
            .get_default_device(&dir)
            .ok()
            .and_then(|d| d.get_id().ok());
        let Ok(coll) = en.get_device_collection(&dir) else {
            return Vec::new();
        };
        let mut v = Vec::new();
        for d in &coll {
            let Ok(d) = d else { continue };
            let (Ok(id), Ok(name)) = (d.get_id(), d.get_friendlyname()) else {
                continue;
            };
            v.push(DeviceEntry {
                is_default: Some(&id) == default.as_ref(),
                id,
                name,
            });
        }
        v
    })
    .unwrap_or_default()
}

/// Off Windows there are no endpoint IDs: the cpal name stands in.
#[cfg(not(windows))]
pub(crate) fn endpoints(output: bool) -> Vec<DeviceEntry> {
    let host = cpal::default_host();
    let default = if output {
        host.default_output_device()
    } else {
        host.default_input_device()
    }
    .and_then(|d| d.name().ok());
    let list = if output {
        crate::audio_toolkit::list_output_devices()
    } else {
        list_input_devices()
    };
    list.map(|l| {
        l.into_iter()
            .map(|d| DeviceEntry {
                is_default: Some(&d.name) == default.as_ref(),
                id: d.name.clone(),
                name: d.name,
            })
            .collect()
    })
    .unwrap_or_default()
}

pub(crate) fn device_list(app: &AppHandle) -> MeetingDeviceList {
    let s = crate::settings::get_settings(app);
    MeetingDeviceList {
        mics: endpoints(false),
        outputs: endpoints(true),
        mic: s.meeting_mic,
        output: s.meeting_output,
        dictation_mic: s.selected_microphone,
    }
}

/// The stored choice for an endpoint ID (None = default), with its current
/// friendly name. Errors when no such device is connected.
pub(crate) fn choice_for(side: Side, id: Option<String>) -> Result<Option<MeetingDevice>, String> {
    let Some(id) = id else { return Ok(None) };
    let list = endpoints(side == Side::Others);
    list.into_iter()
        .find(|d| d.id == id)
        .map(|d| {
            Some(MeetingDevice {
                id: d.id,
                name: d.name,
            })
        })
        .ok_or_else(|| "That device isn't connected any more.".to_string())
}

/// The name a side would record from right now, without opening anything.
pub(crate) fn describe(app: &AppHandle, side: Side, want: &Want) -> String {
    match (side, want) {
        (_, Want::Device { id, name }) => {
            let stored = MeetingDevice {
                id: id.clone(),
                name: name.clone(),
            };
            let list = endpoints(side == Side::Others);
            pick(&stored, &list)
                .map(|d| d.name.clone())
                .unwrap_or_else(|| name.clone())
        }
        (Side::You, Want::Default) => crate::settings::get_settings(app)
            .selected_microphone
            .or_else(|| {
                cpal::default_host()
                    .default_input_device()
                    .and_then(|d| d.name().ok())
            })
            .unwrap_or_else(|| "Default microphone".to_string()),
        (Side::Others, Want::Default) => endpoints(true)
            .into_iter()
            .find(|d| d.is_default)
            .map(|d| d.name)
            .or_else(|| {
                cpal::default_host()
                    .default_output_device()
                    .and_then(|d| d.name().ok())
            })
            .unwrap_or_else(|| "Default output".to_string()),
    }
}

/// The real Opener: cpal for microphones, WASAPI loopback for outputs (cpal
/// loopback as the fallback for the default output, as before 1.58).
pub(crate) struct DeviceOpener {
    app: Option<AppHandle>,
}

impl DeviceOpener {
    pub(crate) fn new(app: Option<AppHandle>) -> Self {
        Self { app }
    }

    fn cpal_input(name: &str) -> Option<cpal::Device> {
        list_input_devices()
            .ok()?
            .into_iter()
            .find(|d| d.name == name)
            .map(|d| d.device)
    }

    fn open_mic(&self, want: &Want, link: SourceLink) -> Result<Box<dyn Source>, String> {
        let (device, name, id) = match want {
            Want::Device { id, name } => {
                let stored = MeetingDevice {
                    id: id.clone(),
                    name: name.clone(),
                };
                let list = endpoints(false);
                let found = pick(&stored, &list).cloned();
                // cpal knows devices by friendly name: the current one for
                // this ID, else (ID gone) the stored name.
                let current = found
                    .as_ref()
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| name.clone());
                let dev = Self::cpal_input(&current)
                    .ok_or_else(|| format!("{current} isn't connected."))?;
                (dev, current, found.map(|d| d.id))
            }
            Want::Default => {
                let dictation = self
                    .app
                    .as_ref()
                    .and_then(|a| crate::settings::get_settings(a).selected_microphone);
                match dictation.as_deref().and_then(Self::cpal_input) {
                    Some(d) => {
                        let n = dictation.unwrap_or_default();
                        let id = endpoints(false)
                            .into_iter()
                            .find(|e| e.name == n)
                            .map(|e| e.id);
                        (d, n, id)
                    }
                    None => {
                        let d = cpal::default_host()
                            .default_input_device()
                            .ok_or_else(|| "No input device found".to_string())?;
                        let n = d.name().unwrap_or_else(|_| "Microphone".to_string());
                        let id = endpoints(false)
                            .into_iter()
                            .find(|e| e.is_default)
                            .map(|e| e.id);
                        (d, n, id)
                    }
                }
            }
        };
        Ok(Box::new(CpalSource::open(device, name, id, true, link)?))
    }

    fn open_output(&self, want: &Want, link: SourceLink) -> Result<Box<dyn Source>, String> {
        #[cfg(windows)]
        {
            use crate::meeting_capture_wasapi::WasapiSource;
            let id = match want {
                Want::Device { id, name } => {
                    let stored = MeetingDevice {
                        id: id.clone(),
                        name: name.clone(),
                    };
                    let list = endpoints(true);
                    let found =
                        pick(&stored, &list).ok_or_else(|| format!("{name} isn't connected."))?;
                    Some(found.id.clone())
                }
                Want::Default => None,
            };
            let following = id.is_none();
            match WasapiSource::open(id, link) {
                Ok(s) => return Ok(Box::new(s)),
                Err(crate::meeting_capture_wasapi::OpenFailed(e, Some(link))) if following => {
                    log::warn!("Native WASAPI loopback failed ({e}); trying cpal loopback.");
                    return Self::cpal_loopback(link);
                }
                Err(crate::meeting_capture_wasapi::OpenFailed(e, _)) => return Err(e),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = want;
            Self::cpal_loopback(link)
        }
    }

    fn cpal_loopback(link: SourceLink) -> Result<Box<dyn Source>, String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| "No output device found".to_string())?;
        let name = device.name().unwrap_or_else(|_| "System audio".to_string());
        Ok(Box::new(CpalSource::open(device, name, None, false, link)?))
    }
}

impl Opener for DeviceOpener {
    fn open(&self, side: Side, want: &Want, link: SourceLink) -> Result<Box<dyn Source>, String> {
        match side {
            Side::You => self.open_mic(want, link),
            Side::Others => self.open_output(want, link),
        }
    }

    fn default_id(&self, side: Side) -> Option<String> {
        endpoints(side == Side::Others)
            .into_iter()
            .find(|d| d.is_default)
            .map(|d| d.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, name: &str) -> DeviceEntry {
        DeviceEntry {
            id: id.into(),
            name: name.into(),
            is_default: false,
        }
    }

    #[test]
    fn a_stored_device_is_found_by_id_before_name() {
        let stored = MeetingDevice {
            id: "{brio}".into(),
            name: "Microphone (Logitech BRIO)".into(),
        };
        // Windows renamed the BRIO after a replug, and another device now has
        // the old name: the ID wins.
        let list = vec![
            entry("{other}", "Microphone (Logitech BRIO)"),
            entry("{brio}", "Microphone (2- Logitech BRIO)"),
        ];
        assert_eq!(pick(&stored, &list).unwrap().id, "{brio}");
        // The ID is gone: the name is the fallback.
        let list = vec![entry("{new-id}", "Microphone (Logitech BRIO)")];
        assert_eq!(pick(&stored, &list).unwrap().id, "{new-id}");
        // Neither: not connected.
        assert!(pick(&stored, &[entry("{x}", "Laptop Mic")]).is_none());
    }
}
