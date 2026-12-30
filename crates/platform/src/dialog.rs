//! The file dialogs of Windows, for choosing where settings are written or read from.
use crate::util;
use std::path::PathBuf;
use windows::core::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;

/// COM of the old kind, which the dialogs of Windows want, kept only for as long as they run.
struct Apartment;

impl Apartment {
    fn start() -> Option<Apartment> {
        // `S_OK` and `S_FALSE` both need `CoUninitialize`. An error means COM was already there in another form,
        // and then another thread's initialisation is not ours to end.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok().then_some(Apartment)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// Ask where to save the settings, with `smooth-settings.toml` proposed. `None` if the user cancels.
pub fn save_settings() -> Option<PathBuf> {
    on_dialog_thread(&FileSaveDialog, true)
}

/// Ask which file to restore settings from. `None` if the user cancels.
pub fn open_settings() -> Option<PathBuf> {
    on_dialog_thread(&FileOpenDialog, false)
}

/// Blocks on the calling thread until the dialog is done, on a thread of its own with the apartment COM needs.
fn on_dialog_thread(kind: &GUID, save: bool) -> Option<PathBuf> {
    let kind = *kind;
    let thread = std::thread::Builder::new().name("file dialog".into()).spawn(move || {
        let _com = Apartment::start()?;
        pick(&kind, save)
    });
    thread.ok()?.join().ok().flatten()
}

fn pick(kind: &GUID, save: bool) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileDialog = CoCreateInstance(kind, None, CLSCTX_ALL).ok()?;
        let filter = HSTRING::from(smooth_core::i18n::tr("TOML files"));
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(filter.as_ptr()), pszSpec: w!("*.toml") }]).ok()?;
        if save {
            dialog.SetFileName(&HSTRING::from("smooth-settings.toml")).ok()?;
            dialog.SetDefaultExtension(w!("toml")).ok()?;
        }
        dialog.Show(None).ok()?;
        let name = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        Some(PathBuf::from(util::take(name)))
    }
}
