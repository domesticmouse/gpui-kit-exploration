use crate::erc::run_erc;
use crate::model::{
    AssemblyBucket, Circuit, ErcDiagnostic, ErcSeverity, ErcWaiver, LayoutUnit, PinState,
    ReviewComment, ReviewOwner, ReviewPin, ReviewPinTarget, ReviewStatus, SheetLayout,
    SymbolCatalog,
};
use crate::persistence::{
    derive_workspace_paths, load_circuit, load_layout, load_symbols, save_circuit, save_layout,
};
use anyhow::Result;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    #[default]
    ActiveWindow,
    Window {
        window_id: u64,
    },
    Document {
        path: PathBuf,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Request {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub target: Target,
    pub action: Action,
}

fn default_version() -> u32 {
    PROTOCOL_VERSION
}

impl Request {
    pub fn new(action: Action) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            id: Some(Uuid::new_v4().to_string()),
            target: Target::ActiveWindow,
            action,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Action {
    WorkspaceList,
    Describe {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        search: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        section: Option<String>,
    },
    Check {
        #[serde(default)]
        include_waived: bool,
    },
    Batch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_revision: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        ops: Vec<MutationOp>,
        #[serde(default)]
        save: bool,
    },
    DocumentSave,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MutationOp {
    ConnectPin {
        component: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<u32>,
        pin: String,
        net: String,
    },
    DisconnectPin {
        component: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<u32>,
        pin: String,
    },
    SetPinNoConnect {
        component: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<u32>,
        pin: String,
    },
    UpdateComponent {
        component: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assembly_bucket: Option<AssemblyBucket>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lcsc: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mpn: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notes: Option<String>,
    },
    MoveUnit {
        component: String,
        unit: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        block: Option<String>,
    },
    AddReviewPin {
        target: ReviewPinTargetInput,
        owner: ReviewOwner,
        author: String,
        title: String,
        body: String,
    },
    ResolveReviewPin {
        id: String,
        resolved: bool,
    },
    AddErcWaiver {
        diagnostic_key: String,
        rationale: String,
        author: String,
    },
    UpdateLayoutUnit {
        unit_id: Uuid,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotation: Option<f64>,
    },
}

/// Human- or agent-friendly target specifier accepting either UUIDs or names/refdes.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewPinTargetInput {
    Circuit,
    Block { block: String },
    Component { component: String },
    Unit { component: String, unit: u32 },
    Pin { component: String, pin: String },
    Net { net: String },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    Ipc,
    Headless,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ResponseMeta {
    pub mode: ExecutionMode,
    pub revision: u64,
    pub dirty: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ErrorPayload {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Response {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorPayload>,
    pub meta: ResponseMeta,
}

impl Response {
    pub fn ok(
        id: Option<String>,
        data: serde_json::Value,
        mode: ExecutionMode,
        revision: u64,
        dirty: bool,
    ) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            id,
            ok: true,
            data: Some(data),
            error: None,
            meta: ResponseMeta {
                mode,
                revision,
                dirty,
            },
        }
    }

    pub fn err(
        id: Option<String>,
        code: impl Into<String>,
        message: impl Into<String>,
        details: Option<serde_json::Value>,
        mode: ExecutionMode,
        revision: u64,
        dirty: bool,
    ) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            id,
            ok: false,
            data: None,
            error: Some(ErrorPayload {
                code: code.into(),
                message: message.into(),
                details,
            }),
            meta: ResponseMeta {
                mode,
                revision,
                dirty,
            },
        }
    }
}

/// Snapshot stored on the document undo/redo stack so any single GUI edit or atomic CLI batch
/// undoes cleanly in a single Cmd+Z step.
#[derive(Debug, Clone)]
pub struct UndoSnapshot {
    pub label: String,
    pub circuit: Circuit,
    pub layout: SheetLayout,
}

