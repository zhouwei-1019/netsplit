use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use split_core::SplitError;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

/// Same named mutex as legacy `corp.ps1` so the new service and old scripts never run concurrently.
const MUTEX_NAME: &str = r"Global\CorpSplitWindowsIPv4";

pub struct SplitMutexGuard {
    handle: HANDLE,
}

impl SplitMutexGuard {
    pub fn acquire() -> Result<Self, SplitError> {
        let name_w: Vec<u16> = OsStr::new(MUTEX_NAME)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(name_w.as_ptr())) }
            .map_err(|e| SplitError::Os(format!("创建互斥锁失败：{e}")))?;

        let wait = unsafe { WaitForSingleObject(handle, 0) };
        if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
            Ok(Self { handle })
        } else {
            unsafe {
                let _ = CloseHandle(handle);
            }
            Err(SplitError::Busy(
                "另一个分流操作正在执行，请稍后重试。".to_string(),
            ))
        }
    }
}

impl Drop for SplitMutexGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.handle);
            let _ = CloseHandle(self.handle);
        }
    }
}
