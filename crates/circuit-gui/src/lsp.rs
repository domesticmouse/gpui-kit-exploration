use crate::ipc_server::CircuitDocument;
use crate::yaml_index::{CursorContext, YamlLineIndex, parse_yaml_kv, unquote_yaml};
use anyhow::Result;
use circuit_core::{Circuit, ErcDiagnostic, ErcSeverity, PinState};
use gpui_kit::base::input::{
    CompletionProvider, Diagnostic, DiagnosticSeverity, HoverProvider, InlayHintProvider, RopeExt,
};
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    Documentation, Hover, HoverContents, InlayHint, InlayHintKind, InlayHintLabel, MarkupContent,
    MarkupKind, Position, Range as LspRange, TextEdit,
};
use ropey::Rope;
use std::ops::Range;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct YamlParseError {
    pub line: usize,
    pub col: usize,
    pub message: String,
}

/// Unified in-process Rust LSP provider wired directly into `gpui-kit`'s `EditorState`.
#[derive(Clone)]
pub struct CircuitLspProvider {
    pub doc: Entity<CircuitDocument>,
}

impl CircuitLspProvider {
    pub fn new(doc: Entity<CircuitDocument>) -> Self {
        Self { doc }
    }
}

fn unit_display(refdes: &str, unit_count: usize, suffix: &str) -> String {
    if unit_count > 1 && !suffix.is_empty() {
        format!("{refdes}{suffix}")
    } else {
        refdes.to_string()
    }
}

fn net_connected_pins(circuit: &Circuit, net_id: Uuid) -> Vec<String> {
    let mut pins = Vec::new();
    for comp in &circuit.components {
        let ucount = comp.units.len();
        for unit in &comp.units {
            let ulabel = unit_display(&comp.refdes, ucount, &unit.suffix);
            for pin in &unit.pins {
                if matches!(pin.state, PinState::Connected { net_id: nid } if nid == net_id) {
                    pins.push(format!("`{ulabel}.{}` ({}, {:?})", pin.number, pin.name, pin.electrical_type));
                }
            }
        }
    }
    pins
}

fn format_net_markdown(circuit: &Circuit, net_id: Uuid) -> Option<String> {
    let net = circuit.nets.iter().find(|n| n.id == net_id)?;
    let pins = net_connected_pins(circuit, net_id);
    let mut md = format!("### Net `{}`\n", net.name);
    let mut flags = Vec::new();
    if net.is_power_rail {
        flags.push("Power Rail");
    }
    if net.externally_driven {
        flags.push("Externally Driven");
    }
    if let Some(cls) = &net.net_class {
        flags.push(cls.as_str());
    }
    if !flags.is_empty() {
        md.push_str(&format!("*{}*\n\n", flags.join(" • ")));
    }
    md.push_str(&format!("**Connected pins ({}):**\n", pins.len()));
    if pins.is_empty() {
        md.push_str("- *(none)*\n");
    } else {
        for p in pins.iter().take(12) {
            md.push_str(&format!("- {p}\n"));
        }
        if pins.len() > 12 {
            md.push_str(&format!("- *...and {} more*\n", pins.len() - 12));
        }
    }
    md.push_str(&format!("\n`id: {}`", net.id));
    Some(md)
}

fn format_block_markdown(circuit: &Circuit, block_id: Uuid) -> Option<String> {
    let block = circuit.blocks.iter().find(|b| b.id == block_id)?;
    let mut md = format!("### Block `{}`\n", block.name);
    if let Some(desc) = &block.description {
        md.push_str(&format!("{desc}\n\n"));
    }
    let mut units = Vec::new();
    for comp in &circuit.components {
        let ucount = comp.units.len();
        for unit in &comp.units {
            if unit.block_id == Some(block_id) {
                units.push(format!(
                    "`{}` ({})",
                    unit_display(&comp.refdes, ucount, &unit.suffix),
                    comp.value
                ));
            }
        }
    }
    md.push_str(&format!("**Units ({}):** {}\n", units.len(), units.join(", ")));
    Some(md)
}

