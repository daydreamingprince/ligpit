//! Platform Trash boundary for removing a paper without deleting it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Why the system Trash did not take an item. `Unavailable` means there is no
/// Trash for it; `InUse` means the file is open in another program; `Failed`
/// means the Trash refused for another reason. None of them moved the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrashError {
    Unavailable,
    InUse,
    Failed,
}

/// Moves one existing file to the platform Trash or Recycle Bin. Implementors
/// must never permanently delete the file when Trash is missing or refuses,
/// and must return the exact place the Trash kept it, or `None` when the file
/// went to the Trash but the system did not say where.
pub trait Trash: Send + Sync {
    fn can_trash(&self, path: &Path) -> bool;
    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError>;
}

/// Test-only hooks. Compiled out of shipped release builds.
#[cfg(all(debug_assertions, windows))]
pub mod testing {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct BinAnswer {
        pub pre_flags: Option<u32>,
        pub post_flags: Option<u32>,
        pub pre_seen: bool,
        pub refused: bool,
        pub post_seen: bool,
        /// Raw HRESULT returned by DeleteItem/PerformOperations.
        pub operation_hr: Option<i32>,
        /// Raw HRESULT reported to PostDeleteItem.
        pub hr_delete: Option<i32>,
        pub new_item: Option<PathBuf>,
    }

    static SKIP_BIN_SETTINGS_CHECK: AtomicBool = AtomicBool::new(false);
    static LAST_BIN_ANSWER: Mutex<Option<BinAnswer>> = Mutex::new(None);

    /// Skip the drive/bin settings preflight in the next `trash`/`can_trash` call.
    pub fn skip_bin_settings_check(skip: bool) {
        SKIP_BIN_SETTINGS_CHECK.store(skip, Ordering::SeqCst);
    }

    pub(crate) fn skipping_bin_settings_check() -> bool {
        SKIP_BIN_SETTINGS_CHECK.load(Ordering::SeqCst)
    }

    pub fn last_bin_answer() -> Option<BinAnswer> {
        LAST_BIN_ANSWER
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(crate) fn clear_last_bin_answer() {
        *LAST_BIN_ANSWER
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub(crate) fn record_bin_answer(answer: BinAnswer) {
        *LAST_BIN_ANSWER
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(answer);
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{Trash, TrashError};
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSFileManager, NSSearchPathDirectory, NSSearchPathDomainMask, NSURL};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    struct SystemTrash;

    fn trash_folder_for(path: &Path) -> Option<PathBuf> {
        let file_url = NSURL::from_file_path(path)?;
        let manager = NSFileManager::defaultManager();
        let folder = manager
            .URLForDirectory_inDomain_appropriateForURL_create_error(
                NSSearchPathDirectory::TrashDirectory,
                NSSearchPathDomainMask::UserDomainMask,
                Some(&file_url),
                false,
            )
            .ok()?;
        let folder_path = folder.path()?;
        let folder_path = PathBuf::from(folder_path.to_string());
        if matches!(
            fs::symlink_metadata(&folder_path),
            Ok(meta) if meta.is_dir()
        ) {
            Some(folder_path)
        } else {
            None
        }
    }

    impl Trash for SystemTrash {
        fn can_trash(&self, path: &Path) -> bool {
            autoreleasepool(|_| path.parent().is_some() && trash_folder_for(path).is_some())
        }

        fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
            autoreleasepool(|_| {
                let url = NSURL::from_file_path(path).ok_or(TrashError::Failed)?;
                let manager = NSFileManager::defaultManager();
                let mut resulting: Option<objc2::rc::Retained<NSURL>> = None;
                manager
                    .trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting))
                    .map_err(|error| {
                        // NSFeatureUnsupportedError: this drive has no Trash.
                        if error.code() == 3328 {
                            TrashError::Unavailable
                        } else {
                            TrashError::Failed
                        }
                    })?;
                Ok(resulting
                    .and_then(|url| url.path())
                    .map(|path| PathBuf::from(path.to_string())))
            })
        }
    }

    pub(super) fn system_trash() -> Arc<dyn Trash> {
        Arc::new(SystemTrash)
    }
}

