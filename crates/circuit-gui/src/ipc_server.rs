use circuit_core::{
    Circuit, DocumentSession, ExecutionMode, MutationOp, Request, Response, UndoSnapshot,
    acquire_ipc_lock,
};
use futures_lite::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use gpui_kit::*;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// GPUI entity wrapping the authoritative `DocumentSession` for Prototype B.
///
/// Tracks `external_sync_gen` so mutations originating from IPC, side-pane actions,
/// undo/redo, or save push a fresh YAML buffer into `EditorState`, whereas valid
/// edits typed directly in `EditorState` update `session.circuit` without echoing
/// back and clobbering the user's cursor.
pub struct CircuitDocument {
    pub session: DocumentSession,
    pub ipc_socket_path: PathBuf,
    pub ipc_active: bool,
    pub external_sync_gen: u64,
    last_yaml_edit_at: Option<Instant>,
}

impl CircuitDocument {
    pub fn new(session: DocumentSession, ipc_socket_path: PathBuf, ipc_active: bool) -> Self {
        Self {
            session,
            ipc_socket_path,
            ipc_active,
            external_sync_gen: 1,
            last_yaml_edit_at: None,
        }
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        if self.session.undo().is_some() {
            self.last_yaml_edit_at = None;
            self.external_sync_gen += 1;
            cx.notify();
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) -> bool {
        if self.session.redo().is_some() {
            self.last_yaml_edit_at = None;
            self.external_sync_gen += 1;
            cx.notify();
            true
        } else {
            false
        }
    }

    pub fn save(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        self.session.save_to_disk()?;
        self.last_yaml_edit_at = None;
        cx.notify();
        Ok(())
    }

    /// Apply a side-pane batch mutation atomically and signal the YAML editor to refresh.
    pub fn apply_ui_batch(
        &mut self,
        summary: impl Into<String>,
        ops: &[MutationOp],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.session
            .apply_batch(None, Some(summary.into()), ops)
            .map_err(|e| format!("{}: {}", e.code, e.message))?;
        self.last_yaml_edit_at = None;
        self.external_sync_gen += 1;
        cx.notify();
        Ok(())
    }

    /// Commit a valid `Circuit` parsed from the live YAML editor buffer without bumping
    /// `external_sync_gen` (so the editor keeps its exact text and cursor).
    /// Coalesces rapid consecutive YAML keystrokes within 800ms into a single undo snapshot.
    pub fn apply_yaml_edit(&mut self, mut parsed: Circuit, cx: &mut Context<Self>) -> bool {
        // Ignore revision differences when checking whether the semantic circuit changed.
        parsed.revision = self.session.circuit.revision;
        if parsed == self.session.circuit {
            return false;
        }

        let now = Instant::now();
        let should_coalesce = self
            .last_yaml_edit_at
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(800))
            && self
                .session
                .undo_stack
                .last()
                .is_some_and(|snap| snap.label == "Edit YAML");

        if !should_coalesce {
            self.session.undo_stack.push(UndoSnapshot {
                label: "Edit YAML".to_string(),
                circuit: self.session.circuit.clone(),
                layout: self.session.layout.clone(),
            });
            self.session.redo_stack.clear();
        }
        self.last_yaml_edit_at = Some(now);

        parsed.revision = self.session.circuit.revision + 1;
        self.session.circuit = parsed;
        self.session.dirty = true;
        self.session.last_event = Some(format!("Edited YAML -> rev {}", self.session.circuit.revision));
        cx.notify();
        true
    }
}

struct IpcCommand {
    request: Request,
    reply: futures_channel::oneshot::Sender<Response>,
}

/// Kept alive in a GPUI `Global` for the lifetime of the app so the lockfile stays held
/// and the foreground dispatcher `Task` is never cancelled prematurely.
pub struct IpcRuntime {
    _lock_file: File,
    _dispatcher_task: Task<()>,
    #[allow(dead_code)]
    pub socket_path: PathBuf,
}

impl Global for IpcRuntime {}

/// Start the single-instance `AF_UNIX` NDJSON IPC server bridged to GPUI's main thread
/// via bounded `async_channel` + `futures_channel::oneshot` (zero Tokio).
pub fn start_ipc_server(
    sock_path: PathBuf,
    doc: Entity<CircuitDocument>,
    cx: &mut App,
) -> anyhow::Result<bool> {
    let Some(lock_file) = acquire_ipc_lock(&sock_path)? else {
        eprintln!(
            "circuit-gui: another instance already owns IPC socket {}",
            sock_path.display()
        );
        return Ok(false);
    };

    let (tx, rx) = async_channel::bounded::<IpcCommand>(64);

    let bg = cx.background_executor().clone();
    let bg_conn = bg.clone();
    let bind_path = sock_path.clone();
    bg.spawn(async move {
        let listener = match async_net::unix::UnixListener::bind(&bind_path) {
            Ok(l) => l,
            Err(err) => {
                eprintln!(
                    "circuit-gui: failed to bind IPC socket {}: {err}",
                    bind_path.display()
                );
                return;
            }
        };
        let _ = fs::set_permissions(&bind_path, fs::Permissions::from_mode(0o600));

        while let Ok((stream, _addr)) = listener.accept().await {
            let tx = tx.clone();
            bg_conn
                .spawn(async move {
                    if let Err(err) = handle_connection(stream, tx).await {
                        eprintln!("circuit-gui: IPC connection error: {err}");
                    }
                })
                .detach();
        }
    })
    .detach();

    let dispatcher_task = cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(cmd) = rx.recv().await {
            let response = doc.update(cx, |state, cx| {
                let prev_rev = state.session.circuit.revision;
                let resp = state.session.execute(&cmd.request, ExecutionMode::Ipc);
                if state.session.circuit.revision != prev_rev {
                    state.last_yaml_edit_at = None;
                    state.external_sync_gen += 1;
                }
                cx.notify();
                resp
            });
            let _ = cmd.reply.send(response);
        }
    });

    cx.set_global(IpcRuntime {
        _lock_file: lock_file,
        _dispatcher_task: dispatcher_task,
        socket_path: sock_path,
    });

    Ok(true)
}

async fn handle_connection(
    stream: async_net::unix::UnixStream,
    tx: async_channel::Sender<IpcCommand>,
) -> anyhow::Result<()> {
    let mut write_half = stream.clone();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match serde_json::from_str::<Request>(trimmed) {
            Ok(request) => {
                let (reply_tx, reply_rx) = futures_channel::oneshot::channel();
                if tx
                    .send(IpcCommand {
                        request,
                        reply: reply_tx,
                    })
                    .await
                    .is_err()
                {
                    Response::err(
                        None,
                        "IPC_DISPATCHER_CLOSED",
                        "GUI IPC dispatcher is no longer running",
                        None,
                        ExecutionMode::Ipc,
                        0,
                        false,
                    )
                } else {
                    match reply_rx.await {
                        Ok(resp) => resp,
                        Err(_) => Response::err(
                            None,
                            "IPC_REPLY_DROPPED",
                            "GUI dropped IPC reply channel before responding",
                            None,
                            ExecutionMode::Ipc,
                            0,
                            false,
                        ),
                    }
                }
            }
            Err(err) => Response::err(
                None,
                "INVALID_JSON_REQUEST",
                format!("Failed to parse NDJSON request: {err}"),
                None,
                ExecutionMode::Ipc,
                0,
                false,
            ),
        };

        let mut out = serde_json::to_string(&response)?;
        out.push('\n');
        write_half.write_all(out.as_bytes()).await?;
        write_half.flush().await?;
    }

    Ok(())
}