fn format_component_markdown(circuit: &Circuit, refdes: &str) -> Option<String> {
    let comp = circuit.find_component(refdes)?;
    let mut md = format!("### Component `{}` — `{}`\n", comp.refdes, comp.value);
    md.push_str(&format!(
        "- **Symbol:** `{}`\n- **Footprint:** `{}`\n- **Bucket:** `{}`\n",
        comp.symbol_id,
        comp.footprint,
        comp.assembly_bucket.label()
    ));
    if let Some(lcsc) = &comp.lcsc {
        md.push_str(&format!("- **LCSC:** `{lcsc}`\n"));
    }
    if let Some(mpn) = &comp.mpn {
        md.push_str(&format!("- **MPN:** `{mpn}`\n"));
    }
    if let Some(notes) = &comp.notes {
        md.push_str(&format!("\n*{notes}*\n"));
    }
    md.push_str(&format!("\n**Units ({}):**\n", comp.units.len()));
    let ucount = comp.units.len();
    for unit in &comp.units {
        let blk = unit
            .block_id
            .and_then(|id| circuit.block_name(id))
            .unwrap_or("unassigned");
        let pin_summary: Vec<String> = unit
            .pins
            .iter()
            .map(|p| {
                let target = match p.state {
                    PinState::Connected { net_id } => {
                        circuit.net_name(net_id).unwrap_or("?").to_string()
                    }
                    PinState::Floating => "FLOATING".to_string(),
                    PinState::NoConnect => "NC".to_string(),
                };
                format!("{}:{}→{}", p.number, p.name, target)
            })
            .collect();
        md.push_str(&format!(
            "- `{}` ({blk}): {}\n",
            unit_display(&comp.refdes, ucount, &unit.suffix),
            pin_summary.join(", ")
        ));
    }
    Some(md)
}

fn format_pin_markdown(circuit: &Circuit, refdes: &str, pin_number: &str) -> Option<String> {
    let comp = circuit.find_component(refdes)?;
    let ucount = comp.units.len();
    for unit in &comp.units {
        if let Some(pin) = unit.pins.iter().find(|p| p.number == pin_number) {
            let ulabel = unit_display(&comp.refdes, ucount, &unit.suffix);
            let blk = unit
                .block_id
                .and_then(|id| circuit.block_name(id))
                .unwrap_or("unassigned");
            let mut md = format!(
                "### Pin `{ulabel}.{}` (`{}`)\n",
                pin.number, pin.name
            );
            md.push_str(&format!(
                "- **Component:** `{}` ({})\n- **Block:** `{blk}`\n- **Electrical Type:** `{:?}`\n",
                comp.refdes, comp.value, pin.electrical_type
            ));
            match pin.state {
                PinState::Connected { net_id } => {
                    let nname = circuit.net_name(net_id).unwrap_or("?");
                    md.push_str(&format!("- **Connected Net:** `{nname}`\n\n"));
                    let peers: Vec<String> = net_connected_pins(circuit, net_id)
                        .into_iter()
                        .filter(|p| !p.starts_with(&format!("`{ulabel}.{}`", pin.number)))
                        .collect();
                    md.push_str(&format!("**Peer pins on `{nname}` ({}):**\n", peers.len()));
                    for peer in peers.iter().take(10) {
                        md.push_str(&format!("- {peer}\n"));
                    }
                }
                PinState::Floating => {
                    md.push_str("- **State:** `Floating` *(unconnected — triggers ERC)*\n");
                }
                PinState::NoConnect => {
                    md.push_str("- **State:** `NoConnect` *(explicitly NC)*\n");
                }
            }
            return Some(md);
        }
    }
    None
}

