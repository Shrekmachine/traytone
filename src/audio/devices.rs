//! Playback devices: listing, finding the configured one again, change notifications.

use crate::lang::{t, tr};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    PKEY_AudioEngine_DeviceFormat, WAVEFORMATEX, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Variant::VT_BLOB;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{
    GUID, HRESULT, HSTRING, IUnknown, PCWSTR, PWSTR, Result, implement, interface,
};

pub struct Device {
    pub id: String,
    pub name: String,
    pub format: String,
    pub is_default: bool,
    pub handle: IMMDevice,
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// The Windows default playback device. Only used for the volume wheel, never for pulses.
pub fn default_device() -> Result<IMMDevice> {
    unsafe { enumerator()?.GetDefaultAudioEndpoint(eRender, eConsole) }
}

/// Windows offers no documented way to change the default device. This interface of the sound
/// settings has been the same since Windows 7, and other tools for this purpose use it as well.
/// Only the position of the methods counts; the unused ones are not declared completely.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn unused_1(&self) -> HRESULT;
    fn unused_2(&self) -> HRESULT;
    fn unused_3(&self) -> HRESULT;
    fn unused_4(&self) -> HRESULT;
    fn unused_5(&self) -> HRESULT;
    fn unused_6(&self) -> HRESULT;
    fn unused_7(&self) -> HRESULT;
    fn unused_8(&self) -> HRESULT;
    fn unused_9(&self) -> HRESULT;
    fn unused_10(&self) -> HRESULT;
    fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}

const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Makes a device the Windows default. The separate default for calls stays as it is.
pub fn set_default(id: &str) -> Result<()> {
    let id = HSTRING::from(id);
    unsafe {
        let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
        for role in [eConsole, eMultimedia] {
            policy
                .set_default_endpoint(PCWSTR(id.as_ptr()), role)
                .ok()?;
        }
    }
    Ok(())
}

/// All active playback devices.
pub fn list() -> Result<Vec<Device>> {
    let enumerator = enumerator()?;
    let default_id = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .and_then(|d| device_id(&d))
        .unwrap_or_default();
    let devices = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)? };
    let count = unsafe { devices.GetCount()? };
    // A device can vanish while we are looking at it; that must not hide the others.
    Ok((0..count)
        .filter_map(|i| describe(unsafe { devices.Item(i).ok()? }, &default_id).ok())
        .collect())
}

fn describe(handle: IMMDevice, default_id: &str) -> Result<Device> {
    let id = device_id(&handle)?;
    let store = unsafe { handle.OpenPropertyStore(STGM_READ)? };
    Ok(Device {
        name: friendly_name(&store)?,
        format: device_format(&store).unwrap_or_else(|| t("unbekannt", "unknown").into()),
        is_default: id == default_id,
        id,
        handle,
    })
}

fn device_id(device: &IMMDevice) -> Result<String> {
    Ok(take_string(unsafe { device.GetId()? }))
}

fn friendly_name(store: &IPropertyStore) -> Result<String> {
    unsafe {
        let mut value = store.GetValue(&PKEY_Device_FriendlyName)?;
        let name = PropVariantToStringAlloc(&value).map(take_string);
        let _ = PropVariantClear(&mut value);
        name
    }
}

/// Copies and frees a string allocated by COM.
fn take_string(s: PWSTR) -> String {
    unsafe {
        let text = s.to_string().unwrap_or_default();
        CoTaskMemFree(Some(s.as_ptr() as *const _));
        text
    }
}

fn device_format(store: &IPropertyStore) -> Option<String> {
    unsafe {
        let mut value = store.GetValue(&PKEY_AudioEngine_DeviceFormat).ok()?;
        let inner = &value.Anonymous.Anonymous;
        let blob = inner.Anonymous.blob;
        let usable = inner.vt == VT_BLOB
            && !blob.pBlobData.is_null()
            && blob.cbSize as usize >= size_of::<WAVEFORMATEX>();
        let text = usable.then(|| {
            let f = blob.pBlobData.cast::<WAVEFORMATEX>().read_unaligned();
            let (rate, channels, bits) = (f.nSamplesPerSec, f.nChannels, f.wBitsPerSample);
            tr!(
                "{rate} Hz, {channels} Kanäle, {bits} Bit",
                "{rate} Hz, {channels} channels, {bits} bit"
            )
        });
        let _ = PropVariantClear(&mut value);
        text
    }
}