#[cfg(all(not(target_os = "macos"), not(windows)))]
mod platform {
    use super::{Trash, TrashError};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    struct SystemTrash;

    impl Trash for SystemTrash {
        fn can_trash(&self, _path: &Path) -> bool {
            false
        }

        fn trash(&self, _path: &Path) -> Result<Option<PathBuf>, TrashError> {
            Err(TrashError::Unavailable)
        }
    }

    pub(super) fn system_trash() -> Arc<dyn Trash> {
        Arc::new(SystemTrash)
    }
}

#[cfg(windows)]
mod platform {
    use super::{Trash, TrashError};
    use std::ffi::c_void;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use windows::core::{Error, HRESULT, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, GetDiskFreeSpaceExW, GetDriveTypeW, GetFileAttributesW, GetVolumeInformationW,
        GetVolumeNameForVolumeMountPointW, GetVolumePathNameW, QueryDosDeviceW, SetFileAttributesW,
        DELETE, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
        FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx,
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD,
    };
    use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;
    use windows::Win32::UI::Shell::{
        FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
        IShellItem, SHCreateItemFromParsingName, COPYENGINE_E_SHARING_VIOLATION_DEST,
        COPYENGINE_E_SHARING_VIOLATION_SRC, FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO,
        FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SIGDN_FILESYSPATH,
        TSF_DELETE_RECYCLE_IF_POSSIBLE,
    };

    const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
    const RECYCLE_FLAGS: u32 = TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32;
    const E_FAIL: HRESULT = HRESULT(0x80004005u32 as i32);

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn from_wide(units: &[u16]) -> String {
        let end = units
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(units.len());
        String::from_utf16_lossy(&units[..end])
    }

    /// Normalizes a local drive path and rejects network, device and substituted forms.
    fn local_drive_parts(path: &Path) -> Option<(String, String)> {
        let text = path.to_str()?;
        let ordinary = if let Some(rest) = text.strip_prefix(r"\\?\") {
            if rest.starts_with("UNC\\") {
                return None;
            }
            rest
        } else {
            text
        };
        if ordinary.starts_with(r"\\") || ordinary.starts_with("//") {
            return None;
        }
        let bytes = ordinary.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || !(bytes[2] == b'\\' || bytes[2] == b'/')
        {
            return None;
        }
        let normalized = ordinary.replace('/', "\\");
        if normalized[3..].contains(':') {
            return None;
        }
        let root = format!("{}:\\", normalized[..1].to_ascii_uppercase());
        Some((root, normalized))
    }

    fn extended_path(path: &Path) -> Option<PathBuf> {
        let (_, normalized) = local_drive_parts(path)?;
        Some(PathBuf::from(format!(r"\\?\{normalized}")))
    }

    fn extended_wide(path: &Path) -> Option<Vec<u16>> {
        let (_, normalized) = local_drive_parts(path)?;
        Some(wide(&format!(r"\\?\{normalized}")))
    }

    fn file_metadata(path: &Path) -> Option<fs::Metadata> {
        if let Ok(meta) = fs::symlink_metadata(path) {
            return Some(meta);
        }
        fs::symlink_metadata(extended_path(path)?).ok()
    }

    fn file_attributes(path: &Path) -> Option<u32> {
        let extended = extended_wide(path)?;
        let attrs = unsafe { GetFileAttributesW(PCWSTR(extended.as_ptr())) };
        (attrs != INVALID_FILE_ATTRIBUTES).then_some(attrs)
    }

    fn set_file_attributes(path: &Path, attrs: u32) -> bool {
        let Some(extended) = extended_wide(path) else {
            return false;
        };
        unsafe { SetFileAttributesW(PCWSTR(extended.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attrs)) }
            .is_ok()
    }