impl CompletionProvider for CircuitLspProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let circuit = self.doc.read(cx).session.circuit.clone();
        let pos = text.offset_to_position(offset);
        let line_ix = pos.line as usize;
        let full_text = text.to_string();
        let Some(raw_line) = full_text.lines().nth(line_ix) else {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        };

        let trimmed = raw_line.trim();
        let Some((key, _val)) = parse_yaml_kv(trimmed) else {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        };

        // Find the byte column right after `:` + optional single space on this line.
        let Some(colon_col) = raw_line.find(':') else {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        };
        let value_start_col = if raw_line.as_bytes().get(colon_col + 1) == Some(&b' ') {
            colon_col + 2
        } else {
            colon_col + 1
        };
        let replace_range = LspRange {
            start: Position::new(pos.line, value_start_col as u32),
            end: Position::new(pos.line, raw_line.len() as u32),
        };
        let prefix = if raw_line.as_bytes().get(colon_col + 1) == Some(&b' ') {
            ""
        } else {
            " "
        };

        let mut items: Vec<CompletionItem> = Vec::new();
        match key {
            "net_id" => {
                for net in &circuit.nets {
                    let pins = net_connected_pins(&circuit, net.id);
                    let rail = if net.is_power_rail { " [RAIL]" } else { "" };
                    let new_text = format!("{prefix}{}", net.id);
                    items.push(CompletionItem {
                        label: format!("{}{rail}", net.name),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(format!("{} pins • {}", pins.len(), net.id)),
                        filter_text: Some(format!("{} {}", net.name, net.id)),
                        documentation: Some(Documentation::MarkupContent(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: format_net_markdown(&circuit, net.id).unwrap_or_default(),
                        })),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: replace_range,
                            new_text,
                        })),
                        ..Default::default()
                    });
                }
            }
            "block_id" => {
                for blk in &circuit.blocks {
                    let new_text = format!("{prefix}{}", blk.id);
                    items.push(CompletionItem {
                        label: blk.name.clone(),
                        kind: Some(CompletionItemKind::MODULE),
                        detail: blk.description.clone(),
                        filter_text: Some(format!("{} {}", blk.name, blk.id)),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: replace_range,
                            new_text,
                        })),
                        ..Default::default()
                    });
                }
            }
            "assembly_bucket" => {
                for (val, desc) in [
                    ("basic_smd", "JLCPCB Basic SMD library (no extended fee)"),
                    ("extended_smd", "JLCPCB Extended SMD library"),
                    ("manual_tht", "Through-hole / hand-soldered after PCBA"),
                    ("dnp", "Do Not Populate (excluded from BOM & PCBA)"),
                ] {
                    items.push(CompletionItem {
                        label: val.to_string(),
                        kind: Some(CompletionItemKind::ENUM_MEMBER),
                        detail: Some(desc.to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: replace_range,
                            new_text: format!("{prefix}{val}"),
                        })),
                        ..Default::default()
                    });
                }
            }
            "kind" => {
                let indent = raw_line.len() - raw_line.trim_start().len();
                if indent >= 6 {
                    for (val, desc) in [
                        ("connected", "Connected to a named Net (requires net_id)"),
                        ("floating", "Unconnected pin (triggers ERC warning/error)"),
                        ("no_connect", "Explicit No-Connect marker (silences ERC)"),
                    ] {
                        items.push(CompletionItem {
                            label: val.to_string(),
                            kind: Some(CompletionItemKind::ENUM_MEMBER),
                            detail: Some(desc.to_string()),
                            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                                range: replace_range,
                                new_text: format!("{prefix}{val}"),
                            })),
                            ..Default::default()
                        });
                    }
                }
            }
            "status" => {
                for (val, desc) in [
                    ("open", "Review pin is still open"),
                    ("resolved", "Review pin has been resolved"),
                ] {
                    items.push(CompletionItem {
                        label: val.to_string(),
                        kind: Some(CompletionItemKind::ENUM_MEMBER),
                        detail: Some(desc.to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: replace_range,
                            new_text: format!("{prefix}{val}"),
                        })),
                        ..Default::default()
                    });
                }
            }
            "owner" => {
                for (val, desc) in [
                    ("human", "Human-owned review pin"),
                    ("agent", "Agent (AGY)-owned review pin"),
                ] {
                    items.push(CompletionItem {
                        label: val.to_string(),
                        kind: Some(CompletionItemKind::ENUM_MEMBER),
                        detail: Some(desc.to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: replace_range,
                            new_text: format!("{prefix}{val}"),
                        })),
                        ..Default::default()
                    });
                }
            }
            _ => {}
        }

        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        matches!(new_text, ":" | " " | "_" | "-" | "+")
            || new_text
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric())
    }
}

impl HoverProvider for CircuitLspProvider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<Hover>>> {
        let circuit = self.doc.read(cx).session.circuit.clone();
        let full_text = text.to_string();
        let pos = text.offset_to_position(offset);
        let line_ix = pos.line as usize;

        let Some(raw_line) = full_text.lines().nth(line_ix) else {
            return Task::ready(Ok(None));
        };
        let trimmed = raw_line.trim();
        let index = YamlLineIndex::build(&full_text);
        let ctx = index.context_for_line(line_ix);

        let mut markdown: Option<String> = None;