/// Position of the configured device among `(id, name)` pairs: by ID first, then by its
/// stored name. The flag tells whether the name was needed.
pub fn find<'a>(
    mut devices: impl Iterator<Item = (&'a str, &'a str)> + Clone,
    id: &str,
    name: &str,
) -> Option<(usize, bool)> {
    if !id.is_empty()
        && let Some(i) = devices
            .clone()
            .position(|(d, _)| d.eq_ignore_ascii_case(id))
    {
        return Some((i, false));
    }
    if name.is_empty() {
        return None;
    }
    let wanted = normalize_name(name);
    devices
        .position(|(_, n)| normalize_name(n) == wanted)
        .map(|i| (i, true))
}

/// Windows numbers re-plugged devices: "Speakers (2- USB Audio)" is "Speakers (USB Audio)".
fn normalize_name(name: &str) -> String {
    let name = name.trim().to_lowercase();
    if let Some((head, tail)) = name.split_once('(')
        && let Some((number, rest)) = tail.split_once("- ")
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
    {
        return format!("{head}({rest}");
    }
    name
}

/// Forwards device changes as window messages. Unregisters on drop.
pub struct Notifications {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl Notifications {
    pub fn register(hwnd: HWND, message: u32) -> Result<Self> {
        let enumerator = enumerator()?;
        let listener = Listener {
            hwnd: hwnd.0 as isize,
            message,
        };
        let client: IMMNotificationClient = listener.into();
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client)? };
        Ok(Self { enumerator, client })
    }
}

impl Drop for Notifications {
    fn drop(&mut self) {
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.client)
        };
    }
}

#[implement(IMMNotificationClient)]
struct Listener {
    hwnd: isize,
    message: u32,
}

impl Listener {
    /// Called on a COM worker thread that must not block, so this only posts.
    fn notify(&self) -> Result<()> {
        let hwnd = HWND(self.hwnd as *mut _);
        let _ = unsafe { PostMessageW(Some(hwnd), self.message, WPARAM(0), LPARAM(0)) };
        Ok(())
    }
}

impl IMMNotificationClient_Impl for Listener_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.notify()
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        self.notify()
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        self.notify()
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eConsole {
            self.notify()
        } else {
            Ok(())
        }
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICES: [(&str, &str); 3] = [
        ("{0.0.0}.{aaa}", "Headphones (USB Audio)"),
        ("{0.0.0}.{bbb}", "Soundbar (3- Generic HDMI)"),
        ("{0.0.0}.{ccc}", "Headphones (Other)"),
    ];

    #[test]
    fn id_wins_over_name() {
        let found = find(
            DEVICES.into_iter(),
            "{0.0.0}.{CCC}",
            "Soundbar (Generic HDMI)",
        );
        assert_eq!(found, Some((2, false)));
    }

    #[test]
    fn falls_back_to_the_name() {
        let found = find(DEVICES.into_iter(), "{gone}", "Soundbar (Generic HDMI)");
        assert_eq!(found, Some((1, true)));
        let found = find(DEVICES.into_iter(), "", "headphones (2- usb audio)");
        assert_eq!(found, Some((0, true)));
    }

    /// Switches the Windows default device for a moment and then back.
    #[test]
    #[ignore = "needs two playback devices"]
    fn default_device_can_be_changed() {
        use windows::Win32::System::Com::COINIT_MULTITHREADED;
        let _com = crate::audio::Com::init(COINIT_MULTITHREADED);
        let default = || list().unwrap().into_iter().find(|d| d.is_default).unwrap();
        let before = default();
        let other = list().unwrap().into_iter().find(|d| !d.is_default).unwrap();
        // Changes nothing, but already needs the undocumented interface.
        set_default(&before.id).unwrap();
        assert_eq!(default().id, before.id);
        let playing = crate::audio::meter::is_playing(&before.handle).unwrap();
        assert!(!playing, "would interrupt the sound on {}", before.name);
        println!("{} -> {} and back", before.name, other.name);
        let switched = set_default(&other.id).map(|()| default().id);
        set_default(&before.id).unwrap();
        assert_eq!(switched.unwrap(), other.id);
        assert_eq!(default().id, before.id);
    }

    #[test]
    fn no_match_is_none() {
        assert_eq!(find(DEVICES.into_iter(), "", ""), None);
        assert_eq!(find(DEVICES.into_iter(), "{gone}", ""), None);
        assert_eq!(find(DEVICES.into_iter(), "{gone}", "Headphones"), None);
    }

    #[test]
    fn name_normalisation_only_drops_the_counter() {
        assert_eq!(normalize_name("TV (12- HDMI)"), "tv (hdmi)");
        assert_eq!(normalize_name("TV (A- HDMI)"), "tv (a- hdmi)");
        assert_eq!(normalize_name("TV (X (2- Y))"), "tv (x (2- y))");
        assert_eq!(normalize_name(" TV "), "tv");
    }
}