    /// True when `path` itself carries the hidden attribute.
    pub(crate) fn hidden_attribute_is_set(path: &Path) -> bool {
        file_attributes(path).is_some_and(|attrs| attrs & FILE_ATTRIBUTE_HIDDEN.0 != 0)
    }

    /// Sets the hidden bit on an ordinary folder while keeping every other
    /// attribute as it is. Links, junctions and non-folders are left alone.
    /// Best effort: a filesystem or permission refusal is silent.
    pub(crate) fn hide_directory_preserving_attributes(path: &Path) -> bool {
        if !matches!(
            crate::fsops::entry_kind_no_follow(path),
            Ok(Some(crate::fsops::EntryKind::Dir))
        ) {
            return false;
        }
        let Some(attrs) = file_attributes(path) else {
            return false;
        };
        if attrs & FILE_ATTRIBUTE_HIDDEN.0 != 0 {
            return true;
        }
        let updated = (attrs & !FILE_ATTRIBUTE_NORMAL.0) | FILE_ATTRIBUTE_HIDDEN.0;
        set_file_attributes(path, updated)
    }

    /// Clears the read-only bit only long enough to move or recycle the file.
    pub(crate) fn take_readonly_for_move(path: &Path) -> Option<u32> {
        let attrs = file_attributes(path)?;
        if attrs & FILE_ATTRIBUTE_READONLY.0 == 0 {
            return None;
        }
        let cleared = attrs & !FILE_ATTRIBUTE_READONLY.0;
        set_file_attributes(path, cleared).then_some(attrs)
    }

    pub(crate) fn put_attributes_back(path: &Path, attrs: Option<u32>) {
        if let Some(attrs) = attrs {
            let _ = set_file_attributes(path, attrs);
        }
    }

