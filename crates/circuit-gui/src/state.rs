use circuit_core::{Circuit, ErcDiagnostic, ReviewPin, ReviewPinTarget, ReviewPinTargetInput};
use gpui_kit::*;
use uuid::Uuid;

/// Active semantic selection synchronized across all workbench panes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Selection {
    #[default]
    None,
    Block(Uuid),
    Component(Uuid),
    Unit {
        component_id: Uuid,
        unit_id: Uuid,
    },
    Pin {
        component_id: Uuid,
        unit_id: Uuid,
        pin_number: String,
    },
    Net(Uuid),
    ReviewPin(Uuid),
}

/// Requested center/bottom panel focus triggered by cross-pane jumps (Command palette, ERC, Tree).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusTargetPanel {
    Canvas,
    Bom,
    Erc,
    ReviewPins,
}

/// Camera pan/center request consumed by the Hybrid Canvas panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanvasFocusRequest {
    FitAll,
    Selection(Selection),
}

/// Shared UI coordination entity observed by all workbench panels.
pub struct WorkbenchState {
    pub selection: Selection,
    pub block_filter: Option<Uuid>,
    pub net_filter: Option<Uuid>,
    pub pending_panel_focus: Option<FocusTargetPanel>,
    pub pending_canvas_focus: Option<CanvasFocusRequest>,
    pub status_message: Option<String>,
}

impl WorkbenchState {
    pub fn new() -> Self {
        Self {
            selection: Selection::None,
            block_filter: None,
            net_filter: None,
            pending_panel_focus: None,
            pending_canvas_focus: None,
            status_message: None,
        }
    }

