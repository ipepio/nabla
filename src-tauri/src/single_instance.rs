//! One desktop owner per Tauri data directory, independent of the executable path.
//! The OS lock decides admission. The loopback datagram can only request focus:
//! no command line, paths, credentials or MCP capabilities cross this boundary.

use serde::{Deserialize, Serialize};
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::net::{Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Manager};

#[derive(Deserialize, Serialize)]
struct Activation {
    port: u16,
    nonce: [u8; 16],
}

pub(super) struct Instance {
    // Never unlink the lock file: another opener might already hold its inode.
    _owner: File,
    endpoint: PathBuf,
    pending: Option<(UdpSocket, Activation)>,
    listener: Option<tauri::async_runtime::JoinHandle<()>>,
}

impl Instance {
    pub(super) fn acquire(profile: &Path) -> io::Result<Option<Self>> {
        fs::create_dir_all(profile)?;
        let owner = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(profile.join("desktop.lock"))?;
        // A separate file is readable even when Windows locks the entire owner file.
        let endpoint = profile.join("desktop-activation.json");
        match owner.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                if let Err(error) = notify_owner(&endpoint) {
                    eprintln!("Nabla is already running; could not request focus: {error}");
                }
                return Ok(None);
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }

        // Bind before publishing: the OS queues a relaunch even during slow startup.
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        socket.set_nonblocking(true)?;
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce)
            .map_err(|_| io::Error::other("cannot generate activation nonce"))?;
        let activation = Activation {
            port: socket.local_addr()?.port(),
            nonce,
        };
        // Only the lock owner may replace a stale endpoint left by a crash.
        match fs::remove_file(&endpoint) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let mut options = File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .open(&endpoint)?
            .write_all(&serde_json::to_vec(&activation)?)?;
        Ok(Some(Self {
            _owner: owner,
            endpoint,
            pending: Some((socket, activation)),
            listener: None,
        }))
    }

    fn listen(&mut self, activate: impl Fn() + Send + 'static) {
        let Some((socket, activation)) = self.pending.take() else {
            return;
        };
        self.listener = Some(tauri::async_runtime::spawn(async move {
            let socket = match tokio::net::UdpSocket::from_std(socket) {
                Ok(socket) => socket,
                Err(error) => {
                    eprintln!("could not listen for Nabla activation: {error}");
                    return;
                }
            };
            // One extra byte rejects overlong packets even when the OS truncates them.
            let mut packet = [0; 17];
            loop {
                let (size, from) = match socket.recv_from(&mut packet).await {
                    Ok(datagram) => datagram,
                    // On Windows a sender may have exited before the acknowledgement
                    // (WSAECONNRESET), or the datagram may be too long (WSAEMSGSIZE).
                    Err(e) if e.kind() == io::ErrorKind::ConnectionReset => continue,
                    #[cfg(windows)]
                    Err(e) if e.raw_os_error() == Some(10040) => continue,
                    Err(e) => {
                        eprintln!("Nabla activation listener stopped: {e}");
                        return;
                    }
                };
                if from.ip().is_loopback() && packet[..size] == activation.nonce {
                    let _ = socket.send_to(b"ok", from).await;
                    activate();
                }
            }
        }));
    }

    pub(super) fn on_event(&mut self, app: &AppHandle, event: &tauri::RunEvent) {
        match event {
            tauri::RunEvent::Ready => {
                let app = app.clone();
                self.listen(move || present(&app));
            }
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => present(app),
            _ => {}
        }
    }
}

fn present(app: &AppHandle) {
    // Target the native shell, never an embedded browser view or an OAuth popup.
    let Some(window) = app.get_window("main") else {
        return;
    };
    #[cfg(target_os = "linux")]
    {
        // Tao's show() calls GTK show_all(), which also reveals hidden browser
        // children. Present only the toplevel, even while it is still iconified.
        use gtk::prelude::GtkWindowExt;
        let _ = app.run_on_main_thread(move || {
            if let Ok(shell) = window.gtk_window() {
                shell.present();
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        #[cfg(target_os = "macos")]
        let _ = app.show();
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        if let Some(listener) = self.listener.take() {
            listener.abort();
        }
        let _ = fs::remove_file(&self.endpoint);
    }
}

fn notify_owner(endpoint: &Path) -> io::Result<()> {
    // A competing launch may see no file yet or the previous owner's stale
    // address. Retry publication briefly, but never send twice to the same owner.
    let mut sent = None;
    for _ in 0..10 {
        if let Ok(bytes) = fs::read(endpoint)
            && let Ok(target) = serde_json::from_slice::<Activation>(&bytes)
            && sent != Some(target.nonce)
        {
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
            socket.connect((Ipv4Addr::LOCALHOST, target.port))?;
            socket.set_read_timeout(Some(Duration::from_millis(100)))?;
            socket.send(&target.nonce)?;
            sent = Some(target.nonce);
            if socket.recv(&mut [0; 2]).is_ok() {
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // The packet may be queued until Ready. A missing reply never grants ownership.
    sent.map(|_| ())
        .ok_or_else(|| io::Error::other("missing activation endpoint"))
}

#[cfg(test)]
mod tests;