/// Authoritative in-memory document state shared by headless CLI and all GPUI prototypes.
#[derive(Debug, Clone)]
pub struct DocumentSession {
    pub circuit_path: PathBuf,
    pub symbols_path: PathBuf,
    pub layout_path: PathBuf,
    pub circuit: Circuit,
    pub symbols: SymbolCatalog,
    pub layout: SheetLayout,
    pub dirty: bool,
    pub undo_stack: Vec<UndoSnapshot>,
    pub redo_stack: Vec<UndoSnapshot>,
    pub last_event: Option<String>,
}

impl DocumentSession {
    pub fn open(circuit_path: impl AsRef<Path>) -> Result<Self> {
        let circuit_path = circuit_path.as_ref().to_path_buf();
        let (symbols_path, layout_path) = derive_workspace_paths(&circuit_path);
        let circuit = load_circuit(&circuit_path)?;
        let symbols = load_symbols(&symbols_path)?;
        let layout = load_layout(&layout_path)?;
        Ok(Self {
            circuit_path,
            symbols_path,
            layout_path,
            circuit,
            symbols,
            layout,
            dirty: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_event: Some("Loaded circuit from disk".to_string()),
        })
    }

    pub fn save_to_disk(&mut self) -> Result<()> {
        save_circuit(&self.circuit_path, &self.circuit)?;
        if !self.layout.units.is_empty() || !self.layout.review_pins.is_empty() {
            save_layout(&self.layout_path, &self.layout)?;
        }
        self.dirty = false;
        self.last_event = Some(format!("Saved rev {}", self.circuit.revision));
        Ok(())
    }

