//! Connection to nxbackupd over a Unix socket.
//!
//! One connection carries both requests and events. Replies are matched to
//! requests by `id`; events are pushed straight to the frontend.

use nxbackup_protocol::{ClientMessage, Event, Request, Response, ServerMessage, SOCKET_PATH};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{oneshot, Mutex};

/// Event name emitted to the frontend.
pub const EVENT_NAME: &str = "nxbackup:event";
/// Emitted when the connection to the daemon drops, so the UI can show that
/// rather than hang.
pub const DISCONNECT_EVENT: &str = "nxbackup:disconnected";

struct Connection {
    writer: Mutex<tokio::net::unix::OwnedWriteHalf>,
    pending: StdMutex<HashMap<u64, oneshot::Sender<Response>>>,
    next_id: AtomicU64,
}

#[derive(Clone, Default)]
pub struct Ipc {
    connection: Arc<Mutex<Option<Arc<Connection>>>>,
}

impl Ipc {
    /// Send a request, connecting first if needed. If the daemon restarts, the
    /// next call reconnects — no need to restart the GUI.
    pub async fn request(&self, app: &AppHandle, request: Request) -> Result<Response, String> {
        let connection = self.ensure_connected(app).await?;

        let id = connection.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        connection
            .pending
            .lock()
            .expect("pending mutex bị poisoned")
            .insert(id, tx);

        let mut line = serde_json::to_vec(&ClientMessage { id, request })
            .map_err(|e| format!("không tạo được request: {e}"))?;
        line.push(b'\n');

        let write_result = {
            let mut writer = connection.writer.lock().await;
            writer
                .write_all(&line)
                .await
                .and(writer.flush().await)
        };
        if let Err(e) = write_result {
            connection
                .pending
                .lock()
                .expect("pending mutex bị poisoned")
                .remove(&id);
            self.drop_connection().await;
            return Err(format!("mất kết nối tới daemon: {e}"));
        }

        rx.await
            .map_err(|_| "daemon đóng kết nối khi đang chờ phản hồi".to_string())
    }

    async fn ensure_connected(&self, app: &AppHandle) -> Result<Arc<Connection>, String> {
        let mut guard = self.connection.lock().await;
        if let Some(connection) = guard.as_ref() {
            return Ok(connection.clone());
        }

        let stream = UnixStream::connect(SOCKET_PATH).await.map_err(|e| {
            format!(
                "không kết nối được {SOCKET_PATH}: {e}. \
                 Kiểm tra: systemctl status nxbackupd"
            )
        })?;
        let (reader, writer) = stream.into_split();
        let connection = Arc::new(Connection {
            writer: Mutex::new(writer),
            pending: StdMutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
        });
        *guard = Some(connection.clone());
        drop(guard);

        tokio::spawn(read_loop(
            self.clone(),
            connection.clone(),
            BufReader::new(reader),
            app.clone(),
        ));
        Ok(connection)
    }

    async fn drop_connection(&self) {
        *self.connection.lock().await = None;
    }
}

async fn read_loop(
    ipc: Ipc,
    connection: Arc<Connection>,
    reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    app: AppHandle,
) {
    let mut lines = reader.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        match serde_json::from_str::<ServerMessage>(&line) {
            Ok(ServerMessage::Reply { id, response }) => {
                let waiter = connection
                    .pending
                    .lock()
                    .expect("pending mutex bị poisoned")
                    .remove(&id);
                // The caller may be gone (tab closed, cancelled) — not an error.
                if let Some(waiter) = waiter {
                    let _ = waiter.send(response);
                }
            }
            Ok(ServerMessage::Event(event)) => emit_event(&app, event),
            Err(e) => eprintln!("bỏ qua message không đọc được: {e}"),
        }
    }

    // Connection lost: wake every pending request so the UI does not freeze.
    connection
        .pending
        .lock()
        .expect("pending mutex bị poisoned")
        .clear();
    ipc.drop_connection().await;
    let _ = app.emit(DISCONNECT_EVENT, ());
}

fn emit_event(app: &AppHandle, event: Event) {
    // The tray reads the same event stream as the frontend, so it stays correct
    // even while the window is hidden.
    if let Some(tray) = app.try_state::<crate::tray::Tray>() {
        tray.apply_event(&event);
    }
    if let Err(e) = app.emit(EVENT_NAME, event) {
        eprintln!("không phát được event ra frontend: {e}");
    }
}