    fn reg_dword(root: HKEY, key: &str, value: &str) -> Result<Option<u32>, ()> {
        let key_wide = wide(key);
        let value_wide = wide(value);
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                root,
                PCWSTR(key_wide.as_ptr()),
                PCWSTR(value_wide.as_ptr()),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut data as *mut u32 as *mut c_void),
                Some(&mut size),
            )
        };
        if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS || size != std::mem::size_of::<u32>() as u32 {
            return Err(());
        }
        Ok(Some(data))
    }

    fn policy_disables_bin() -> bool {
        const KEYS: [&str; 2] = [
            r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer",
            r"Software\Policies\Microsoft\Windows\Explorer",
        ];
        for key in KEYS {
            for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
                match reg_dword(root, key, "NoRecycleFiles") {
                    Ok(Some(value)) if value != 0 => return true,
                    Ok(_) => {}
                    Err(()) => return true,
                }
            }
        }
        false
    }

    fn global_settings_block_bin(volume_key: &str) -> bool {
        const BITBUCKET: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket";
        let volume_parent = format!(r"{BITBUCKET}\Volume");
        let keys = [BITBUCKET, volume_parent.as_str(), volume_key];
        for key in keys {
            for value in ["UseGlobalSettings", "NukeOnDelete"] {
                match reg_dword(HKEY_CURRENT_USER, key, value) {
                    Ok(Some(setting)) if setting != 0 => return true,
                    Ok(_) => {}
                    Err(()) => return true,
                }
            }
        }
        false
    }

    fn volume_guid(root_wide: &[u16]) -> Option<String> {
        let mut volume = [0u16; 128];
        unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(root_wide.as_ptr()), &mut volume) }
            .ok()?;
        let text = from_wide(&volume);
        let guid = text.strip_prefix(r"\\?\Volume")?.trim_end_matches('\\');
        if !guid.starts_with('{') || !guid.ends_with('}') {
            return None;
        }
        Some(guid.to_string())
    }

    fn bin_is_fixed_and_recycles(path: &Path) -> Option<String> {
        let (root, normalized) = local_drive_parts(path)?;
        let root_wide = wide(&root);
        let path_wide = wide(&normalized);
        let mut volume = [0u16; 1024];
        unsafe { GetVolumePathNameW(PCWSTR(path_wide.as_ptr()), &mut volume) }.ok()?;
        let volume_text = from_wide(&volume);
        if !volume_text
            .trim_end_matches('\\')
            .eq_ignore_ascii_case(root.trim_end_matches('\\'))
        {
            return None;
        }
        if unsafe { GetDriveTypeW(PCWSTR(root_wide.as_ptr())) } != DRIVE_FIXED {
            return None;
        }
        let drive_wide = wide(root.trim_end_matches('\\'));
        let mut target = [0u16; 1024];
        let len = unsafe { QueryDosDeviceW(PCWSTR(drive_wide.as_ptr()), Some(&mut target)) };
        if len == 0 || !from_wide(&target[..len as usize]).starts_with(r"\Device\") {
            return None;
        }
        let mut fs_name = [0u16; 32];
        unsafe {
            GetVolumeInformationW(
                PCWSTR(root_wide.as_ptr()),
                None,
                None,
                None,
                None,
                Some(&mut fs_name),
            )
        }
        .ok()?;
        if !from_wide(&fs_name).eq_ignore_ascii_case("NTFS") {
            return None;
        }
        if !root_wide.is_empty() {
            let bin = Path::new(&root).join("$Recycle.Bin");
            if !fs::symlink_metadata(&bin).is_ok_and(|meta| meta.file_type().is_dir()) {
                return None;
            }
        }
        volume_guid(&root_wide)
    }

    fn ensure_bin_available(path: &Path, file_size: u64) -> Result<(), TrashError> {
        let (root, _) = local_drive_parts(path).ok_or(TrashError::Unavailable)?;
        let guid = bin_is_fixed_and_recycles(path).ok_or(TrashError::Unavailable)?;
        #[cfg(debug_assertions)]
        if super::testing::skipping_bin_settings_check() {
            return Ok(());
        }
        if policy_disables_bin() {
            return Err(TrashError::Unavailable);
        }
        let volume_key =
            format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{guid}");
        if global_settings_block_bin(&volume_key) {
            return Err(TrashError::Unavailable);
        }
        let nuke = reg_dword(HKEY_CURRENT_USER, &volume_key, "NukeOnDelete")
            .map_err(|_| TrashError::Unavailable)?
            .unwrap_or(0);
        if nuke != 0 {
            return Err(TrashError::Unavailable);
        }
        let root_wide = wide(&root);
        let mut total_bytes = 0u64;
        unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(root_wide.as_ptr()),
                None,
                Some(&mut total_bytes),
                None,
            )
        }
        .map_err(|_| TrashError::Unavailable)?;
        let max_bytes = match reg_dword(HKEY_CURRENT_USER, &volume_key, "MaxCapacity")
            .map_err(|_| TrashError::Unavailable)?
        {
            Some(mb) => u64::from(mb)
                .checked_mul(1024 * 1024)
                .ok_or(TrashError::Unavailable)?,
            // Windows uses a share of the drive by default; five percent is the usual
            // default and is the conservative choice when the value is not stored.
            None => total_bytes / 20,
        };
        if max_bytes == 0 || file_size > max_bytes {
            return Err(TrashError::Unavailable);
        }
        Ok(())
    }

    #[derive(Default)]
    struct SinkState {
        pre_seen: bool,
        #[cfg(debug_assertions)]
        pre_flags: Option<u32>,
        refused: bool,
        post_seen: bool,
        #[cfg(debug_assertions)]
        post_flags: Option<u32>,
        hr_delete: Option<i32>,
        new_item: Option<PathBuf>,
    }

    struct RecycleSink {
        state: Arc<Mutex<SinkState>>,
    }

    windows::core::implement_decl! {
        impl RecycleSink as RecycleSink_Impl: [IFileOperationProgressSink]
    }

    unsafe fn shell_item_path(item: &IShellItem) -> Option<PathBuf> {
        let raw: PWSTR = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
        let text = unsafe { raw.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(raw.0 as *const c_void)) };
        let text = text?;
        (!text.is_empty()).then(|| PathBuf::from(text))
    }

    impl IFileOperationProgressSink_Impl for RecycleSink_Impl {
        fn StartOperations(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn FinishOperations(&self, _hrresult: HRESULT) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreRenameItem(
            &self,
            _dwflags: u32,
            _psiitem: windows::core::Ref<IShellItem>,
            _psznewname: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostRenameItem(
            &self,
            _dwflags: u32,
            _psiitem: windows::core::Ref<IShellItem>,
            _psznewname: &PCWSTR,
            _hrrename: HRESULT,
            _psinewlycreated: windows::core::Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreMoveItem(
            &self,
            _dwflags: u32,
            _psiitem: windows::core::Ref<IShellItem>,
            _psidestinationfolder: windows::core::Ref<IShellItem>,
            _psznewname: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostMoveItem(
            &self,
            _dwflags: u32,
            _psiitem: windows::core::Ref<IShellItem>,
            _psidestinationfolder: windows::core::Ref<IShellItem>,
            _psznewname: &PCWSTR,
            _hrmove: HRESULT,
            _psinewlycreated: windows::core::Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreCopyItem(
            &self,
            _dwflags: u32,
            _psiitem: windows::core::Ref<IShellItem>,
            _psidestinationfolder: windows::core::Ref<IShellItem>,
            _psznewname: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostCopyItem(
            &self,
            _dwflags: u32,
            _psiitem: windows::core::Ref<IShellItem>,
            _psidestinationfolder: windows::core::Ref<IShellItem>,
            _psznewname: &PCWSTR,
            _hrcopy: HRESULT,
            _psinewlycreated: windows::core::Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreDeleteItem(
            &self,
            dwflags: u32,
            _psiitem: windows::core::Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            let recyclable = dwflags & RECYCLE_FLAGS != 0;
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.pre_seen = true;
            #[cfg(debug_assertions)]
            {
                state.pre_flags = Some(dwflags);
            }
            if !recyclable {
                state.refused = true;
                return Err(Error::from_hresult(E_FAIL));
            }
            Ok(())
        }
        fn PostDeleteItem(
            &self,
            _dwflags: u32,
            _psiitem: windows::core::Ref<IShellItem>,
            hrdelete: HRESULT,
            psinewlycreated: windows::core::Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            let new_item = match psinewlycreated.as_ref() {
                Some(item) => unsafe { shell_item_path(item) },
                None => None,
            };
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.post_seen = true;
            #[cfg(debug_assertions)]
            {
                state.post_flags = Some(_dwflags);
            }
            state.hr_delete = Some(hrdelete.0);
            state.new_item = new_item;
            Ok(())
        }
        fn PreNewItem(
            &self,
            _dwflags: u32,
            _psidestinationfolder: windows::core::Ref<IShellItem>,
            _psznewname: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostNewItem(
            &self,
            _dwflags: u32,
            _psidestinationfolder: windows::core::Ref<IShellItem>,
            _psznewname: &PCWSTR,
            _psztemplatename: &PCWSTR,
            _dwfileattributes: u32,
            _hrnew: HRESULT,
            _psinewitem: windows::core::Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn UpdateProgress(&self, _iworktotal: u32, _iworksofar: u32) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResetTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn PauseTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResumeTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
    }

    fn sharing_violation(code: HRESULT) -> bool {
        // Values from the windows 0.101.0 crate (Win32::UI::Shell), matching
        // COPYENGINE_E_SHARING_VIOLATION_SRC/DEST in Microsoft's sherrors.h.
        code == COPYENGINE_E_SHARING_VIOLATION_SRC
            || code == COPYENGINE_E_SHARING_VIOLATION_DEST
            || matches!(code.0 as u32 & 0xffff, 32 | 33 | 1224)
    }

    /// Opens the file once for delete access with every share allowed, then
    /// closes it straight away. It never deletes or writes to the file. A
    /// sharing violation here means another program is still holding it.
    fn probe_delete_sharing_violation(path: &Path) -> bool {
        let Some(wide_path) = extended_wide(path) else {
            return false;
        };
        match unsafe {
            CreateFileW(
                PCWSTR(wide_path.as_ptr()),
                DELETE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        } {
            Ok(handle) => {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                false
            }
            Err(error) => sharing_violation(error.code()),
        }
    }

    fn failed_after_operation(path: &Path) -> TrashError {
        if file_metadata(path).is_some() && probe_delete_sharing_violation(path) {
            TrashError::InUse
        } else {
            TrashError::Failed
        }
    }

    fn map_error_for_path(error: Error, path: &Path) -> TrashError {
        if sharing_violation(error.code()) {
            TrashError::InUse
        } else {
            failed_after_operation(path)
        }
    }

    fn shell_item_for(ordinary: &str, extended: &str) -> Result<IShellItem, (Error, Error)> {
        let first_wide = wide(ordinary);
        let first = unsafe {
            SHCreateItemFromParsingName::<_, _, IShellItem>(
                PCWSTR(first_wide.as_ptr()),
                None::<&IBindCtx>,
            )
        };
        match first {
            Ok(item) => Ok(item),
            Err(first_error) => {
                let second_wide = wide(extended);
                match unsafe {
                    SHCreateItemFromParsingName::<_, _, IShellItem>(
                        PCWSTR(second_wide.as_ptr()),
                        None::<&IBindCtx>,
                    )
                } {
                    Ok(item) => Ok(item),
                    Err(second_error) => Err((first_error, second_error)),
                }
            }
        }
    }

    fn trash_with_com(path: &Path) -> Result<Option<PathBuf>, TrashError> {
        let (_, ordinary) = local_drive_parts(path).ok_or(TrashError::Unavailable)?;
        let extended = format!(r"\\?\{ordinary}");
        let operation: IFileOperation = unsafe {
            CoCreateInstance(
                &FileOperation,
                None::<&windows::core::IUnknown>,
                CLSCTX_INPROC_SERVER,
            )
        }
        .map_err(|error| map_error_for_path(error, path))?;
        unsafe {
            operation.SetOperationFlags(
                FOF_ALLOWUNDO
                    | FOFX_RECYCLEONDELETE
                    | FOF_SILENT
                    | FOF_NOCONFIRMATION
                    | FOF_NOERRORUI,
            )
        }
        .map_err(|error| map_error_for_path(error, path))?;
        let item =
            shell_item_for(&ordinary, &extended).map_err(|(first_error, second_error)| {
                let mapped = map_error_for_path(first_error, path);
                if mapped == TrashError::InUse {
                    mapped
                } else {
                    map_error_for_path(second_error, path)
                }
            })?;
        let state = Arc::new(Mutex::new(SinkState::default()));
        let sink: IFileOperationProgressSink = RecycleSink {
            state: Arc::clone(&state),
        }
        .into();
        let operation_result = (|| -> windows::core::Result<()> {
            unsafe {
                operation.DeleteItem(&item, &sink)?;
                operation.PerformOperations()
            }
        })();
        #[cfg(debug_assertions)]
        let operation_hr = Some(match &operation_result {
            Ok(()) => 0,
            Err(error) => error.code().0,
        });
        let state_snapshot = state.lock().unwrap_or_else(|p| p.into_inner());
        let pre_seen = state_snapshot.pre_seen;
        #[cfg(debug_assertions)]
        let pre_flags = state_snapshot.pre_flags;
        let post_seen = state_snapshot.post_seen;
        #[cfg(debug_assertions)]
        let post_flags = state_snapshot.post_flags;
        let refused = state_snapshot.refused;
        let hr_delete_raw = state_snapshot.hr_delete;
        let hr_delete = hr_delete_raw.map(HRESULT);
        let new_item = state_snapshot.new_item.clone();
        drop(state_snapshot);
        #[cfg(debug_assertions)]
        super::testing::record_bin_answer(super::testing::BinAnswer {
            pre_flags,
            post_flags,
            pre_seen,
            refused,
            post_seen,
            operation_hr,
            hr_delete: hr_delete_raw,
            new_item: new_item.clone(),
        });
        if refused {
            return Err(TrashError::Unavailable);
        }
        if let Err(error) = operation_result {
            if let Some(hr) = hr_delete {
                if sharing_violation(hr) {
                    return Err(TrashError::InUse);
                }
            }
            return Err(map_error_for_path(error, path));
        }
        let aborted = unsafe { operation.GetAnyOperationsAborted() }
            .map_err(|error| map_error_for_path(error, path))?
            .as_bool();
        if !pre_seen {
            return Err(failed_after_operation(path));
        }
        if aborted {
            return Err(failed_after_operation(path));
        }
        if let Some(hr) = hr_delete {
            if hr.0 < 0 {
                return Err(if sharing_violation(hr) {
                    TrashError::InUse
                } else {
                    failed_after_operation(path)
                });
            }
        }
        if !post_seen {
            return Err(TrashError::Failed);
        }
        if file_metadata(path).is_some() {
            return Err(if probe_delete_sharing_violation(path) {
                TrashError::InUse
            } else {
                TrashError::Failed
            });
        }
        let Some(new_path) = new_item else {
            // Windows returns no new item when the delete was permanent, not
            // when the file went to the Recycle Bin. Never report that as a
            // successful recycle with no known place.
            return Err(TrashError::Failed);
        };
        if !matches!(fs::symlink_metadata(&new_path), Ok(meta) if meta.file_type().is_file()) {
            return Err(TrashError::Failed);
        }
        Ok(Some(new_path))
    }

    fn trash_in_thread(path: &Path) -> Result<Option<PathBuf>, TrashError> {
        let original_attrs = file_attributes(path);
        let readonly_cleared =
            original_attrs.is_some_and(|attrs| attrs & FILE_ATTRIBUTE_READONLY.0 != 0);
        if readonly_cleared {
            if let Some(attrs) = original_attrs {
                if !set_file_attributes(path, attrs & !FILE_ATTRIBUTE_READONLY.0) {
                    return Err(TrashError::Failed);
                }
            }
        }
        let init =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if init.0 < 0 {
            if readonly_cleared {
                put_attributes_back(path, original_attrs);
            }
            return Err(TrashError::Failed);
        }
        let result = trash_with_com(path);
        unsafe { CoUninitialize() };
        match &result {
            Ok(Some(new_path)) => {
                if readonly_cleared {
                    put_attributes_back(new_path, original_attrs);
                }
            }
            Ok(None) => {}
            Err(_) => {
                if readonly_cleared && file_metadata(path).is_some() {
                    put_attributes_back(path, original_attrs);
                }
            }
        }
        result
    }

    fn recycle_metadata_partner(path: &Path) -> Option<PathBuf> {
        let name = path.file_name()?.to_str()?;
        let bytes = name.as_bytes();
        if bytes.len() < 3 || bytes[0] != b'$' || !(bytes[1] == b'R' || bytes[1] == b'r') {
            return None;
        }
        let partner = format!("$I{}", &name[2..]);
        Some(path.with_file_name(partner))
    }

    pub(crate) fn remove_recycle_metadata(recycled_path: &Path) {
        let Some(partner) = recycle_metadata_partner(recycled_path) else {
            return;
        };
        if partner == recycled_path {
            return;
        }
        if fs::symlink_metadata(&partner).is_ok_and(|meta| meta.file_type().is_file()) {
            let _ = fs::remove_file(&partner);
        }
    }

    struct SystemTrash;

    impl Trash for SystemTrash {
        fn can_trash(&self, path: &Path) -> bool {
            if local_drive_parts(path).is_none() {
                return false;
            }
            let Some(meta) = file_metadata(path) else {
                return false;
            };
            meta.file_type().is_file() && ensure_bin_available(path, meta.len()).is_ok()
        }

        fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
            #[cfg(debug_assertions)]
            super::testing::clear_last_bin_answer();
            let _ = local_drive_parts(path).ok_or(TrashError::Unavailable)?;
            let meta = file_metadata(path).ok_or(TrashError::Failed)?;
            if !meta.file_type().is_file() {
                return Err(TrashError::Failed);
            }
            ensure_bin_available(path, meta.len())?;
            let owned = path.to_path_buf();
            let result = std::thread::Builder::new()
                .name("ligpit-recycle-bin".to_string())
                .spawn(move || trash_in_thread(&owned))
                .map_err(|_| TrashError::Failed)?
                .join();
            match result {
                Ok(value) => value,
                Err(_) => Err(TrashError::Failed),
            }
        }
    }

    pub(super) fn system_trash() -> Arc<dyn Trash> {
        Arc::new(SystemTrash)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs;

        const FILE_ATTRIBUTE_NOT_CONTENT_INDEXED: u32 = 0x2000;
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

        #[test]
        fn hiding_a_folder_keeps_other_attributes_and_leaves_its_contents_visible() {
            let temp = tempfile::tempdir().expect("temp");
            let folder = temp.path().join(".ligpit");
            let child_dir = folder.join("metadata");
            let child_file = child_dir.join("sample.json");
            fs::create_dir_all(&child_dir).expect("dirs");
            fs::write(&child_file, b"{}\n").expect("file");
            let before = FILE_ATTRIBUTE_READONLY.0 | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
            assert!(set_file_attributes(&folder, before));

            assert!(hide_directory_preserving_attributes(&folder));

            let after = file_attributes(&folder).expect("attrs");
            assert_ne!(after & FILE_ATTRIBUTE_HIDDEN.0, 0);
            assert_ne!(after & FILE_ATTRIBUTE_READONLY.0, 0);
            assert_ne!(after & FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, 0);
            assert_ne!(after & FILE_ATTRIBUTE_DIRECTORY, 0);
            assert!(!hidden_attribute_is_set(&child_dir));
            assert!(!hidden_attribute_is_set(&child_file));
            fs::write(&child_file, b"{\"again\":true}\n")
                .expect("files can still be written inside the hidden folder");
        }

        #[test]
        fn hiding_a_junction_leaves_it_and_its_target_alone() {
            let temp = tempfile::tempdir().expect("temp");
            let target = temp.path().join("outside");
            let link = temp.path().join(".ligpit");
            fs::create_dir_all(&target).expect("target");
            let made = std::os::windows::fs::symlink_dir(&target, &link).is_ok()
                || std::process::Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(&link)
                    .arg(&target)
                    .status()
                    .is_ok_and(|status| status.success());
            if !made {
                eprintln!("skipping junction assertion: directory links unavailable");
                return;
            }

            assert!(!hide_directory_preserving_attributes(&link));
            assert!(!hidden_attribute_is_set(&target));
            assert!(!hidden_attribute_is_set(&link));
        }
    }
}

#[cfg(windows)]
pub(crate) use platform::{
    hidden_attribute_is_set, hide_directory_preserving_attributes, put_attributes_back,
    remove_recycle_metadata, take_readonly_for_move,
};

pub fn system_trash() -> Arc<dyn Trash> {
    platform::system_trash()
}
