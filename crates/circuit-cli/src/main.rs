use anyhow::{Context, Result, bail};
use circuit_core::{
    Action, DocumentSession, ExecutionMode, IpcClientError, MutationOp, Request, Response,
    resolve_socket_path, send_ipc_request,
};
use clap::{Parser, Subcommand, ValueEnum};
use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum OutputPreset {
    Auto,
    Human,
    Agent,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum OutputFormat {
    Text,
    Json,
    Jsonl,
}

#[derive(Debug, Parser)]
#[command(
    name = "circuit-cli",
    about = "Dual-mode CLI (Live AF_UNIX IPC + Headless fallback) for the GPUI Kit circuit prototypes"
)]
struct Cli {
    /// Path to <board>.circuit.yaml (used for headless fallback or document targeting)
    #[arg(
        long,
        global = true,
        default_value = "fixtures/envelope-follower-u1/envelope_follower_u1.circuit.yaml"
    )]
    file: PathBuf,

    /// Override the AF_UNIX IPC socket path
    #[arg(long, global = true)]
    socket: Option<PathBuf>,

    /// Force headless on-disk execution even if the GUI is running
    #[arg(long, global = true, conflicts_with = "gui_only")]
    headless: bool,

    /// Require a live GUI connection; fail instead of falling back to headless mode
    #[arg(long, global = true)]
    gui_only: bool,

    /// Output preset (auto defaults to human on TTY, agent when piped)
    #[arg(long, global = true, value_enum, default_value_t = OutputPreset::Auto)]
    output_preset: OutputPreset,

    /// Explicit output format override
    #[arg(long, global = true, value_enum)]
    output_format: Option<OutputFormat>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// List open GUI windows / workspaces
    WorkspaceList,

    /// Describe the circuit structure (BAML-style progressive discovery)
    Describe {
        /// Case-insensitive substring filter across blocks, components, nets, and review pins
        #[arg(long)]
        search: Option<String>,

        /// Restrict output to one section: blocks, components, nets, or review_pins
        #[arg(long)]
        section: Option<String>,
    },

    /// Run on-demand deterministic Electrical Rules Check (ERC)
    Check {
        /// Include waived diagnostics in output
        #[arg(long)]
        include_waived: bool,
    },

    /// Execute an atomic batch of mutations as a single undoable step
    Batch {
        /// Optimistic concurrency check against current circuit revision
        #[arg(long)]
        expected_revision: Option<u64>,

        /// Human-readable label for the undo stack
        #[arg(long)]
        summary: Option<String>,

        /// Inline JSON array of MutationOp objects
        #[arg(long, conflicts_with = "ops_file")]
        ops_json: Option<String>,

        /// Path to JSON file containing an array of MutationOp objects (use '-' for stdin)
        #[arg(long)]
        ops_file: Option<PathBuf>,

        /// Also persist to disk when executing in Live IPC mode
        #[arg(long)]
        save: bool,
    },

    /// Save the active document to disk
    Save,
}

