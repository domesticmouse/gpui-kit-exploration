use circuit_core::{
    DocumentSession, ExecutionMode, LayoutPoint, LayoutUnit, MutationOp, Request, Response,
    ReviewOwner, ReviewPinTargetInput, UndoSnapshot, acquire_ipc_lock,
};
use futures_lite::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use gpui_kit::*;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use uuid::Uuid;

/// GPUI entity wrapping the authoritative `DocumentSession` for all prototypes.
pub struct CircuitDocument {
    pub session: DocumentSession,
    #[allow(dead_code)]
    pub ipc_socket_path: PathBuf,
    pub ipc_active: bool,
}

impl CircuitDocument {
    pub fn new(session: DocumentSession, ipc_socket_path: PathBuf, ipc_active: bool) -> Self {
        Self {
            session,
            ipc_socket_path,
            ipc_active,
        }
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        if self.session.undo().is_some() {
            cx.notify();
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) -> bool {
        if self.session.redo().is_some() {
            cx.notify();
            true
        } else {
            false
        }
    }

    pub fn save(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        self.session.save_to_disk()?;
        cx.notify();
        Ok(())
    }

    pub fn apply_ops(
        &mut self,
        summary: impl Into<String>,
        ops: Vec<MutationOp>,
        cx: &mut Context<Self>,
    ) -> std::result::Result<(), String> {
        match self.session.apply_batch(None, Some(summary.into()), &ops) {
            Ok(_) => {
                cx.notify();
                Ok(())
            }
            Err(err) => Err(format!("{}: {}", err.code, err.message)),
        }
    }

    /// Commit a drag-grouped unit move as a single undoable step in `DocumentSession`.
    /// Call after live-previewing the drag on `self.session.layout.units`.
    pub fn commit_drag_move(
        &mut self,
        unit_id: Uuid,
        before: LayoutUnit,
        after: LayoutUnit,
        label: String,
        cx: &mut Context<Self>,
    ) {
        let mut before_layout = self.session.layout.clone();
        before_layout.units.insert(unit_id, before);

        self.session.undo_stack.push(UndoSnapshot {
            label: label.clone(),
            circuit: self.session.circuit.clone(),
            layout: before_layout,
        });
        self.session.redo_stack.clear();

        self.session.layout.units.insert(unit_id, after);
        self.session.circuit.revision += 1;
        self.session.dirty = true;
        self.session.last_event = Some(format!("{label} -> rev {}", self.session.circuit.revision));
        cx.notify();
    }

    /// Add a semantic Review Pin and optionally anchor its 2D Sheet Layout coordinate in one undo step.
    pub fn add_review_pin_at(
        &mut self,
        target: ReviewPinTargetInput,
        owner: ReviewOwner,
        author: String,
        title: String,
        body: String,
        pos: Option<LayoutPoint>,
        cx: &mut Context<Self>,
    ) -> Result<Uuid, String> {
        let summary = format!("Add review pin: {title}");
        let res = self.session.apply_batch(
            None,
            Some(summary),
            &[MutationOp::AddReviewPin {
                target,
                owner,
                author,
                title,
                body,
            }],
        );
        match res {
            Ok(_) => {
                let pin_id = self
                    .session
                    .circuit
                    .review_pins
                    .last()
                    .map(|p| p.id)
                    .ok_or_else(|| "Review pin missing after batch".to_string())?;
                if let Some(pt) = pos {
                    self.session.layout.review_pins.insert(pin_id, pt);
                }
                cx.notify();
                Ok(pin_id)
            }
            Err(err) => Err(err.message),
        }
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

    // 1. Background IPC accept loop on GPUI's BackgroundExecutor (uses async-io kqueue reactor).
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

    // 2. Foreground dispatcher on macOS GCD main thread (zero polling).
    let dispatcher_task = cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(cmd) = rx.recv().await {
            let response = doc.update(cx, |state, cx| {
                let resp = state.session.execute(&cmd.request, ExecutionMode::Ipc);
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