    pub fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.selection = selection;
        cx.notify();
    }

    pub fn select_and_focus(
        &mut self,
        selection: Selection,
        panel: FocusTargetPanel,
        cx: &mut Context<Self>,
    ) {
        self.selection = selection.clone();
        self.pending_panel_focus = Some(panel);
        if panel == FocusTargetPanel::Canvas {
            self.pending_canvas_focus = Some(CanvasFocusRequest::Selection(selection));
        }
        cx.notify();
    }

    pub fn request_canvas_focus(&mut self, req: CanvasFocusRequest, cx: &mut Context<Self>) {
        self.pending_canvas_focus = Some(req);
        self.pending_panel_focus = Some(FocusTargetPanel::Canvas);
        cx.notify();
    }

    pub fn set_block_filter(&mut self, block_id: Option<Uuid>, cx: &mut Context<Self>) {
        self.block_filter = block_id;
        cx.notify();
    }

    pub fn set_net_filter(&mut self, net_id: Option<Uuid>, cx: &mut Context<Self>) {
        self.net_filter = net_id;
        cx.notify();
    }

    pub fn set_status(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.status_message = Some(msg.into());
        cx.notify();
    }

    /// Jump directly to the semantic target of an ERC Diagnostic.
    pub fn jump_to_diagnostic(
        &mut self,
        circuit: &Circuit,
        diag: &ErcDiagnostic,
        cx: &mut Context<Self>,
    ) {
        // Parse pin-specific keys like "FLOATING_PIN:TP4:1" or "DANGLING_NET_REF:U1:4"
        let parts: Vec<&str> = diag.key.split(':').collect();
        if parts.len() == 3 && matches!(parts[0], "FLOATING_PIN" | "DANGLING_NET_REF") {
            let refdes = parts[1];
            let pin_num = parts[2];
            if let Some(comp) = circuit.find_component(refdes) {
                for unit in &comp.units {
                    if unit.pins.iter().any(|p| p.number == pin_num) {
                        self.net_filter = None;
                        let sel = Selection::Pin {
                            component_id: comp.id,
                            unit_id: unit.id,
                            pin_number: pin_num.to_string(),
                        };
                        self.selection = sel.clone();
                        self.pending_panel_focus = Some(FocusTargetPanel::Canvas);
                        self.pending_canvas_focus = Some(CanvasFocusRequest::Selection(sel));
                        self.status_message = Some(format!(
                            "Jumped to {}.{} ({})",
                            unit_display_label(comp, unit),
                            pin_num,
                            diag.code
                        ));
                        cx.notify();
                        return;
                    }
                }
            }
        }

        if let Some(target_id) = diag.target_id {
            if let Some(net) = circuit.nets.iter().find(|n| n.id == target_id) {
                self.net_filter = Some(net.id);
                let sel = Selection::Net(net.id);
                self.selection = sel.clone();
                self.pending_panel_focus = Some(FocusTargetPanel::Canvas);
                self.pending_canvas_focus = Some(CanvasFocusRequest::Selection(sel));
                self.status_message = Some(format!("Jumped to Net {} ({})", net.name, diag.code));
                cx.notify();
                return;
            }
            if let Some(comp) = circuit.components.iter().find(|c| c.id == target_id) {
                let sel = Selection::Component(comp.id);
                self.selection = sel.clone();
                self.pending_panel_focus = Some(FocusTargetPanel::Canvas);
                self.pending_canvas_focus = Some(CanvasFocusRequest::Selection(sel));
                self.status_message =
                    Some(format!("Jumped to {} ({})", comp.refdes, diag.code));
                cx.notify();
                return;
            }
            for comp in &circuit.components {
                if let Some(unit) = comp.units.iter().find(|u| u.id == target_id) {
                    let sel = Selection::Unit {
                        component_id: comp.id,
                        unit_id: unit.id,
                    };
                    self.selection = sel.clone();
                    self.pending_panel_focus = Some(FocusTargetPanel::Canvas);
                    self.pending_canvas_focus = Some(CanvasFocusRequest::Selection(sel));
                    self.status_message = Some(format!(
                        "Jumped to {} ({})",
                        unit_display_label(comp, unit),
                        diag.code
                    ));
                    cx.notify();
                    return;
                }
            }
            if let Some(rpin) = circuit.review_pins.iter().find(|p| p.id == target_id) {
                let sel = Selection::ReviewPin(rpin.id);
                self.selection = sel.clone();
                self.pending_panel_focus = Some(FocusTargetPanel::Canvas);
                self.pending_canvas_focus = Some(CanvasFocusRequest::Selection(sel));
                self.status_message = Some(format!("Jumped to Review Pin '{}'", rpin.title));
                cx.notify();
                return;
            }
        }
    }

    /// Jump to the semantic target of a Review Pin (falling back to selecting the Review Pin itself if orphaned).
    pub fn jump_to_review_pin(
        &mut self,
        circuit: &Circuit,
        rpin: &ReviewPin,
        cx: &mut Context<Self>,
    ) {
        if circuit.is_review_pin_orphaned(rpin) {
            let sel = Selection::ReviewPin(rpin.id);
            self.selection = sel.clone();
            self.pending_panel_focus = Some(FocusTargetPanel::Canvas);
            self.pending_canvas_focus = Some(CanvasFocusRequest::Selection(sel));
            cx.notify();
            return;
        }
        let sel = match &rpin.target {
            ReviewPinTarget::Circuit => Selection::ReviewPin(rpin.id),
            ReviewPinTarget::Block { block_id } => Selection::Block(*block_id),
            ReviewPinTarget::Component { component_id } => Selection::Component(*component_id),
            ReviewPinTarget::Unit {
                component_id,
                unit_id,
            } => Selection::Unit {
                component_id: *component_id,
                unit_id: *unit_id,
            },
            ReviewPinTarget::Pin {
                component_id,
                unit_id,
                pin_number,
            } => Selection::Pin {
                component_id: *component_id,
                unit_id: *unit_id,
                pin_number: pin_number.clone(),
            },
            ReviewPinTarget::Net { net_id } => {
                self.net_filter = Some(*net_id);
                Selection::Net(*net_id)
            }
        };
        self.selection = sel.clone();
        self.pending_panel_focus = Some(FocusTargetPanel::Canvas);
        self.pending_canvas_focus = Some(CanvasFocusRequest::Selection(Selection::ReviewPin(
            rpin.id,
        )));
        cx.notify();
    }

    /// Convert current selection into a `ReviewPinTargetInput` for creating a new Review Pin.
    pub fn current_review_target_input(&self, circuit: &Circuit) -> (ReviewPinTargetInput, String) {
        match &self.selection {
            Selection::Block(id) => {
                if let Some(b) = circuit.blocks.iter().find(|b| b.id == *id) {
                    (
                        ReviewPinTargetInput::Block {
                            block: b.name.clone(),
                        },
                        format!("Block: {}", b.name),
                    )
                } else {
                    (ReviewPinTargetInput::Circuit, "Circuit".to_string())
                }
            }
            Selection::Component(id) => {
                if let Some(c) = circuit.components.iter().find(|c| c.id == *id) {
                    (
                        ReviewPinTargetInput::Component {
                            component: c.refdes.clone(),
                        },
                        format!("Component: {}", c.refdes),
                    )
                } else {
                    (ReviewPinTargetInput::Circuit, "Circuit".to_string())
                }
            }
            Selection::Unit {
                component_id,
                unit_id,
            } => {
                if let Some(c) = circuit.components.iter().find(|c| c.id == *component_id)
                    && let Some(u) = c.units.iter().find(|u| u.id == *unit_id)
                {
                    (
                        ReviewPinTargetInput::Unit {
                            component: c.refdes.clone(),
                            unit: u.unit_number,
                        },
                        format!("Unit: {}", unit_display_label(c, u)),
                    )
                } else {
                    (ReviewPinTargetInput::Circuit, "Circuit".to_string())
                }
            }
            Selection::Pin {
                component_id,
                unit_id,
                pin_number,
            } => {
                if let Some(c) = circuit.components.iter().find(|c| c.id == *component_id)
                    && let Some(u) = c.units.iter().find(|u| u.id == *unit_id)
                {
                    (
                        ReviewPinTargetInput::Pin {
                            component: c.refdes.clone(),
                            pin: pin_number.clone(),
                        },
                        format!("Pin: {}.{}", unit_display_label(c, u), pin_number),
                    )
                } else {
                    (ReviewPinTargetInput::Circuit, "Circuit".to_string())
                }
            }
            Selection::Net(id) => {
                if let Some(n) = circuit.nets.iter().find(|n| n.id == *id) {
                    (
                        ReviewPinTargetInput::Net {
                            net: n.name.clone(),
                        },
                        format!("Net: {}", n.name),
                    )
                } else {
                    (ReviewPinTargetInput::Circuit, "Circuit".to_string())
                }
            }
            Selection::ReviewPin(_) | Selection::None => {
                (ReviewPinTargetInput::Circuit, "Circuit".to_string())
            }
        }
    }
}

