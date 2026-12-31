use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::IpHelper::{
    CancelMibChangeNotify2, NotifyIpInterfaceChange, NotifyRouteChange2, MIB_IPFORWARD_ROW2,
    MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE,
};
use windows::Win32::Networking::WinSock::AF_INET;

struct CallbackContext {
    tx: Sender<()>,
}

unsafe extern "system" fn on_ip_interface_change(
    caller_context: *const c_void,
    _row: *const MIB_IPINTERFACE_ROW,
    _notification_type: MIB_NOTIFICATION_TYPE,
) {
    if !caller_context.is_null() {
        let ctx = &*(caller_context as *const CallbackContext);
        let _ = ctx.tx.send(());
    }
}

unsafe extern "system" fn on_route_change(
    caller_context: *const c_void,
    _row: *const MIB_IPFORWARD_ROW2,
    _notification_type: MIB_NOTIFICATION_TYPE,
) {
    if !caller_context.is_null() {
        let ctx = &*(caller_context as *const CallbackContext);
        let _ = ctx.tx.send(());
    }
}

pub struct NetworkWatcherHandle {
    if_handle: HANDLE,
    route_handle: HANDLE,
    ctx_ptr: *mut CallbackContext,
}

// Handles and raw context pointer are owned solely by the watcher handle and freed on Drop.
unsafe impl Send for NetworkWatcherHandle {}

impl Drop for NetworkWatcherHandle {
    fn drop(&mut self) {
        unsafe {
            if !self.if_handle.is_invalid() {
                let _ = CancelMibChangeNotify2(self.if_handle);
            }
            if !self.route_handle.is_invalid() {
                let _ = CancelMibChangeNotify2(self.route_handle);
            }
            if !self.ctx_ptr.is_null() {
                drop(Box::from_raw(self.ctx_ptr));
            }
        }
    }
}

/// Registers kernel-level IPv4 interface and route change notifications with a debounce window.
/// Zero polling overhead; runs cleanly without administrator privileges.
pub fn start_network_watcher(
    debounce: Duration,
) -> Option<(NetworkWatcherHandle, Receiver<()>)> {
    let (raw_tx, raw_rx) = mpsc::channel::<()>();
    let ctx = Box::new(CallbackContext { tx: raw_tx });
    let ctx_ptr = Box::into_raw(ctx);

    let mut if_handle = HANDLE::default();
    let mut route_handle = HANDLE::default();

    let r1 = unsafe {
        NotifyIpInterfaceChange(
            AF_INET,
            Some(on_ip_interface_change),
            Some(ctx_ptr as *const c_void),
            false,
            &mut if_handle,
        )
    };
    let r2 = unsafe {
        NotifyRouteChange2(
            AF_INET,
            Some(on_route_change),
            ctx_ptr as *const c_void,
            false,
            &mut route_handle,
        )
    };

    if r1.0 != 0 && r2.0 != 0 {
        unsafe {
            drop(Box::from_raw(ctx_ptr));
        }
        return None;
    }

    let (debounced_tx, debounced_rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        loop {
            // Wait for first event.
            if raw_rx.recv().is_err() {
                break;
            }
            // Drain subsequent bursts until quiet for `debounce`.
            let mut deadline = Instant::now() + debounce;
            loop {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                match raw_rx.recv_timeout(deadline - now) {
                    Ok(()) => deadline = Instant::now() + debounce,
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            if debounced_tx.send(()).is_err() {
                break;
            }
        }
    });

    Some((
        NetworkWatcherHandle {
            if_handle,
            route_handle,
            ctx_ptr,
        },
        debounced_rx,
    ))
}