    pub fn erc(&self) -> Vec<ErcDiagnostic> {
        run_erc(&self.circuit)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo(&mut self) -> Option<String> {
        let prev = self.undo_stack.pop()?;
        let label = prev.label.clone();
        self.redo_stack.push(UndoSnapshot {
            label: label.clone(),
            circuit: self.circuit.clone(),
            layout: self.layout.clone(),
        });
        self.circuit = prev.circuit;
        self.layout = prev.layout;
        self.dirty = true;
        self.last_event = Some(format!("Undo: {label}"));
        Some(label)
    }

    pub fn redo(&mut self) -> Option<String> {
        let next = self.redo_stack.pop()?;
        let label = next.label.clone();
        self.undo_stack.push(UndoSnapshot {
            label: label.clone(),
            circuit: self.circuit.clone(),
            layout: self.layout.clone(),
        });
        self.circuit = next.circuit;
        self.layout = next.layout;
        self.dirty = true;
        self.last_event = Some(format!("Redo: {label}"));
        Some(label)
    }

    /// Apply a batch of mutations atomically as a single undoable step.
    pub fn apply_batch(
        &mut self,
        expected_revision: Option<u64>,
        summary: Option<String>,
        ops: &[MutationOp],
    ) -> std::result::Result<serde_json::Value, ErrorPayload> {
        if let Some(expected) = expected_revision
            && expected != self.circuit.revision
        {
            return Err(ErrorPayload {
                code: "REVISION_CONFLICT".to_string(),
                message: format!(
                    "Expected revision {expected}, but current revision is {}",
                    self.circuit.revision
                ),
                details: Some(json!({
                    "expected_revision": expected,
                    "current_revision": self.circuit.revision,
                })),
            });
        }

        if ops.is_empty() {
            return Err(ErrorPayload {
                code: "EMPTY_BATCH".to_string(),
                message: "Batch must contain at least one operation".to_string(),
                details: None,
            });
        }

        let mut candidate_circuit = self.circuit.clone();
        let mut candidate_layout = self.layout.clone();
        let mut results = Vec::with_capacity(ops.len());

        for (index, op) in ops.iter().enumerate() {
            match apply_single_op(&mut candidate_circuit, &mut candidate_layout, op) {
                Ok(val) => results.push(val),
                Err(mut err) => {
                    err.details = Some(json!({
                        "op_index": index,
                        "prior_details": err.details,
                    }));
                    return Err(err);
                }
            }
        }

        let label = summary.unwrap_or_else(|| format!("Batch ({} ops)", ops.len()));
        self.undo_stack.push(UndoSnapshot {
            label: label.clone(),
            circuit: self.circuit.clone(),
            layout: self.layout.clone(),
        });
        self.redo_stack.clear();

        candidate_circuit.revision += 1;
        self.circuit = candidate_circuit;
        self.layout = candidate_layout;
        self.dirty = true;
        self.last_event = Some(format!("{label} -> rev {}", self.circuit.revision));

        Ok(json!({
            "applied": ops.len(),
            "revision": self.circuit.revision,
            "summary": label,
            "results": results,
        }))
    }

    pub fn execute(&mut self, request: &Request, mode: ExecutionMode) -> Response {
        let req_id = request.id.clone();
        match &request.action {
            Action::WorkspaceList => Response::ok(
                req_id,
                json!({
                    "windows": [{
                        "window_id": 1,
                        "active": true,
                        "document_path": self.circuit_path,
                        "circuit_name": self.circuit.name,
                        "revision": self.circuit.revision,
                        "dirty": self.dirty,
                    }]
                }),
                mode,
                self.circuit.revision,
                self.dirty,
            ),
            Action::Describe { search, section } => {
                let data = build_describe_payload(&self.circuit, search.as_deref(), section.as_deref());
                Response::ok(req_id, data, mode, self.circuit.revision, self.dirty)
            }
            Action::Check { include_waived } => {
                let all_diags = run_erc(&self.circuit);
                let active_errors = all_diags
                    .iter()
                    .filter(|d| !d.waived && d.severity == ErcSeverity::Error)
                    .count();
                let active_warnings = all_diags
                    .iter()
                    .filter(|d| !d.waived && d.severity == ErcSeverity::Warning)
                    .count();
                let waived_count = all_diags.iter().filter(|d| d.waived).count();
                let filtered: Vec<&ErcDiagnostic> = all_diags
                    .iter()
                    .filter(|d| *include_waived || !d.waived)
                    .collect();

                Response::ok(
                    req_id,
                    json!({
                        "circuit": self.circuit.name,
                        "revision": self.circuit.revision,
                        "error_count": active_errors,
                        "warning_count": active_warnings,
                        "waived_count": waived_count,
                        "diagnostics": filtered,
                    }),
                    mode,
                    self.circuit.revision,
                    self.dirty,
                )
            }
            Action::Batch {
                expected_revision,
                summary,
                ops,
                save,
            } => match self.apply_batch(*expected_revision, summary.clone(), ops) {
                Ok(mut data) => {
                    let should_save = matches!(mode, ExecutionMode::Headless) || *save;
                    if should_save {
                        if let Err(err) = self.save_to_disk() {
                            return Response::err(
                                req_id,
                                "SAVE_FAILED",
                                format!("Mutations applied in memory, but save failed: {err}"),
                                None,
                                mode,
                                self.circuit.revision,
                                self.dirty,
                            );
                        }
                        if let Some(obj) = data.as_object_mut() {
                            obj.insert("saved".to_string(), json!(true));
                        }
                    } else if let Some(obj) = data.as_object_mut() {
                        obj.insert("saved".to_string(), json!(false));
                    }
                    Response::ok(req_id, data, mode, self.circuit.revision, self.dirty)
                }
                Err(err) => Response::err(
                    req_id,
                    err.code,
                    err.message,
                    err.details,
                    mode,
                    self.circuit.revision,
                    self.dirty,
                ),
            },
            Action::DocumentSave => match self.save_to_disk() {
                Ok(()) => Response::ok(
                    req_id,
                    json!({
                        "saved": true,
                        "path": self.circuit_path,
                        "revision": self.circuit.revision,
                    }),
                    mode,
                    self.circuit.revision,
                    self.dirty,
                ),
                Err(err) => Response::err(
                    req_id,
                    "SAVE_FAILED",
                    err.to_string(),
                    None,
                    mode,
                    self.circuit.revision,
                    self.dirty,
                ),
            },
        }
    }
}

fn apply_single_op(
    circuit: &mut Circuit,
    layout: &mut SheetLayout,
    op: &MutationOp,
) -> std::result::Result<serde_json::Value, ErrorPayload> {
    match op {
        MutationOp::ConnectPin {
            component,
            unit,
            pin,
            net,
        } => {
            let net_id = circuit
                .find_net(net)
                .map(|n| n.id)
                .ok_or_else(|| ErrorPayload {
                    code: "NET_NOT_FOUND".to_string(),
                    message: format!("Net '{net}' not found"),
                    details: None,
                })?;
            let net_name = circuit.net_name(net_id).unwrap_or(net).to_string();

            let comp = circuit
                .find_component_mut(component)
                .ok_or_else(|| ErrorPayload {
                    code: "COMPONENT_NOT_FOUND".to_string(),
                    message: format!("Component '{component}' not found"),
                    details: None,
                })?;
            let refdes = comp.refdes.clone();

            let target_pin = find_pin_mut(&mut comp.units, *unit, pin).ok_or_else(|| ErrorPayload {
                code: "PIN_NOT_FOUND".to_string(),
                message: format!("Pin '{pin}' not found on component '{refdes}'"),
                details: None,
            })?;
            target_pin.state = PinState::Connected { net_id };

            Ok(json!({
                "op": "connect_pin",
                "component": refdes,
                "pin": pin,
                "net": net_name,
                "net_id": net_id,
            }))
        }
        MutationOp::DisconnectPin {
            component,
            unit,
            pin,
        } => {
            let comp = circuit
                .find_component_mut(component)
                .ok_or_else(|| ErrorPayload {
                    code: "COMPONENT_NOT_FOUND".to_string(),
                    message: format!("Component '{component}' not found"),
                    details: None,
                })?;
            let refdes = comp.refdes.clone();
            let target_pin = find_pin_mut(&mut comp.units, *unit, pin).ok_or_else(|| ErrorPayload {
                code: "PIN_NOT_FOUND".to_string(),
                message: format!("Pin '{pin}' not found on component '{refdes}'"),
                details: None,
            })?;
            target_pin.state = PinState::Floating;

            Ok(json!({
                "op": "disconnect_pin",
                "component": refdes,
                "pin": pin,
            }))
        }
        MutationOp::SetPinNoConnect {
            component,
            unit,
            pin,
        } => {
            let comp = circuit
                .find_component_mut(component)
                .ok_or_else(|| ErrorPayload {
                    code: "COMPONENT_NOT_FOUND".to_string(),
                    message: format!("Component '{component}' not found"),
                    details: None,
                })?;
            let refdes = comp.refdes.clone();
            let target_pin = find_pin_mut(&mut comp.units, *unit, pin).ok_or_else(|| ErrorPayload {
                code: "PIN_NOT_FOUND".to_string(),
                message: format!("Pin '{pin}' not found on component '{refdes}'"),
                details: None,
            })?;
            target_pin.state = PinState::NoConnect;

            Ok(json!({
                "op": "set_pin_no_connect",
                "component": refdes,
                "pin": pin,
            }))
        }
        MutationOp::UpdateComponent {
            component,
            value,
            assembly_bucket,
            lcsc,
            mpn,
            notes,
        } => {
            let comp = circuit
                .find_component_mut(component)
                .ok_or_else(|| ErrorPayload {
                    code: "COMPONENT_NOT_FOUND".to_string(),
                    message: format!("Component '{component}' not found"),
                    details: None,
                })?;
            if let Some(v) = value {
                comp.value = v.clone();
            }
            if let Some(bucket) = assembly_bucket {
                comp.assembly_bucket = *bucket;
            }
            if let Some(l) = lcsc {
                comp.lcsc = if l.is_empty() { None } else { Some(l.clone()) };
            }
            if let Some(m) = mpn {
                comp.mpn = if m.is_empty() { None } else { Some(m.clone()) };
            }
            if let Some(n) = notes {
                comp.notes = if n.is_empty() { None } else { Some(n.clone()) };
            }
            Ok(json!({
                "op": "update_component",
                "component": comp.refdes,
                "value": comp.value,
                "assembly_bucket": comp.assembly_bucket,
            }))
        }
        MutationOp::MoveUnit {
            component,
            unit,
            block,
        } => {
            let block_id = match block {
                Some(b) => Some(
                    circuit
                        .find_block(b)
                        .map(|blk| blk.id)
                        .ok_or_else(|| ErrorPayload {
                            code: "BLOCK_NOT_FOUND".to_string(),
                            message: format!("Block '{b}' not found"),
                            details: None,
                        })?,
                ),
                None => None,
            };
            let comp = circuit
                .find_component_mut(component)
                .ok_or_else(|| ErrorPayload {
                    code: "COMPONENT_NOT_FOUND".to_string(),
                    message: format!("Component '{component}' not found"),
                    details: None,
                })?;
            let refdes = comp.refdes.clone();
            let target_unit = comp
                .units
                .iter_mut()
                .find(|u| u.unit_number == *unit)
                .ok_or_else(|| ErrorPayload {
                    code: "UNIT_NOT_FOUND".to_string(),
                    message: format!("Unit {unit} not found on component '{refdes}'"),
                    details: None,
                })?;
            target_unit.block_id = block_id;

            Ok(json!({
                "op": "move_unit",
                "component": refdes,
                "unit": unit,
                "block_id": block_id,
            }))
        }
        MutationOp::AddReviewPin {
            target,
            owner,
            author,
            title,
            body,
        } => {
            let resolved_target = resolve_review_pin_target(circuit, target)?;
            let id = Uuid::new_v4();
            circuit.review_pins.push(ReviewPin {
                id,
                target: resolved_target.clone(),
                owner: *owner,
                status: ReviewStatus::Open,
                title: title.clone(),
                comments: vec![ReviewComment {
                    author: author.clone(),
                    owner: *owner,
                    body: body.clone(),
                }],
            });
            Ok(json!({
                "op": "add_review_pin",
                "id": id,
                "title": title,
                "owner": owner,
                "target": resolved_target,
            }))
        }
        MutationOp::ResolveReviewPin { id, resolved } => {
            let pin_uuid = Uuid::parse_str(id).map_err(|_| ErrorPayload {
                code: "INVALID_UUID".to_string(),
                message: format!("Review pin id '{id}' is not a valid UUID"),
                details: None,
            })?;
            let rpin = circuit
                .review_pins
                .iter_mut()
                .find(|p| p.id == pin_uuid)
                .ok_or_else(|| ErrorPayload {
                    code: "REVIEW_PIN_NOT_FOUND".to_string(),
                    message: format!("Review pin '{id}' not found"),
                    details: None,
                })?;
            rpin.status = if *resolved {
                ReviewStatus::Resolved
            } else {
                ReviewStatus::Open
            };
            Ok(json!({
                "op": "resolve_review_pin",
                "id": pin_uuid,
                "status": rpin.status,
            }))
        }
        MutationOp::AddErcWaiver {
            diagnostic_key,
            rationale,
            author,
        } => {
            let id = Uuid::new_v4();
            circuit.erc_waivers.push(ErcWaiver {
                id,
                diagnostic_key: diagnostic_key.clone(),
                rationale: rationale.clone(),
                author: author.clone(),
            });
            Ok(json!({
                "op": "add_erc_waiver",
                "id": id,
                "diagnostic_key": diagnostic_key,
            }))
        }
        MutationOp::UpdateLayoutUnit {
            unit_id,
            x,
            y,
            rotation,
        } => {
            let entry = layout.units.entry(*unit_id).or_insert(LayoutUnit {
                x: *x,
                y: *y,
                rotation: 0.0,
            });
            entry.x = *x;
            entry.y = *y;
            if let Some(rot) = rotation {
                entry.rotation = *rot;
            }
            Ok(json!({
                "op": "update_layout_unit",
                "unit_id": unit_id,
                "x": entry.x,
                "y": entry.y,
                "rotation": entry.rotation,
            }))
        }
    }
}

fn find_pin_mut<'a>(
    units: &'a mut [crate::model::Unit],
    unit_number: Option<u32>,
    pin_num: &str,
) -> Option<&'a mut crate::model::Pin> {
    for unit in units {
        if let Some(req_unit) = unit_number
            && unit.unit_number != req_unit
        {
            continue;
        }
        if let Some(pin) = unit
            .pins
            .iter_mut()
            .find(|p| p.number.eq_ignore_ascii_case(pin_num))
        {
            return Some(pin);
        }
    }
    None
}

