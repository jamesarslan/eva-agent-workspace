//! Pick a project on the Windows desktop. Browsers cannot open this dialog.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows::core::{w, Result};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM,
    FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};

fn with_picker<T>(use_dialog: impl FnOnce(IFileOpenDialog) -> Result<T>) -> Result<T> {
    // SAFETY: create and release the Shell dialog in the tray thread's STA.
    // Every successful CoInitializeEx, including S_FALSE, has a matching exit.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        let result = (|| {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(
                dialog.GetOptions()?
                    | FOS_PICKFOLDERS
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_NOCHANGEDIR
                    | FOS_DONTADDTORECENT,
            )?;
            dialog.SetTitle(w!("Choose a project folder for Eva"))?;
            dialog.SetOkButtonLabel(w!("Add project"))?;
            use_dialog(dialog)
        })();
        CoUninitialize();
        result
    }
}

fn folder_path(item: IShellItem) -> Result<PathBuf> {
    // SAFETY: GetDisplayName returns a NUL-terminated task-allocated string.
    // Copy it before releasing it, while the caller's COM apartment is alive.
    unsafe {
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = OsString::from_wide(raw.as_wide());
        CoTaskMemFree(Some(raw.0.cast()));
        Ok(path.into())
    }
}

pub(super) fn choose(owner: isize) -> Result<Option<PathBuf>> {
    // SAFETY: the owner is the live tray window.
    with_picker(|dialog| unsafe {
        if let Err(e) = dialog.Show(HWND(owner)) {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(None);
            }
            return Err(e);
        }
        folder_path(dialog.GetResult()?).map(Some)
    })
}

pub(super) fn register(home: &Path, folder: &Path) -> std::result::Result<(), String> {
    let path = folder
        .to_str()
        .ok_or("Choose a folder with a valid Windows path.")?;
    let request = serde_json::json!({ "folder": path });
    match eva_local::windows_projects::add(home, &request) {
        Ok(Some((201, _))) => Ok(()),
        Ok(Some((_, body))) => Err(serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "Eva could not add this folder.".into())),
        _ => Err("Check the project list in Work before trying again. Eva did not confirm the new project.".into()),
    }
}

#[cfg(test)]
#[test]
fn picker_only_accepts_existing_folders_without_changing_directory() {
    with_picker(|dialog| {
        // SAFETY: with_picker keeps the COM apartment alive for this call.
        let options = unsafe { dialog.GetOptions()? };
        assert!(options.contains(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST));
        assert!(options.contains(FOS_NOCHANGEDIR | FOS_DONTADDTORECENT));
        Ok(())
    })
    .unwrap();
}

#[cfg(test)]
#[test]
fn picker_keeps_spaces_and_unicode_in_windows_folder_paths() {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::SHCreateItemFromParsingName;
    let path = std::env::temp_dir().join(format!("Eva München 文 {}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let selected = with_picker(|dialog| {
        let name = HSTRING::from(path.as_os_str());
        // SAFETY: the absolute path and COM apartment outlive both Shell calls.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&name, None)?;
            dialog.SetFolder(&item)?;
            folder_path(item)
        }
    });
    // The Shell expands 8.3 aliases in the parent (e.g. a CI runner's TEMP).
    // Compare the exact Unicode leaf and resolve both paths while they exist.
    let expected = path.canonicalize();
    let actual = selected.as_ref().map(|p| p.canonicalize());
    std::fs::remove_dir(&path).unwrap();
    assert_eq!(selected.as_ref().unwrap().file_name(), path.file_name());
    assert_eq!(actual.unwrap().unwrap(), expected.unwrap());
}
