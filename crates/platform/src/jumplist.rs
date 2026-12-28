//! The tasks of an app's jump list, as the right-click menu of Windows shows them.
use std::path::PathBuf;
use windows::core::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JumpItem {
    pub title: String,
    pub path: String,
    pub args: String,
    pub dir: String,
}

/// The shell link header that begins every task of a custom destinations file.
const LINK: [u8; 20] = [0x4c, 0x00, 0x00, 0x00, 0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46];

/// Reflected CRC-64/MS, the way Windows names the files of its jump lists.
const POLY: u64 = 0x92c64265d32139a4;

fn hash(appid: &str) -> u64 {
    let mut crc = u64::MAX;
    for c in appid.encode_utf16() {
        for b in c.to_le_bytes() {
            crc ^= b as u64;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ POLY } else { crc >> 1 };
            }
        }
    }
    crc
}

fn file(appid: &str) -> Option<PathBuf> {
    let appid = appid.trim();
    if appid.is_empty() {
        return None;
    }
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join(r"Microsoft\Windows\Recent\CustomDestinations");
    // Windows upper-cases the id before hashing it.
    for id in [appid.to_uppercase(), appid.to_lowercase()] {
        let p = dir.join(format!("{:016x}.customDestinations-ms", hash(&id)));
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Keeps COM open while a file is read, on threads that did not already open it.
struct Apartment(bool);
impl Apartment {
    fn new() -> Apartment {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Apartment(hr.0 >= 0)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// The tasks of an app: its own jump list if it has one, or else the one of the program behind it.
pub fn tasks(aumid: &str, exe: &str) -> Vec<JumpItem> {
    let _com = Apartment::new();
    let read = |id: &str| file(id).and_then(|p| std::fs::read(p).ok()).map(|b| parse(&b)).unwrap_or_default();
    let mut v = read(aumid);
    if v.is_empty() {
        v = read(exe);
    }
    v
}

/// Opens a task the way the jump list of Windows does.
pub fn launch(item: &JumpItem) {
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), &HSTRING::from(item.path.as_str()), &HSTRING::from(item.args.as_str()), &HSTRING::from(item.dir.as_str()), SW_SHOWNORMAL);
    }
}

fn parse(data: &[u8]) -> Vec<JumpItem> {
    let mut out: Vec<JumpItem> = vec![];
    let mut at = 0;
    while at + LINK.len() <= data.len() {
        let Some(i) = data[at..].windows(LINK.len()).position(|w| w == LINK.as_slice()) else { break };
        let start = at + i;
        let end = link_end(data, start).unwrap_or(data.len());
        if let Some(item) = item(&data[start..end]) {
            if !out.iter().any(|o| o.title == item.title && o.path == item.path && o.args == item.args) {
                out.push(item);
            }
        }
        at = if end > start { end } else { start + 1 };
    }
    out
}

fn u16_at(b: &[u8], p: usize) -> Option<usize> {
    let v = u16::from_le_bytes(b.get(p..p + 2)?.try_into().ok()?);
    Some(usize::from(v))
}
fn u32_at(b: &[u8], p: usize) -> Option<usize> {
    let v = u32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?);
    usize::try_from(v).ok()
}

/// Where the shell link at `start` ends: its header, lists, strings and extra data blocks.
fn link_end(data: &[u8], start: usize) -> Option<usize> {
    let flags = u32::from_le_bytes(data.get(start + 0x14..start + 0x18)?.try_into().ok()?);
    let mut p = start.checked_add(0x4c)?;
    if flags & 0x01 != 0 {
        let n = u16_at(data, p)?;
        p = p.checked_add(2)?.checked_add(n)?;
    }
    if flags & 0x02 != 0 {
        p = p.checked_add(u32_at(data, p)?)?;
    }
    let unicode = flags & 0x80 != 0;
    for bit in [0x04u32, 0x08, 0x10, 0x20, 0x40] {
        if flags & bit != 0 {
            let n = u16_at(data, p)?;
            p = p.checked_add(2)?.checked_add(n * if unicode { 2 } else { 1 })?;
        }
    }
    if p > data.len() {
        return None;
    }
    // Extra data blocks, until the terminal block of size 0.
    loop {
        let Some(sz) = u32_at(data, p) else { return Some(data.len()) };
        if sz < 4 {
            return Some((p + 4).min(data.len()));
        }
        let next = p.checked_add(sz)?;
        if next > data.len() || next <= p {
            return Some(data.len());
        }
        p = next;
    }
}

fn item(bytes: &[u8]) -> Option<JumpItem> {
    if bytes.len() < 0x4c {
        return None;
    }
    unsafe {
        let stream = SHCreateMemStream(Some(bytes))?;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistStream>().ok()?.Load(&stream).ok()?;
        let title = title(&link);
        let path = string(|b| link.GetPath(b, std::ptr::null_mut(), 0));
        let args = string(|b| link.GetArguments(b));
        let dir = string(|b| link.GetWorkingDirectory(b));
        if title.is_empty() || path.is_empty() {
            return None;
        }
        Some(JumpItem { title, path, args, dir })
    }
}

fn string(f: impl FnOnce(&mut [u16]) -> Result<()>) -> String {
    let mut buf = vec![0u16; 4096];
    let _ = f(&mut buf);
    crate::util::text(&buf)
}

fn title(link: &IShellLinkW) -> String {
    unsafe {
        if let Ok(store) = link.cast::<IPropertyStore>() {
            if let Ok(mut pv) = store.GetValue(&PKEY_Title) {
                let s = PropVariantToStringAlloc(&pv).map(crate::util::take).unwrap_or_default();
                let _ = PropVariantClear(&mut pv);
                if !s.is_empty() {
                    return s;
                }
            }
        }
    }
    string(|b| unsafe { link.GetDescription(b) })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hashes_the_ids_windows_names_jump_lists_by() {
        assert_eq!(hash("TELEGRAM.TELEGRAMDESKTOP"), 0x41f23bb65d5a09df);
        assert_eq!(hash("MICROSOFT.SCREENSKETCH_8WEKYB3D8BBWE!APP"), 0x1c7a9be1b15a03ba);
        assert_eq!(hash("CHROME"), 0x5d696d521de238c3);
    }
    #[test]
    fn a_broken_or_empty_file_gives_no_tasks() {
        assert!(parse(b"").is_empty());
        assert!(parse(&LINK).is_empty());
        let mut junk = vec![0u8; 200];
        junk.extend_from_slice(&LINK);
        assert!(parse(&junk).is_empty());
    }
}
