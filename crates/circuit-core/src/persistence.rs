use crate::model::{Circuit, SheetLayout, SymbolCatalog};
use anyhow::{Context, Result};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

/// Derive sibling `.symbols.yaml` and `.layout.yaml` paths from a `<board>.circuit.yaml` path.
pub fn derive_workspace_paths(circuit_path: &Path) -> (PathBuf, PathBuf) {
    let file_name = circuit_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("board.circuit.yaml");
    let stem = file_name
        .strip_suffix(".circuit.yaml")
        .or_else(|| file_name.strip_suffix(".yaml"))
        .unwrap_or(file_name);
    let parent = circuit_path.parent().unwrap_or_else(|| Path::new("."));
    (
        parent.join(format!("{stem}.symbols.yaml")),
        parent.join(format!("{stem}.layout.yaml")),
    )
}

fn lockfile_path_for(target: &Path) -> PathBuf {
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document");
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!(".{file_name}.lock"))
}

fn open_lockfile(target: &Path) -> Result<File> {
    let lock_path = lockfile_path_for(target);
    if let Some(parent) = lock_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("failed to open lockfile {}", lock_path.display()))
}

/// Atomically write bytes to `target_path` under an exclusive advisory `flock(2)` on its persistent sibling lockfile.
pub fn atomic_write_locked(target_path: &Path, bytes: &[u8]) -> Result<()> {
    let lock_file = open_lockfile(target_path)?;
    lock_file
        .lock()
        .with_context(|| format!("failed to acquire exclusive lock for {}", target_path.display()))?;

    let parent = target_path.parent().unwrap_or_else(|| Path::new("."));
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };

    let mut temp = NamedTempFile::new_in(parent)
        .with_context(|| format!("failed to create temp file in {}", parent.display()))?;
    temp.write_all(bytes)?;
    temp.flush()?;
    // On macOS, sync_all() issues F_FULLFSYNC for APFS crash safety.
    temp.as_file().sync_all()?;
    temp.persist(target_path)
        .map_err(|e| e.error)
        .with_context(|| format!("failed to atomically persist {}", target_path.display()))?;

    drop(lock_file);
    Ok(())
}

/// Read a file under a shared advisory `flock(2)` on its persistent sibling lockfile.
pub fn read_locked(target_path: &Path) -> Result<String> {
    let lock_file = open_lockfile(target_path)?;
    lock_file
        .lock_shared()
        .with_context(|| format!("failed to acquire shared lock for {}", target_path.display()))?;
    let text = fs::read_to_string(target_path)
        .with_context(|| format!("failed to read {}", target_path.display()))?;
    drop(lock_file);
    Ok(text)
}

pub fn load_circuit(circuit_path: &Path) -> Result<Circuit> {
    let yaml = read_locked(circuit_path)?;
    serde_yaml_ng::from_str(&yaml)
        .with_context(|| format!("failed to parse circuit YAML {}", circuit_path.display()))
}

pub fn save_circuit(circuit_path: &Path, circuit: &Circuit) -> Result<()> {
    let yaml = serde_yaml_ng::to_string(circuit).context("failed to serialize circuit YAML")?;
    atomic_write_locked(circuit_path, yaml.as_bytes())
}

pub fn load_symbols(symbols_path: &Path) -> Result<SymbolCatalog> {
    if !symbols_path.exists() {
        return Ok(SymbolCatalog::default());
    }
    let yaml = read_locked(symbols_path)?;
    serde_yaml_ng::from_str(&yaml)
        .with_context(|| format!("failed to parse symbols YAML {}", symbols_path.display()))
}

pub fn load_layout(layout_path: &Path) -> Result<SheetLayout> {
    if !layout_path.exists() {
        return Ok(SheetLayout::default());
    }
    let yaml = read_locked(layout_path)?;
    serde_yaml_ng::from_str(&yaml)
        .with_context(|| format!("failed to parse layout YAML {}", layout_path.display()))
}

pub fn save_layout(layout_path: &Path, layout: &SheetLayout) -> Result<()> {
    let yaml = serde_yaml_ng::to_string(layout).context("failed to serialize layout YAML")?;
    atomic_write_locked(layout_path, yaml.as_bytes())
}