        if let Some((key, val)) = parse_yaml_kv(trimmed) {
            let clean = unquote_yaml(val);
            match key {
                "net_id" => {
                    if let Ok(uuid) = Uuid::parse_str(clean) {
                        markdown = format_net_markdown(&circuit, uuid);
                    }
                }
                "block_id" => {
                    if let Ok(uuid) = Uuid::parse_str(clean) {
                        markdown = format_block_markdown(&circuit, uuid);
                    }
                }
                "component_id" => {
                    if let Ok(uuid) = Uuid::parse_str(clean) {
                        if let Some(c) = circuit.components.iter().find(|c| c.id == uuid) {
                            markdown = format_component_markdown(&circuit, &c.refdes);
                        }
                    }
                }
                "refdes" => {
                    markdown = format_component_markdown(&circuit, clean);
                }
                "name" => match &ctx {
                    CursorContext::Net { id: Some(nid), .. } => {
                        markdown = format_net_markdown(&circuit, *nid);
                    }
                    CursorContext::Block { id: Some(bid), .. } => {
                        markdown = format_block_markdown(&circuit, *bid);
                    }
                    CursorContext::Component {
                        refdes,
                        pin_number: Some(pnum),
                        ..
                    } => {
                        markdown = format_pin_markdown(&circuit, refdes, pnum);
                    }
                    _ => {
                        if let Some(net) = circuit.find_net(clean) {
                            markdown = format_net_markdown(&circuit, net.id);
                        }
                    }
                },
                "number" | "electrical_type" | "kind" => {
                    if let CursorContext::Component {
                        refdes,
                        pin_number: Some(pnum),
                        ..
                    } = &ctx
                    {
                        markdown = format_pin_markdown(&circuit, refdes, pnum);
                    }
                }
                "value" | "symbol_id" | "footprint" | "assembly_bucket" | "lcsc" | "mpn" => {
                    if let CursorContext::Component { refdes, .. } = &ctx {
                        markdown = format_component_markdown(&circuit, refdes);
                    }
                }
                _ => {}
            }
        }

        // Fallback to enclosing context if hovered on another line inside a pin/component/net.
        if markdown.is_none() {
            markdown = match ctx {
                CursorContext::Component {
                    refdes,
                    pin_number: Some(pnum),
                    ..
                } => format_pin_markdown(&circuit, &refdes, &pnum),
                CursorContext::Component { refdes, .. } => {
                    format_component_markdown(&circuit, &refdes)
                }
                CursorContext::Net { id: Some(nid), .. } => format_net_markdown(&circuit, nid),
                CursorContext::Block { id: Some(bid), .. } => format_block_markdown(&circuit, bid),
                _ => None,
            };
        }

        let hover = markdown.map(|value| {
            let line_start = raw_line.len() - raw_line.trim_start().len();
            Hover {
                contents: HoverContents::Markup(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value,
                }),
                range: Some(LspRange {
                    start: Position::new(pos.line, line_start as u32),
                    end: Position::new(pos.line, raw_line.len() as u32),
                }),
            }
        });

        Task::ready(Ok(hover))
    }
}

