use gpui_kit::base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
};
use gpui_kit::*;
use ropey::Rope;
use std::collections::HashMap;
use std::ops::Range;
use uuid::Uuid;

#[derive(Debug, Clone, Default)]
pub struct PinLineInfo {
    pub pin_line: usize,
    pub state_line: usize,
    pub unit_number: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorContext {
    Header,
    Block { id: Option<Uuid>, name: Option<String> },
    Component {
        id: Option<Uuid>,
        refdes: String,
        unit_number: Option<u32>,
        unit_suffix: Option<String>,
        pin_number: Option<String>,
    },
    Net { id: Option<Uuid>, name: Option<String> },
    ReviewPin { id: Option<Uuid>, title: Option<String> },
    ErcWaiver,
}

impl CursorContext {
    pub fn display_label(&self) -> String {
        match self {
            Self::Header => "Circuit Header".to_string(),
            Self::Block { name, .. } => {
                format!("Block: {}", name.as_deref().unwrap_or("?"))
            }
            Self::Component {
                refdes,
                unit_number,
                unit_suffix,
                pin_number,
                ..
            } => {
                let mut out = refdes.clone();
                if let Some(suf) = unit_suffix {
                    if !suf.is_empty() {
                        out.push_str(suf);
                    }
                } else if let Some(u) = unit_number {
                    if *u > 1 {
                        out.push_str(&format!(".U{u}"));
                    }
                }
                if let Some(pin) = pin_number {
                    out.push_str(&format!(".pin {pin}"));
                }
                out
            }
            Self::Net { name, .. } => format!("Net: {}", name.as_deref().unwrap_or("?")),
            Self::ReviewPin { title, .. } => {
                format!("Review Pin: {}", title.as_deref().unwrap_or("?"))
            }
            Self::ErcWaiver => "ERC Waivers".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopSection {
    Header,
    Blocks,
    Components,
    Nets,
    ErcWaivers,
    ReviewPins,
}

/// Fast single-pass line index over `<board>.circuit.yaml` for bidirectional jump,
/// cursor context tracking, and ERC diagnostic squiggle placement.
#[derive(Debug, Clone, Default)]
pub struct YamlLineIndex {
    pub block_lines: HashMap<Uuid, usize>,
    pub block_name_lines: HashMap<String, usize>,
    pub component_lines: HashMap<Uuid, usize>,
    pub refdes_lines: HashMap<String, usize>,
    pub unit_lines: HashMap<Uuid, usize>,
    pub refdes_unit_lines: HashMap<(String, u32), usize>,
    pub pin_lines: HashMap<(String, String), PinLineInfo>,
    pub net_lines: HashMap<Uuid, usize>,
    pub net_name_lines: HashMap<String, usize>,
    pub review_pin_lines: HashMap<Uuid, usize>,
    pub line_contexts: Vec<CursorContext>,
    pub line_lengths: Vec<usize>,
}

impl YamlLineIndex {
    pub fn build(text: &str) -> Self {
        let mut idx = Self::default();
        let mut section = TopSection::Header;

        let mut cur_block_id: Option<Uuid> = None;
        let mut cur_block_name: Option<String> = None;

        let mut cur_comp_id: Option<Uuid> = None;
        let mut cur_comp_refdes: Option<String> = None;
        let mut cur_comp_start_line: usize = 0;

        let mut cur_unit_id: Option<Uuid> = None;
        let mut cur_unit_number: Option<u32> = None;
        let mut cur_unit_suffix: Option<String> = None;
        let mut cur_unit_start_line: usize = 0;

        let mut cur_pin_number: Option<String> = None;
        let mut cur_pin_start_line: usize = 0;

        let mut cur_net_id: Option<Uuid> = None;
        let mut cur_net_name: Option<String> = None;

        let mut cur_rpin_id: Option<Uuid> = None;
        let mut cur_rpin_title: Option<String> = None;

        for (line_ix, raw_line) in text.lines().enumerate() {
            idx.line_lengths.push(raw_line.len());
            let indent = raw_line.len() - raw_line.trim_start().len();
            let trimmed = raw_line.trim();

            if indent == 0
                && !trimmed.is_empty()
                && !trimmed.starts_with('#')
                && !trimmed.starts_with("- ")
            {
                cur_block_id = None;
                cur_block_name = None;
                cur_comp_id = None;
                cur_comp_refdes = None;
                cur_unit_id = None;
                cur_unit_number = None;
                cur_unit_suffix = None;
                cur_pin_number = None;
                cur_net_id = None;
                cur_net_name = None;
                cur_rpin_id = None;
                cur_rpin_title = None;

                if trimmed.starts_with("blocks:") {
                    section = TopSection::Blocks;
                } else if trimmed.starts_with("components:") {
                    section = TopSection::Components;
                } else if trimmed.starts_with("nets:") {
                    section = TopSection::Nets;
                } else if trimmed.starts_with("erc_waivers:") {
                    section = TopSection::ErcWaivers;
                } else if trimmed.starts_with("review_pins:") {
                    section = TopSection::ReviewPins;
                } else {
                    section = TopSection::Header;
                }
            }

            if let Some((key, val)) = parse_yaml_kv(trimmed) {
                let clean_val = unquote_yaml(val);
                match section {
                    TopSection::Blocks => {
                        if indent == 0 && trimmed.starts_with("- ") {
                            cur_block_id = None;
                            cur_block_name = None;
                        }
                        if key == "id" {
                            if let Ok(u) = Uuid::parse_str(clean_val) {
                                cur_block_id = Some(u);
                                idx.block_lines.insert(u, line_ix);
                            }
                        } else if key == "name" {
                            cur_block_name = Some(clean_val.to_string());
                            idx.block_name_lines
                                .insert(clean_val.to_ascii_lowercase(), line_ix);
                            if let Some(u) = cur_block_id {
                                idx.block_lines.insert(u, line_ix);
                            }
                        }
                    }
                    TopSection::Components => {
                        // Top-level component entry starts at indent 0 (`- id: ...`)
                        if indent == 0 && trimmed.starts_with("- ") {
                            cur_comp_id = None;
                            cur_comp_refdes = None;
                            cur_comp_start_line = line_ix;
                            cur_unit_id = None;
                            cur_unit_number = None;
                            cur_unit_suffix = None;
                            cur_pin_number = None;
                        }
                        // Unit entry starts at indent 2 (`  - id: ...`)
                        if indent == 2 && trimmed.starts_with("- ") {
                            cur_unit_id = None;
                            cur_unit_number = None;
                            cur_unit_suffix = None;
                            cur_unit_start_line = line_ix;
                            cur_pin_number = None;
                        }
                        // Pin entry starts at indent 4 (`    - number: ...`)
                        if indent == 4 && trimmed.starts_with("- ") {
                            cur_pin_number = None;
                            cur_pin_start_line = line_ix;
                        }

                        if indent <= 2 && key == "id" && !trimmed.starts_with("  - ") && indent == 0 {
                            if let Ok(u) = Uuid::parse_str(clean_val) {
                                cur_comp_id = Some(u);
                                idx.component_lines.insert(u, line_ix);
                            }
                        } else if indent == 2 && key == "refdes" {
                            let refdes = clean_val.to_string();
                            idx.refdes_lines.insert(refdes.to_ascii_uppercase(), line_ix);
                            if let Some(u) = cur_comp_id {
                                idx.component_lines.insert(u, line_ix);
                            }
                            cur_comp_refdes = Some(refdes);
                        } else if indent == 2 && trimmed.starts_with("- ") && key == "id" {
                            if let Ok(u) = Uuid::parse_str(clean_val) {
                                cur_unit_id = Some(u);
                                idx.unit_lines.insert(u, line_ix);
                            }
                        } else if indent == 4 && key == "unit_number" {
                            if let Ok(num) = clean_val.parse::<u32>() {
                                cur_unit_number = Some(num);
                                if let Some(refdes) = &cur_comp_refdes {
                                    idx.refdes_unit_lines
                                        .insert((refdes.to_ascii_uppercase(), num), cur_unit_start_line);
                                }
                                if let Some(u) = cur_unit_id {
                                    idx.unit_lines.insert(u, line_ix);
                                }
                            }
                        } else if indent == 4 && key == "suffix" {
                            cur_unit_suffix = Some(clean_val.to_string());
                        } else if indent == 4 && trimmed.starts_with("- ") && key == "number" {
                            let pin_num = clean_val.to_string();
                            cur_pin_number = Some(pin_num.clone());
                            if let Some(refdes) = &cur_comp_refdes {
                                idx.pin_lines.insert(
                                    (refdes.to_ascii_uppercase(), pin_num),
                                    PinLineInfo {
                                        pin_line: cur_pin_start_line,
                                        state_line: cur_pin_start_line,
                                        unit_number: cur_unit_number.unwrap_or(1),
                                    },
                                );
                            }
                        } else if indent >= 6 && (key == "kind" || key == "net_id") {
                            if let (Some(refdes), Some(pin_num)) = (&cur_comp_refdes, &cur_pin_number)
                            {
                                if let Some(info) = idx
                                    .pin_lines
                                    .get_mut(&(refdes.to_ascii_uppercase(), pin_num.clone()))
                                {
                                    info.state_line = line_ix;
                                }
                            }
                        }
                    }
                    TopSection::Nets => {
                        if indent == 0 && trimmed.starts_with("- ") {
                            cur_net_id = None;
                            cur_net_name = None;
                        }
                        if key == "id" {
                            if let Ok(u) = Uuid::parse_str(clean_val) {
                                cur_net_id = Some(u);
                                idx.net_lines.insert(u, line_ix);
                            }
                        } else if key == "name" {
                            cur_net_name = Some(clean_val.to_string());
                            idx.net_name_lines
                                .insert(clean_val.to_ascii_uppercase(), line_ix);
                            if let Some(u) = cur_net_id {
                                idx.net_lines.insert(u, line_ix);
                            }
                        }
                    }
                    TopSection::ReviewPins => {
                        if indent == 0 && trimmed.starts_with("- ") {
                            cur_rpin_id = None;
                            cur_rpin_title = None;
                        }
                        if indent <= 2 && key == "id" {
                            if let Ok(u) = Uuid::parse_str(clean_val) {
                                cur_rpin_id = Some(u);
                                idx.review_pin_lines.insert(u, line_ix);
                            }
                        } else if indent <= 2 && key == "title" {
                            cur_rpin_title = Some(clean_val.to_string());
                            if let Some(u) = cur_rpin_id {
                                idx.review_pin_lines.insert(u, line_ix);
                            }
                        }
                    }
                    TopSection::Header | TopSection::ErcWaivers => {}
                }
            }

            let _ = cur_comp_start_line;
            let ctx = match section {
                TopSection::Header => CursorContext::Header,
                TopSection::Blocks => CursorContext::Block {
                    id: cur_block_id,
                    name: cur_block_name.clone(),
                },
                TopSection::Components => {
                    if let Some(refdes) = &cur_comp_refdes {
                        CursorContext::Component {
                            id: cur_comp_id,
                            refdes: refdes.clone(),
                            unit_number: cur_unit_number,
                            unit_suffix: cur_unit_suffix.clone(),
                            pin_number: cur_pin_number.clone(),
                        }
                    } else {
                        CursorContext::Header
                    }
                }
                TopSection::Nets => CursorContext::Net {
                    id: cur_net_id,
                    name: cur_net_name.clone(),
                },
                TopSection::ReviewPins => CursorContext::ReviewPin {
                    id: cur_rpin_id,
                    title: cur_rpin_title.clone(),
                },
                TopSection::ErcWaivers => CursorContext::ErcWaiver,
            };
            idx.line_contexts.push(ctx);
        }

        idx
    }

    pub fn context_for_line(&self, line: usize) -> CursorContext {
        self.line_contexts
            .get(line)
            .cloned()
            .unwrap_or(CursorContext::Header)
    }

    pub fn line_len(&self, line: usize) -> usize {
        self.line_lengths.get(line).copied().unwrap_or(0)
    }
}

/// Parse a YAML line into `(key, value_str)` if it has `key: value` or `- key: value`.
pub fn parse_yaml_kv(trimmed: &str) -> Option<(&str, &str)> {
    let body = trimmed.strip_prefix("- ").unwrap_or(trimmed);
    let colon = body.find(':')?;
    let key = body[..colon].trim();
    if key.is_empty() || key.contains(' ') {
        return None;
    }
    let val = body[colon + 1..].trim();
    Some((key, val))
}

pub fn unquote_yaml(val: &str) -> &str {
    let val = val.trim();
    if (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
        || (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
    {
        &val[1..val.len() - 1]
    } else {
        val
    }
}

pub fn looks_like_uuid(s: &str) -> bool {
    s.len() == 36 && Uuid::parse_str(s).is_ok()
}

/// Fast, zero-dependency YAML syntax highlighter implementing `gpui-kit`'s `InputHighlighter`.
pub struct YamlHighlighter {
    text: String,
}

impl YamlHighlighter {
    pub fn new() -> Self {
        Self {
            text: String::new(),
        }
    }
}

impl InputHighlighter for YamlHighlighter {
    fn language(&self) -> SharedString {
        "yaml".into()
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.text = text.to_string();
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        if self.text.is_empty() || range.start >= range.end || range.start >= self.text.len() {
            return Vec::new();
        }
        let end = range.end.min(self.text.len());
        let start = range.start;

        let style_key = resolver
            .style("property")
            .or_else(|| resolver.style("keyword"))
            .unwrap_or_default();
        let style_string = resolver.style("string").unwrap_or_default();
        let style_number = resolver.style("number").unwrap_or_default();
        let style_bool = resolver
            .style("boolean")
            .or_else(|| resolver.style("keyword"))
            .unwrap_or_default();
        let style_uuid = resolver
            .style("constant")
            .or_else(|| resolver.style("type"))
            .unwrap_or_default();
        let style_comment = resolver.style("comment").unwrap_or_default();
        let style_punct = resolver.style("punctuation").unwrap_or_default();
        let style_plain = HighlightStyle::default();

        let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut cursor = start;

        // Expand back to start of first line for clean tokenization, then clamp emitted runs to `start..end`.
        let line_scan_start = self.text[..start]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);

        let mut pos = line_scan_start;
        while pos < end {
            let line_end = self.text[pos..]
                .find('\n')
                .map(|rel| pos + rel + 1)
                .unwrap_or(self.text.len());
            let line_slice = &self.text[pos..line_end];
            let content_len = line_slice.trim_end_matches(['\r', '\n']).len();
            let content = &line_slice[..content_len];

            let mut push_clamped = |r: Range<usize>, style: HighlightStyle| {
                let s = r.start.max(start);
                let e = r.end.min(end);
                if s < e {
                    if s > cursor {
                        runs.push((cursor..s, style_plain));
                    }
                    runs.push((s..e, style));
                    cursor = e;
                }
            };

            let trimmed_start = content.len() - content.trim_start().len();
            let trimmed = &content[trimmed_start..];

            if trimmed.starts_with('#') {
                push_clamped(pos + trimmed_start..pos + content_len, style_comment);
            } else {
                let mut key_offset = trimmed_start;
                if trimmed.starts_with("- ") {
                    push_clamped(pos + trimmed_start..pos + trimmed_start + 1, style_punct);
                    key_offset = trimmed_start + 2;
                }
                let rest = &content[key_offset..];
                if let Some(colon_rel) = rest.find(':') {
                    let key_part = &rest[..colon_rel];
                    if !key_part.is_empty() && !key_part.contains(' ') {
                        push_clamped(
                            pos + key_offset..pos + key_offset + colon_rel,
                            style_key,
                        );
                        push_clamped(
                            pos + key_offset + colon_rel..pos + key_offset + colon_rel + 1,
                            style_punct,
                        );
                        let after_colon = key_offset + colon_rel + 1;
                        let val_raw = &content[after_colon..];
                        let val_ws = val_raw.len() - val_raw.trim_start().len();
                        let val_start = after_colon + val_ws;
                        let val_trimmed = content[val_start..].trim_end();
                        if !val_trimmed.is_empty() {
                            let val_style = if val_trimmed.starts_with('\'')
                                || val_trimmed.starts_with('"')
                            {
                                style_string
                            } else if val_trimmed == "true"
                                || val_trimmed == "false"
                                || val_trimmed == "null"
                            {
                                style_bool
                            } else if looks_like_uuid(val_trimmed) {
                                style_uuid
                            } else if val_trimmed.parse::<f64>().is_ok() {
                                style_number
                            } else if matches!(
                                val_trimmed,
                                "basic_smd"
                                    | "extended_smd"
                                    | "manual_tht"
                                    | "dnp"
                                    | "connected"
                                    | "floating"
                                    | "no_connect"
                                    | "open"
                                    | "resolved"
                                    | "human"
                                    | "agent"
                            ) {
                                style_bool
                            } else {
                                style_string
                            };
                            push_clamped(
                                pos + val_start..pos + val_start + val_trimmed.len(),
                                val_style,
                            );
                        }
                    }
                }
            }

            pos = line_end;
        }

        if cursor < end {
            runs.push((cursor..end, style_plain));
        }
        runs
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn indexes_benchmark_yaml_entities_to_nonzero_lines() {
        let yaml = include_str!("../../../fixtures/envelope-follower-u1/envelope_follower_u1.circuit.yaml");
        let idx = YamlLineIndex::build(yaml);
        assert_eq!(idx.block_lines.len(), 5, "all 5 blocks indexed");
        assert_eq!(idx.component_lines.len(), 35, "all 35 components indexed");
        assert_eq!(idx.unit_lines.len(), 39, "all 39 units indexed");
        assert_eq!(idx.net_lines.len(), 23, "all 23 nets indexed");
        assert_eq!(idx.review_pin_lines.len(), 2, "both review pins indexed");
        assert!(idx.block_lines.values().all(|&l| l > 0));
        assert!(idx.component_lines.values().all(|&l| l > 0));
        assert!(idx.unit_lines.values().all(|&l| l > 0));
        assert!(idx.net_lines.values().all(|&l| l > 0));
        assert!(idx.review_pin_lines.values().all(|&l| l > 0));
        assert!(idx.pin_lines.contains_key(&("TP4".to_string(), "1".to_string())));
    }
}
