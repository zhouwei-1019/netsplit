use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

pub struct NetworkWatcherHandle {
    child: Child,
}

impl Drop for NetworkWatcherHandle {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Event-driven macOS network watcher backed by `/usr/sbin/scutil` SCDynamicStore notifications.
/// Zero polling overhead; automatically debounces bursts over `debounce`.
pub fn start_network_watcher(debounce: Duration) -> Option<(NetworkWatcherHandle, Receiver<()>)> {
    let mut child = Command::new("/usr/sbin/scutil")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(
            b"n.add State:/Network/Global/IPv4\nn.add State:/Network/Interface/.*/IPv4\nn.watch\n",
        );
        let _ = stdin.flush();
        // Keep stdin open on a detached thread until child exits so scutil stays in watch loop.
        std::thread::spawn(move || {
            let _hold = stdin;
            loop {
                std::thread::sleep(Duration::from_secs(60));
            }
        });
    }

    let stdout = child.stdout.take()?;
    let (raw_tx, raw_rx) = mpsc::channel::<()>();

    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            if line.is_err() {
                break;
            }
            if raw_tx.send(()).is_err() {
                break;
            }
        }
    });

    let (debounced_tx, debounced_rx) = mpsc::channel::<()>();
    std::thread::spawn(move || loop {
        if raw_rx.recv().is_err() {
            break;
        }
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
    });

    Some((NetworkWatcherHandle { child }, debounced_rx))
}