fn resolve_review_pin_target(
    circuit: &Circuit,
    input: &ReviewPinTargetInput,
) -> std::result::Result<ReviewPinTarget, ErrorPayload> {
    match input {
        ReviewPinTargetInput::Circuit => Ok(ReviewPinTarget::Circuit),
        ReviewPinTargetInput::Block { block } => {
            let b = circuit.find_block(block).ok_or_else(|| ErrorPayload {
                code: "BLOCK_NOT_FOUND".to_string(),
                message: format!("Block '{block}' not found"),
                details: None,
            })?;
            Ok(ReviewPinTarget::Block { block_id: b.id })
        }
        ReviewPinTargetInput::Component { component } => {
            let c = circuit
                .find_component(component)
                .ok_or_else(|| ErrorPayload {
                    code: "COMPONENT_NOT_FOUND".to_string(),
                    message: format!("Component '{component}' not found"),
                    details: None,
                })?;
            Ok(ReviewPinTarget::Component { component_id: c.id })
        }
        ReviewPinTargetInput::Unit { component, unit } => {
            let c = circuit
                .find_component(component)
                .ok_or_else(|| ErrorPayload {
                    code: "COMPONENT_NOT_FOUND".to_string(),
                    message: format!("Component '{component}' not found"),
                    details: None,
                })?;
            let u = c
                .units
                .iter()
                .find(|u| u.unit_number == *unit)
                .ok_or_else(|| ErrorPayload {
                    code: "UNIT_NOT_FOUND".to_string(),
                    message: format!("Unit {unit} not found on '{}'", c.refdes),
                    details: None,
                })?;
            Ok(ReviewPinTarget::Unit {
                component_id: c.id,
                unit_id: u.id,
            })
        }
        ReviewPinTargetInput::Pin { component, pin } => {
            let c = circuit
                .find_component(component)
                .ok_or_else(|| ErrorPayload {
                    code: "COMPONENT_NOT_FOUND".to_string(),
                    message: format!("Component '{component}' not found"),
                    details: None,
                })?;
            for u in &c.units {
                if u.pins
                    .iter()
                    .any(|p| p.number.eq_ignore_ascii_case(pin))
                {
                    return Ok(ReviewPinTarget::Pin {
                        component_id: c.id,
                        unit_id: u.id,
                        pin_number: pin.clone(),
                    });
                }
            }
            Err(ErrorPayload {
                code: "PIN_NOT_FOUND".to_string(),
                message: format!("Pin '{pin}' not found on '{}'", c.refdes),
                details: None,
            })
        }
        ReviewPinTargetInput::Net { net } => {
            let n = circuit.find_net(net).ok_or_else(|| ErrorPayload {
                code: "NET_NOT_FOUND".to_string(),
                message: format!("Net '{net}' not found"),
                details: None,
            })?;
            Ok(ReviewPinTarget::Net { net_id: n.id })
        }
    }
}

