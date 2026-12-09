// MX Master 4 진동: HID++ 2.0 햅틱 기능(0x19B0)의 함수 0x40(play waveform)에 파형 번호를 보낸다.
use std::time::{Duration, Instant};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDP_CAPS, HidD_FreePreparsedData, HidD_GetHidGuid, HidD_GetPreparsedData, HidP_GetCaps, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::PCWSTR;

pub const WAVEFORMS: &[(&str, u8)] = &[
    ("SHARP_STATE_CHANGE", 0x00),
    ("DAMP_STATE_CHANGE", 0x01),
    ("SHARP_COLLISION", 0x02),
    ("DAMP_COLLISION", 0x03),
    ("SUBTLE_COLLISION", 0x04),
    ("HAPPY_ALERT", 0x05),
    ("ANGRY_ALERT", 0x06),
    ("COMPLETED", 0x07),
    ("SQUARE", 0x08),
    ("WAVE", 0x09),
    ("FIREWORK", 0x0A),
    ("MAD", 0x0B),
    ("KNOCK", 0x0C),
    ("JINGLE", 0x0D),
    ("RINGING", 0x0E),
    ("WHISPER_COLLISION", 0x1B),
];

const LONG_REPORT: u8 = 0x11;
const DEVICE: u8 = 0xFF;
const SW_ID: u8 = 0x0B;
const HAPTIC_FEATURE: [u8; 2] = [0x19, 0xB0];

pub enum Outcome {
    Played,
    NoDevice,
    NoHaptic,
}

pub fn waveform(name: &str) -> Option<u8> {
    let key = name.trim().to_ascii_uppercase().replace(' ', "_");
    WAVEFORMS.iter().find(|(n, _)| *n == key).map(|&(_, v)| v)
}

pub fn play(wave: u8) -> Result<Outcome, String> {
    let Some(dev) = Hidpp::open() else { return Ok(Outcome::NoDevice) };
    let index = dev.request(0x00, 0x00, &HAPTIC_FEATURE)?[0]; // root.getFeature(0x19B0)
    if index == 0 {
        return Ok(Outcome::NoHaptic);
    }
    dev.request(index, 0x40, &[wave])?;
    Ok(Outcome::Played)
}

struct Hidpp {
    handle: HANDLE,
    event: HANDLE,
    in_len: usize,
}

impl Drop for Hidpp {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
            let _ = CloseHandle(self.event);
        }
    }
}

impl Hidpp {
    /// Logitech(VID 046D) 장치 중 HID++ 채널(usage page 0xFF43, usage 0x0202)을 연다.
    fn open() -> Option<Self> {
        unsafe {
            let guid = HidD_GetHidGuid();
            let set = SetupDiGetClassDevsW(Some(&guid), PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE).ok()?;
            let mut found = None;
            let mut iface = SP_DEVICE_INTERFACE_DATA { cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
            let mut i = 0;
            while found.is_none() && SetupDiEnumDeviceInterfaces(set, None, &guid, i, &mut iface).is_ok() {
                i += 1;
                let Some(path) = interface_path(set, &iface) else { continue };
                let lower = String::from_utf16_lossy(&path[..path.len() - 1]).to_ascii_lowercase();
                if !(lower.contains("vid_046d") || lower.contains("vid&02046d")) {
                    continue;
                }
                let Ok(h) = CreateFileW(
                    PCWSTR(path.as_ptr()),
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    None,
                ) else {
                    continue;
                };
                let mut pre = PHIDP_PREPARSED_DATA::default();
                let mut caps = HIDP_CAPS::default();
                let ok = HidD_GetPreparsedData(h, &mut pre) != 0;
                if ok {
                    let _ = HidP_GetCaps(pre, &mut caps);
                    let _ = HidD_FreePreparsedData(pre);
                }
                if ok && caps.UsagePage == 0xFF43 && caps.Usage == 0x0202 {
                    match CreateEventW(None, true, false, PCWSTR::null()) {
                        Ok(event) => found = Some(Hidpp { handle: h, event, in_len: caps.InputReportByteLength as usize }),
                        Err(_) => {
                            let _ = CloseHandle(h);
                        }
                    }
                } else {
                    let _ = CloseHandle(h);
                }
            }
            let _ = SetupDiDestroyDeviceInfoList(set);
            found
        }
    }

    fn request(&self, feature: u8, func: u8, args: &[u8]) -> Result<[u8; 16], String> {
        let mut report = [0u8; 20];
        report[..4].copy_from_slice(&[LONG_REPORT, DEVICE, feature, func | SW_ID]);
        report[4..4 + args.len()].copy_from_slice(args);
        self.io(true, &mut report, Duration::from_secs(1))?;

        let deadline = Instant::now() + Duration::from_secs(1);
        let mut buf = vec![0u8; self.in_len.max(20)];
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let Some(n) = self.io(false, &mut buf, left)? else { break };
            if n < 20 || buf[0] != LONG_REPORT || buf[1] != DEVICE {
                continue;
            }
            if buf[2] == 0xFF && buf[3] == feature {
                return Err(format!("HID++ error 0x{:02x}", buf[5]));
            }
            if buf[2] == feature && buf[3] == func | SW_ID {
                let mut r = [0u8; 16];
                r.copy_from_slice(&buf[4..20]);
                return Ok(r);
            }
        }
        Err("no HID++ reply".into())
    }

    /// 겹친 I/O 한 번. 시간 안에 끝나면 전송 바이트 수, 시간이 지나면 None.
    fn io(&self, write: bool, buf: &mut [u8], timeout: Duration) -> Result<Option<usize>, String> {
        unsafe {
            let mut ov = OVERLAPPED { hEvent: self.event, ..Default::default() };
            let started = if write {
                WriteFile(self.handle, Some(buf), None, Some(&mut ov))
            } else {
                ReadFile(self.handle, Some(buf), None, Some(&mut ov))
            };
            if let Err(e) = started {
                if e.code() != ERROR_IO_PENDING.to_hresult() {
                    return Err(format!("{} failed: {e}", if write { "write" } else { "read" }));
                }
            }
            let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
            let mut n = 0u32;
            if WaitForSingleObject(self.event, ms) != WAIT_OBJECT_0 {
                let _ = CancelIoEx(self.handle, Some(&ov));
                let _ = GetOverlappedResult(self.handle, &ov, &mut n, true);
                return Ok(None);
            }
            GetOverlappedResult(self.handle, &ov, &mut n, false).map_err(|e| e.to_string())?;
            Ok(Some(n as usize))
        }
    }
}

/// 장치 경로 (끝에 0이 붙은 UTF-16)
unsafe fn interface_path(set: HDEVINFO, iface: &SP_DEVICE_INTERFACE_DATA) -> Option<Vec<u16>> {
    unsafe {
        let mut req = 0u32;
        let _ = SetupDiGetDeviceInterfaceDetailW(set, iface, None, 0, Some(&mut req), None);
        if req < 6 {
            return None;
        }
        let mut buf = vec![0u64; (req as usize).div_ceil(8)];
        let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
        (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        SetupDiGetDeviceInterfaceDetailW(set, iface, Some(detail), req, None, None).ok()?;
        let start = (detail as *const u8).add(4) as *const u16;
        let max = (req as usize - 4) / 2;
        let chars = std::slice::from_raw_parts(start, max);
        let n = chars.iter().position(|&c| c == 0).unwrap_or(max);
        let mut path = chars[..n].to_vec();
        path.push(0);
        Some(path)
    }
}