pub fn unit_display_label(comp: &circuit_core::Component, unit: &circuit_core::Unit) -> String {
    if comp.units.len() > 1 {
        format!("{}{}", comp.refdes, unit.suffix)
    } else {
        comp.refdes.clone()
    }
}

pub fn format_review_target(circuit: &Circuit, target: &ReviewPinTarget) -> String {
    match target {
        ReviewPinTarget::Circuit => "Circuit".to_string(),
        ReviewPinTarget::Block { block_id } => circuit
            .block_name(*block_id)
            .map(|n| format!("Block:{n}"))
            .unwrap_or_else(|| "Block:<deleted>".to_string()),
        ReviewPinTarget::Component { component_id } => circuit
            .components
            .iter()
            .find(|c| c.id == *component_id)
            .map(|c| c.refdes.clone())
            .unwrap_or_else(|| "Component:<deleted>".to_string()),
        ReviewPinTarget::Unit {
            component_id,
            unit_id,
        } => circuit
            .components
            .iter()
            .find(|c| c.id == *component_id)
            .and_then(|c| {
                c.units
                    .iter()
                    .find(|u| u.id == *unit_id)
                    .map(|u| unit_display_label(c, u))
            })
            .unwrap_or_else(|| "Unit:<deleted>".to_string()),
        ReviewPinTarget::Pin {
            component_id,
            unit_id,
            pin_number,
        } => circuit
            .components
            .iter()
            .find(|c| c.id == *component_id)
            .and_then(|c| {
                c.units
                    .iter()
                    .find(|u| u.id == *unit_id)
                    .map(|u| format!("{}.{}", unit_display_label(c, u), pin_number))
            })
            .unwrap_or_else(|| format!("Pin:<deleted>.{pin_number}")),
        ReviewPinTarget::Net { net_id } => circuit
            .net_name(*net_id)
            .map(|n| format!("Net:{n}"))
            .unwrap_or_else(|| "Net:<deleted>".to_string()),
    }
}