fn build_describe_payload(
    circuit: &Circuit,
    search: Option<&str>,
    section: Option<&str>,
) -> serde_json::Value {
    let needle = search.map(|s| s.to_ascii_lowercase());
    let matches_needle = |haystack: &str| -> bool {
        match &needle {
            Some(n) => haystack.to_ascii_lowercase().contains(n),
            None => true,
        }
    };

    let erc = run_erc(circuit);
    let erc_errors = erc
        .iter()
        .filter(|d| !d.waived && d.severity == ErcSeverity::Error)
        .count();
    let erc_warnings = erc
        .iter()
        .filter(|d| !d.waived && d.severity == ErcSeverity::Warning)
        .count();

    let blocks: Vec<serde_json::Value> = circuit
        .blocks
        .iter()
        .filter(|b| matches_needle(&b.name) || b.description.as_deref().is_some_and(&matches_needle))
        .map(|b| {
            let unit_count = circuit
                .components
                .iter()
                .flat_map(|c| c.units.iter())
                .filter(|u| u.block_id == Some(b.id))
                .count();
            json!({
                "id": b.id,
                "name": b.name,
                "description": b.description,
                "unit_count": unit_count,
            })
        })
        .collect();

    let components: Vec<serde_json::Value> = circuit
        .components
        .iter()
        .filter(|c| {
            matches_needle(&c.refdes)
                || matches_needle(&c.value)
                || matches_needle(&c.symbol_id)
                || matches_needle(c.assembly_bucket.label())
                || c.lcsc.as_deref().is_some_and(&matches_needle)
        })
        .map(|c| {
            json!({
                "id": c.id,
                "refdes": c.refdes,
                "value": c.value,
                "symbol_id": c.symbol_id,
                "footprint": c.footprint,
                "assembly_bucket": c.assembly_bucket,
                "lcsc": c.lcsc,
                "unit_count": c.units.len(),
            })
        })
        .collect();

    let nets: Vec<serde_json::Value> = circuit
        .nets
        .iter()
        .filter(|n| matches_needle(&n.name))
        .map(|n| {
            let pin_count = circuit
                .components
                .iter()
                .flat_map(|c| c.units.iter())
                .flat_map(|u| u.pins.iter())
                .filter(|p| matches!(p.state, PinState::Connected { net_id } if net_id == n.id))
                .count();
            json!({
                "id": n.id,
                "name": n.name,
                "is_power_rail": n.is_power_rail,
                "externally_driven": n.externally_driven,
                "pin_count": pin_count,
            })
        })
        .collect();

    let review_pins: Vec<serde_json::Value> = circuit
        .review_pins
        .iter()
        .filter(|p| matches_needle(&p.title) || p.comments.iter().any(|c| matches_needle(&c.body)))
        .map(|p| {
            json!({
                "id": p.id,
                "title": p.title,
                "owner": p.owner,
                "status": p.status,
                "orphaned": circuit.is_review_pin_orphaned(p),
                "target": p.target,
                "comment_count": p.comments.len(),
            })
        })
        .collect();

    let mut summary = json!({
        "circuit": {
            "id": circuit.id,
            "name": circuit.name,
            "revision": circuit.revision,
            "counts": {
                "blocks": circuit.blocks.len(),
                "components": circuit.components.len(),
                "units": circuit.total_units(),
                "pins": circuit.total_pins(),
                "nets": circuit.nets.len(),
                "erc_errors": erc_errors,
                "erc_warnings": erc_warnings,
                "review_pins": circuit.review_pins.len(),
                "open_review_pins": circuit.review_pins.iter().filter(|p| p.status == ReviewStatus::Open).count(),
            }
        }
    });

    if let Some(obj) = summary.as_object_mut() {
        let include = |name: &str| section.is_none() || section == Some(name);
        if include("blocks") {
            obj.insert("blocks".to_string(), json!(blocks));
        }
        if include("components") {
            obj.insert("components".to_string(), json!(components));
        }
        if include("nets") {
            obj.insert("nets".to_string(), json!(nets));
        }
        if include("review_pins") {
            obj.insert("review_pins".to_string(), json!(review_pins));
        }
    }

    summary
}
