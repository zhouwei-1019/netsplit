use std::fs::{self, File, OpenOptions};
use std::os::unix::io::AsRawFd;

use split_core::SplitError;

const LOCK_PATH: &str = "/var/run/netsplit.lock";

pub struct SplitMutexGuard {
    file: File,
}

impl SplitMutexGuard {
    pub fn acquire() -> Result<Self, SplitError> {
        let _ = fs::create_dir_all("/var/run");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(LOCK_PATH)
            .map_err(|e| SplitError::Os(format!("打开互斥锁文件失败：{e}")))?;

        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            return Err(SplitError::Busy(
                "另一个分流操作正在执行，请稍后重试。".to_string(),
            ));
        }
        Ok(Self { file })
    }
}

impl Drop for SplitMutexGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}