impl InlayHintProvider for CircuitLspProvider {
    fn inlay_hints(
        &self,
        text: &Rope,
        range: Range<usize>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<InlayHint>>> {
        let circuit = self.doc.read(cx).session.circuit.clone();
        let start_pos = text.offset_to_position(range.start.min(text.len()));
        let end_pos = text.offset_to_position(range.end.min(text.len()));
        let full_text = text.to_string();

        let mut hints = Vec::new();
        for (line_ix, raw_line) in full_text
            .lines()
            .enumerate()
            .skip(start_pos.line as usize)
            .take((end_pos.line.saturating_sub(start_pos.line) + 1) as usize)
        {
            let trimmed = raw_line.trim();
            let Some((key, val)) = parse_yaml_kv(trimmed) else {
                continue;
            };
            let clean = unquote_yaml(val);
            let Ok(uuid) = Uuid::parse_str(clean) else {
                continue;
            };

            let label = match key {
                "net_id" => Some(match circuit.net_name(uuid) {
                    Some(name) => format!("→ {name}"),
                    None => "→ [unknown net]".to_string(),
                }),
                "block_id" => Some(match circuit.block_name(uuid) {
                    Some(name) => format!("→ {name}"),
                    None => "→ [unknown block]".to_string(),
                }),
                "component_id" => circuit
                    .components
                    .iter()
                    .find(|c| c.id == uuid)
                    .map(|c| format!("→ {} ({})", c.refdes, c.value)),
                "unit_id" => circuit.components.iter().find_map(|c| {
                    let ucount = c.units.len();
                    c.units
                        .iter()
                        .find(|u| u.id == uuid)
                        .map(|u| format!("→ {}", unit_display(&c.refdes, ucount, &u.suffix)))
                }),
                _ => None,
            };

            if let Some(label_text) = label {
                hints.push(InlayHint {
                    position: Position::new(line_ix as u32, raw_line.len() as u32),
                    label: InlayHintLabel::String(label_text),
                    kind: Some(InlayHintKind::TYPE),
                    text_edits: None,
                    tooltip: None,
                    padding_left: Some(true),
                    padding_right: Some(false),
                    data: None,
                });
            }
        }

        Task::ready(Ok(hints))
    }
}

/// Resolve the best 0-based YAML line for an `ErcDiagnostic`.
pub fn diagnostic_line(
    diag: &ErcDiagnostic,
    index: &YamlLineIndex,
    circuit: &Circuit,
) -> usize {
    let parts: Vec<&str> = diag.key.split(':').collect();
    if parts.len() >= 3 && matches!(parts[0], "FLOATING_PIN" | "POWER_PIN_ON_SIGNAL_NET") {
        let refdes = parts[1].to_ascii_uppercase();
        let pin = parts[2].to_string();
        if let Some(info) = index.pin_lines.get(&(refdes.clone(), pin)) {
            return info.state_line;
        }
        if let Some(&line) = index.refdes_lines.get(&refdes) {
            return line;
        }
    }
    if parts.len() >= 2 {
        let key_target = parts[1];
        if let Some(&line) = index.net_name_lines.get(&key_target.to_ascii_uppercase()) {
            return line;
        }
        if let Some(&line) = index.refdes_lines.get(&key_target.to_ascii_uppercase()) {
            return line;
        }
    }
    if let Some(tid) = diag.target_id {
        if let Some(&line) = index.net_lines.get(&tid) {
            return line;
        }
        if let Some(&line) = index.component_lines.get(&tid) {
            return line;
        }
        if let Some(&line) = index.unit_lines.get(&tid) {
            return line;
        }
        if let Some(&line) = index.review_pin_lines.get(&tid) {
            return line;
        }
        if let Some(&line) = index.block_lines.get(&tid) {
            return line;
        }
        if let Some(net) = circuit.nets.iter().find(|n| n.id == tid) {
            if let Some(&line) = index.net_name_lines.get(&net.name.to_ascii_uppercase()) {
                return line;
            }
        }
    }
    0
}

/// Convert live YAML syntax errors and non-waived ERC diagnostics into `gpui-kit` `Diagnostic` squiggles.
pub fn build_editor_diagnostics(
    text: &str,
    index: &YamlLineIndex,
    circuit: &Circuit,
    erc: &[ErcDiagnostic],
    parse_error: Option<&YamlParseError>,
) -> Vec<Diagnostic> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();

    if let Some(err) = parse_error {
        let line_ix = err.line.min(lines.len().saturating_sub(1));
        let line_len = lines.get(line_ix).map(|l| l.len()).unwrap_or(0);
        let start_col = err.col.min(line_len);
        let end_col = (start_col + 8).min(line_len).max(start_col);
        out.push(
            Diagnostic::new(
                Position::new(line_ix as u32, start_col as u32)
                    ..Position::new(line_ix as u32, end_col as u32),
                format!("YAML syntax error: {}", err.message),
            )
            .with_severity(DiagnosticSeverity::Error)
            .with_code("YAML_SYNTAX")
            .with_source("yaml"),
        );
    }

    for diag in erc.iter().filter(|d| !d.waived) {
        let line_ix = diagnostic_line(diag, index, circuit).min(lines.len().saturating_sub(1));
        let raw = lines.get(line_ix).copied().unwrap_or("");
        let start_col = raw.len() - raw.trim_start().len();
        let end_col = raw.len().max(start_col);
        let sev = match diag.severity {
            ErcSeverity::Error => DiagnosticSeverity::Error,
            ErcSeverity::Warning => DiagnosticSeverity::Warning,
            ErcSeverity::Info => DiagnosticSeverity::Info,
        };
        out.push(
            Diagnostic::new(
                Position::new(line_ix as u32, start_col as u32)
                    ..Position::new(line_ix as u32, end_col as u32),
                format!("[{}] {}", diag.code, diag.message),
            )
            .with_severity(sev)
            .with_code(diag.code.clone())
            .with_source("erc"),
        );
    }

    // SumTree / DiagnosticSet expects diagnostics in ascending document order.
    out.sort_by_key(|d| (d.range.start.line, d.range.start.character));
    out
}