fn main() -> ExitCode {
    match run() {
        Ok(ok) => {
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<bool> {
    let cli = Cli::parse();

    let action = match &cli.command {
        Commands::WorkspaceList => Action::WorkspaceList,
        Commands::Describe { search, section } => Action::Describe {
            search: search.clone(),
            section: section.clone(),
        },
        Commands::Check { include_waived } => Action::Check {
            include_waived: *include_waived,
        },
        Commands::Batch {
            expected_revision,
            summary,
            ops_json,
            ops_file,
            save,
        } => {
            let raw = if let Some(inline) = ops_json {
                inline.clone()
            } else if let Some(path) = ops_file {
                if path.as_os_str() == "-" {
                    let mut buf = String::new();
                    io::stdin().read_to_string(&mut buf)?;
                    buf
                } else {
                    std::fs::read_to_string(path)
                        .with_context(|| format!("failed to read ops file {}", path.display()))?
                }
            } else {
                bail!("batch requires either --ops-json or --ops-file (use '-' for stdin)");
            };

            let ops: Vec<MutationOp> =
                serde_json::from_str(&raw).context("failed to parse batch ops JSON array")?;

            Action::Batch {
                expected_revision: *expected_revision,
                summary: summary.clone(),
                ops,
                save: *save,
            }
        }
        Commands::Save => Action::DocumentSave,
    };

    let request = Request::new(action);
    let sock_path = resolve_socket_path(cli.socket.as_deref());

    let response = if cli.headless {
        execute_headless(&cli.file, &request)?
    } else {
        match send_ipc_request(&sock_path, &request) {
            Ok(resp) => resp,
            Err(IpcClientError::NotRunning { .. }) => {
                if cli.gui_only {
                    Response::err(
                        request.id.clone(),
                        "GUI_NOT_RUNNING",
                        format!(
                            "No running GUI listening on IPC socket {}",
                            sock_path.display()
                        ),
                        None,
                        ExecutionMode::Ipc,
                        0,
                        false,
                    )
                } else {
                    execute_headless(&cli.file, &request)?
                }
            }
            Err(err) => return Err(err.into()),
        }
    };

    let format = resolve_output_format(cli.output_preset, cli.output_format);
    print_response(&response, &cli.command, format)?;

    Ok(response.ok)
}

fn execute_headless(file: &PathBuf, request: &Request) -> Result<Response> {
    let mut session = DocumentSession::open(file)
        .with_context(|| format!("failed to open circuit file {}", file.display()))?;
    Ok(session.execute(request, ExecutionMode::Headless))
}

fn resolve_output_format(preset: OutputPreset, explicit: Option<OutputFormat>) -> OutputFormat {
    if let Some(fmt) = explicit {
        return fmt;
    }
    match preset {
        OutputPreset::Human => OutputFormat::Text,
        OutputPreset::Agent => OutputFormat::Json,
        OutputPreset::Auto => {
            if io::stdout().is_terminal() {
                OutputFormat::Text
            } else {
                OutputFormat::Json
            }
        }
    }
}

fn print_response(response: &Response, command: &Commands, format: OutputFormat) -> Result<()> {
    match format {
        OutputFormat::Json => {
            println!("{}", serde_json::to_string_pretty(response)?);
        }
        OutputFormat::Jsonl => {
            println!("{}", serde_json::to_string(response)?);
        }
        OutputFormat::Text => {
            if !response.ok {
                if let Some(err) = &response.error {
                    println!(
                        "ERROR [{}] ({:?} rev {}): {}",
                        err.code, response.meta.mode, response.meta.revision, err.message
                    );
                }
                return Ok(());
            }

            let mode = match response.meta.mode {
                ExecutionMode::Ipc => "ipc",
                ExecutionMode::Headless => "headless",
            };
            let dirty_tag = if response.meta.dirty { " [dirty]" } else { "" };

            match (command, &response.data) {
                (Commands::Describe { .. }, Some(data)) => {
                    let c = &data["circuit"];
                    let counts = &c["counts"];
                    println!(
                        "{} (rev {}{dirty_tag}, mode={mode})",
                        c["name"].as_str().unwrap_or("Circuit"),
                        response.meta.revision
                    );
                    println!(
                        "  Blocks: {} | Components: {} | Units: {} | Nets: {} | ERC: {} err / {} warn | Review Pins: {} ({} open)",
                        counts["blocks"],
                        counts["components"],
                        counts["units"],
                        counts["nets"],
                        counts["erc_errors"],
                        counts["erc_warnings"],
                        counts["review_pins"],
                        counts["open_review_pins"]
                    );
                }
                (Commands::Check { .. }, Some(data)) => {
                    println!(
                        "ERC Check: {} error(s), {} warning(s), {} waived (rev {}{dirty_tag}, mode={mode})",
                        data["error_count"],
                        data["warning_count"],
                        data["waived_count"],
                        response.meta.revision
                    );
                    if let Some(diags) = data["diagnostics"].as_array() {
                        for d in diags {
                            println!(
                                "  [{}] {}: {}",
                                d["severity"].as_str().unwrap_or("?").to_uppercase(),
                                d["key"].as_str().unwrap_or(""),
                                d["message"].as_str().unwrap_or("")
                            );
                        }
                    }
                }
                (Commands::Batch { .. }, Some(data)) => {
                    println!(
                        "Batch applied {} op(s) -> rev {}{dirty_tag} (saved={}, mode={mode})",
                        data["applied"],
                        response.meta.revision,
                        data["saved"].as_bool().unwrap_or(false)
                    );
                }
                _ => {
                    println!("{}", serde_json::to_string_pretty(response)?);
                }
            }
        }
    }
    Ok(())
}
