#![allow(dead_code)]
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Minimal S-expression AST for KiCad 6–10 `.kicad_sym` files.
#[derive(Debug, Clone)]
enum SExpr {
    Atom(String),
    List(Vec<SExpr>),
}

impl SExpr {
    fn as_atom(&self) -> Option<&str> {
        match self {
            SExpr::Atom(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_list(&self) -> Option<&[SExpr]> {
        match self {
            SExpr::List(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    fn tag(&self) -> Option<&str> {
        self.as_list()?.first()?.as_atom()
    }

    fn as_f32(&self) -> Option<f32> {
        self.as_atom()?.parse::<f32>().ok()
    }
}

fn parse_sexpr_all(src: &str) -> Vec<SExpr> {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        skip_ws(bytes, &mut i);
        if i >= bytes.len() {
            break;
        }
        if let Some(node) = parse_one(bytes, &mut i) {
            out.push(node);
        }
    }
    out
}

fn skip_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && b[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn parse_one(b: &[u8], i: &mut usize) -> Option<SExpr> {
    skip_ws(b, i);
    if *i >= b.len() {
        return None;
    }
    match b[*i] {
        b'(' => {
            *i += 1;
            let mut items = Vec::new();
            loop {
                skip_ws(b, i);
                if *i >= b.len() {
                    break;
                }
                if b[*i] == b')' {
                    *i += 1;
                    break;
                }
                if let Some(child) = parse_one(b, i) {
                    items.push(child);
                } else {
                    break;
                }
            }
            Some(SExpr::List(items))
        }
        b')' => {
            *i += 1;
            None
        }
        b'"' => {
            *i += 1;
            let mut s = String::new();
            while *i < b.len() {
                let c = b[*i];
                *i += 1;
                if c == b'"' {
                    break;
                }
                if c == b'\\' && *i < b.len() {
                    let esc = b[*i];
                    *i += 1;
                    match esc {
                        b'n' => s.push('\n'),
                        b't' => s.push('\t'),
                        b'"' => s.push('"'),
                        b'\\' => s.push('\\'),
                        other => s.push(other as char),
                    }
                } else {
                    s.push(c as char);
                }
            }
            Some(SExpr::Atom(s))
        }
        _ => {
            let start = *i;
            while *i < b.len()
                && !b[*i].is_ascii_whitespace()
                && b[*i] != b'('
                && b[*i] != b')'
            {
                *i += 1;
            }
            Some(SExpr::Atom(
                String::from_utf8_lossy(&b[start..*i]).into_owned(),
            ))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillKind {
    None,
    Outline,
    Background,
}

#[derive(Debug, Clone)]
pub enum KiGraphic {
    Polyline {
        pts: Vec<(f32, f32)>,
        width: f32,
        fill: FillKind,
    },
    Rectangle {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        fill: FillKind,
    },
    Circle {
        cx: f32,
        cy: f32,
        radius: f32,
        width: f32,
        fill: FillKind,
    },
    Arc {
        start: (f32, f32),
        mid: (f32, f32),
        end: (f32, f32),
        width: f32,
        fill: FillKind,
    },
}

#[derive(Debug, Clone)]
pub struct KiPin {
    pub number: String,
    pub name: String,
    /// Connection tip in KiCad mm coordinates (+Y is up).
    pub x: f32,
    pub y: f32,
    /// Angle in degrees pointing from tip inward toward the symbol body (0=right, 90=up, 180=left, 270=down).
    pub angle_deg: f32,
    pub length: f32,
    pub hide: bool,
}

impl KiPin {
    /// Body-side endpoint of the pin lead in KiCad mm coordinates (+Y is up).
    pub fn body_end(&self) -> (f32, f32) {
        let rad = self.angle_deg.to_radians();
        (
            self.x + self.length * rad.cos(),
            self.y + self.length * rad.sin(),
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct KiUnitGraphics {
    pub graphics: Vec<KiGraphic>,
    pub pins: Vec<KiPin>,
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

impl KiUnitGraphics {
    fn compute_bounds(&mut self) {
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        let mut push = |x: f32, y: f32| {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        };
        for g in &self.graphics {
            match g {
                KiGraphic::Polyline { pts, .. } => {
                    for &(x, y) in pts {
                        push(x, y);
                    }
                }
                KiGraphic::Rectangle { x0, y0, x1, y1, .. } => {
                    push(*x0, *y0);
                    push(*x1, *y1);
                }
                KiGraphic::Circle { cx, cy, radius, .. } => {
                    push(cx - radius, cy - radius);
                    push(cx + radius, cy + radius);
                }
                KiGraphic::Arc {
                    start, mid, end, ..
                } => {
                    push(start.0, start.1);
                    push(mid.0, mid.1);
                    push(end.0, end.1);
                }
            }
        }
        for p in &self.pins {
            push(p.x, p.y);
            let (bx, by) = p.body_end();
            push(bx, by);
        }
        if min_x == f32::MAX {
            self.min_x = -2.54;
            self.max_x = 2.54;
            self.min_y = -2.54;
            self.max_y = 2.54;
        } else {
            self.min_x = min_x;
            self.min_y = min_y;
            self.max_x = max_x;
            self.max_y = max_y;
        }
    }
}

#[derive(Debug, Clone)]
pub struct KiSymbol {
    pub lib_id: String,
    pub hide_pin_numbers: bool,
    pub hide_pin_names: bool,
    /// Unit 0 = shared across all units; Unit 1..=N = unit-specific.
    pub units: HashMap<u32, KiUnitGraphics>,
}

impl KiSymbol {
    /// Return merged graphics & pins for a specific unit (unit 0 shared + unit N specific).
    pub fn merged_unit(&self, unit_number: u32) -> KiUnitGraphics {
        let mut merged = KiUnitGraphics::default();
        if let Some(shared) = self.units.get(&0) {
            merged.graphics.extend(shared.graphics.iter().cloned());
            merged.pins.extend(shared.pins.iter().cloned());
        }
        if let Some(specific) = self.units.get(&unit_number) {
            merged.graphics.extend(specific.graphics.iter().cloned());
            merged.pins.extend(specific.pins.iter().cloned());
        }
        merged.compute_bounds();
        merged
    }
}

/// Cache of parsed KiCad `.kicad_sym` symbols loaded from local KiCad installation.
#[derive(Debug, Default)]
pub struct KiSymbolLibrary {
    search_dirs: Vec<PathBuf>,
    loaded_libs: HashMap<String, HashMap<String, KiSymbol>>,
}

impl KiSymbolLibrary {
    pub fn with_default_kicad_dirs() -> Self {
        let mut dirs = Vec::new();
        if let Ok(env_dir) = std::env::var("KICAD_SYMBOL_DIR") {
            dirs.push(PathBuf::from(env_dir));
        }
        // Standard macOS KiCad 8/9/10 bundle path
        let mac_path = PathBuf::from(
            "/Applications/KiCad/KiCad.app/Contents/SharedSupport/symbols",
        );
        if mac_path.is_dir() {
            dirs.push(mac_path);
        }
        Self {
            search_dirs: dirs,
            loaded_libs: HashMap::new(),
        }
    }

    pub fn is_available(&self) -> bool {
        !self.search_dirs.is_empty()
    }

    /// Look up a KiCad symbol by `LibName:SymbolName` (e.g. `Amplifier_Operational:TL074`).
    pub fn get(&mut self, lib_id: &str) -> Option<&KiSymbol> {
        let (lib_name, sym_name) = lib_id.split_once(':')?;
        if !self.loaded_libs.contains_key(lib_name) {
            let parsed = self.load_library_file(lib_name);
            self.loaded_libs.insert(lib_name.to_string(), parsed);
        }
        self.loaded_libs.get(lib_name)?.get(sym_name)
    }

    fn load_library_file(&self, lib_name: &str) -> HashMap<String, KiSymbol> {
        let mut file_path = None;
        for dir in &self.search_dirs {
            let candidate = dir.join(format!("{lib_name}.kicad_sym"));
            if candidate.is_file() {
                file_path = Some(candidate);
                break;
            }
        }
        let Some(path) = file_path else {
            return HashMap::new();
        };
        parse_kicad_sym_file(lib_name, &path).unwrap_or_default()
    }
}

fn parse_kicad_sym_file(lib_name: &str, path: &Path) -> Option<HashMap<String, KiSymbol>> {
    let text = fs::read_to_string(path).ok()?;
    let exprs = parse_sexpr_all(&text);
    let root = exprs.first()?.as_list()?;
    if root.first()?.as_atom()? != "kicad_symbol_lib" {
        return None;
    }

    // Pass 1: parse all raw symbols and record any `(extends "Parent")` links.
    let mut raw_symbols: HashMap<String, KiSymbol> = HashMap::new();
    let mut extends_map: HashMap<String, String> = HashMap::new();

    for child in root.iter().skip(1) {
        if child.tag() != Some("symbol") {
            continue;
        }
        let Some(items) = child.as_list() else {
            continue;
        };
        let Some(sym_name) = items.get(1).and_then(SExpr::as_atom) else {
            continue;
        };

        let mut hide_pin_numbers = false;
        let mut hide_pin_names = false;
        let mut units: HashMap<u32, KiUnitGraphics> = HashMap::new();

        for sub in items.iter().skip(2) {
            match sub.tag() {
                Some("extends") => {
                    if let Some(parent) = sub.as_list().and_then(|l| l.get(1)).and_then(SExpr::as_atom) {
                        extends_map.insert(sym_name.to_string(), parent.to_string());
                    }
                }
                Some("pin_numbers") => {
                    if has_hide_yes(sub) {
                        hide_pin_numbers = true;
                    }
                }
                Some("pin_names") => {
                    if has_hide_yes(sub) {
                        hide_pin_names = true;
                    }
                }
                Some("symbol") => {
                    let Some(sub_items) = sub.as_list() else {
                        continue;
                    };
                    let Some(sub_name) = sub_items.get(1).and_then(SExpr::as_atom) else {
                        continue;
                    };
                    // KiCad sub-symbol suffix: `<Name>_<unit>_<style>` (e.g. `LM2902_1_1`, `R_0_1`).
                    // We render style 0 (shared) and style 1 (normal body); skip De Morgan style 2.
                    let (unit_num, style_num) = parse_subsymbol_suffix(sub_name);
                    if style_num > 1 {
                        continue;
                    }
                    let entry = units.entry(unit_num).or_default();
                    for elem in sub_items.iter().skip(2) {
                        match elem.tag() {
                            Some("polyline") => {
                                if let Some(g) = parse_polyline(elem) {
                                    entry.graphics.push(g);
                                }
                            }
                            Some("rectangle") => {
                                if let Some(g) = parse_rectangle(elem) {
                                    entry.graphics.push(g);
                                }
                            }
                            Some("circle") => {
                                if let Some(g) = parse_circle(elem) {
                                    entry.graphics.push(g);
                                }
                            }
                            Some("arc") => {
                                if let Some(g) = parse_arc(elem) {
                                    entry.graphics.push(g);
                                }
                            }
                            Some("pin") => {
                                if let Some(p) = parse_pin(elem) {
                                    entry.pins.push(p);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }

        raw_symbols.insert(
            sym_name.to_string(),
            KiSymbol {
                lib_id: format!("{lib_name}:{sym_name}"),
                hide_pin_numbers,
                hide_pin_names,
                units,
            },
        );
    }

    // Pass 2: resolve `(extends "Parent")` inheritance (1-hop or multi-hop).
    let names: Vec<String> = extends_map.keys().cloned().collect();
    for name in names {
        let mut cursor = name.clone();
        let mut chain = Vec::new();
        while let Some(parent) = extends_map.get(&cursor) {
            if chain.len() > 8 {
                break;
            }
            chain.push(parent.clone());
            cursor = parent.clone();
        }
        if let Some(root_parent_name) = chain.last()
            && let Some(parent_sym) = raw_symbols.get(root_parent_name).cloned()
            && let Some(child_sym) = raw_symbols.get_mut(&name)
        {
            if child_sym.units.is_empty() {
                child_sym.units = parent_sym.units;
            }
            child_sym.hide_pin_numbers |= parent_sym.hide_pin_numbers;
            child_sym.hide_pin_names |= parent_sym.hide_pin_names;
        }
    }

    Some(raw_symbols)
}

fn parse_subsymbol_suffix(sub_name: &str) -> (u32, u32) {
    let mut parts = sub_name.rsplit('_');
    let style = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(1);
    let unit = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    (unit, style)
}

fn has_hide_yes(node: &SExpr) -> bool {
    let Some(items) = node.as_list() else {
        return false;
    };
    for child in items.iter().skip(1) {
        if child.as_atom() == Some("hide") {
            return true;
        }
        if child.tag() == Some("hide") {
            let val = child.as_list().and_then(|l| l.get(1)).and_then(SExpr::as_atom);
            if val != Some("no") {
                return true;
            }
        }
    }
    false
}

fn parse_stroke_width(items: &[SExpr]) -> f32 {
    for child in items {
        if child.tag() == Some("stroke")
            && let Some(sl) = child.as_list()
        {
            for sc in sl.iter().skip(1) {
                if sc.tag() == Some("width")
                    && let Some(w) = sc.as_list().and_then(|l| l.get(1)).and_then(SExpr::as_f32)
                {
                    return if w <= 0.001 { 0.254 } else { w };
                }
            }
        }
    }
    0.254
}

fn parse_fill_kind(items: &[SExpr]) -> FillKind {
    for child in items {
        if child.tag() == Some("fill")
            && let Some(fl) = child.as_list()
        {
            for fc in fl.iter().skip(1) {
                if fc.tag() == Some("type")
                    && let Some(t) = fc.as_list().and_then(|l| l.get(1)).and_then(SExpr::as_atom)
                {
                    return match t {
                        "outline" => FillKind::Outline,
                        "background" => FillKind::Background,
                        _ => FillKind::None,
                    };
                }
            }
        }
    }
    FillKind::None
}

fn parse_xy_pair(node: &SExpr) -> Option<(f32, f32)> {
    let l = node.as_list()?;
    Some((l.get(1)?.as_f32()?, l.get(2)?.as_f32()?))
}

fn parse_polyline(node: &SExpr) -> Option<KiGraphic> {
    let items = node.as_list()?;
    let mut pts = Vec::new();
    for child in items.iter().skip(1) {
        if child.tag() == Some("pts")
            && let Some(pl) = child.as_list()
        {
            for p in pl.iter().skip(1) {
                if p.tag() == Some("xy")
                    && let Some(xy) = parse_xy_pair(p)
                {
                    pts.push(xy);
                }
            }
        }
    }
    if pts.len() < 2 {
        return None;
    }
    Some(KiGraphic::Polyline {
        pts,
        width: parse_stroke_width(items),
        fill: parse_fill_kind(items),
    })
}

fn parse_rectangle(node: &SExpr) -> Option<KiGraphic> {
    let items = node.as_list()?;
    let mut start = None;
    let mut end = None;
    for child in items.iter().skip(1) {
        match child.tag() {
            Some("start") => start = parse_xy_pair(child),
            Some("end") => end = parse_xy_pair(child),
            _ => {}
        }
    }
    let ((x0, y0), (x1, y1)) = (start?, end?);
    Some(KiGraphic::Rectangle {
        x0,
        y0,
        x1,
        y1,
        width: parse_stroke_width(items),
        fill: parse_fill_kind(items),
    })
}

fn parse_circle(node: &SExpr) -> Option<KiGraphic> {
    let items = node.as_list()?;
    let mut center = None;
    let mut radius = None;
    for child in items.iter().skip(1) {
        match child.tag() {
            Some("center") => center = parse_xy_pair(child),
            Some("radius") => {
                radius = child.as_list().and_then(|l| l.get(1)).and_then(SExpr::as_f32);
            }
            _ => {}
        }
    }
    let ((cx, cy), r) = (center?, radius?);
    Some(KiGraphic::Circle {
        cx,
        cy,
        radius: r,
        width: parse_stroke_width(items),
        fill: parse_fill_kind(items),
    })
}

fn parse_arc(node: &SExpr) -> Option<KiGraphic> {
    let items = node.as_list()?;
    let mut start = None;
    let mut mid = None;
    let mut end = None;
    for child in items.iter().skip(1) {
        match child.tag() {
            Some("start") => start = parse_xy_pair(child),
            Some("mid") => mid = parse_xy_pair(child),
            Some("end") => end = parse_xy_pair(child),
            _ => {}
        }
    }
    Some(KiGraphic::Arc {
        start: start?,
        mid: mid?,
        end: end?,
        width: parse_stroke_width(items),
        fill: parse_fill_kind(items),
    })
}

fn parse_pin(node: &SExpr) -> Option<KiPin> {
    let items = node.as_list()?;
    let mut x = 0.0;
    let mut y = 0.0;
    let mut angle_deg = 0.0;
    let mut length = 2.54;
    let mut name = String::new();
    let mut number = String::new();
    let mut hide = false;

    for child in items.iter().skip(1) {
        if child.as_atom() == Some("hide") {
            hide = true;
            continue;
        }
        match child.tag() {
            Some("at") => {
                if let Some(l) = child.as_list() {
                    x = l.get(1).and_then(SExpr::as_f32).unwrap_or(0.0);
                    y = l.get(2).and_then(SExpr::as_f32).unwrap_or(0.0);
                    angle_deg = l.get(3).and_then(SExpr::as_f32).unwrap_or(0.0);
                }
            }
            Some("length") => {
                if let Some(val) = child.as_list().and_then(|l| l.get(1)).and_then(SExpr::as_f32) {
                    length = val;
                }
            }
            Some("name") => {
                if let Some(n) = child.as_list().and_then(|l| l.get(1)).and_then(SExpr::as_atom) {
                    name = n.to_string();
                }
            }
            Some("number") => {
                if let Some(n) = child.as_list().and_then(|l| l.get(1)).and_then(SExpr::as_atom) {
                    number = n.to_string();
                }
            }
            Some("hide") => {
                let val = child.as_list().and_then(|l| l.get(1)).and_then(SExpr::as_atom);
                if val != Some("no") {
                    hide = true;
                }
            }
            _ => {}
        }
    }

    if number.is_empty() {
        return None;
    }

    Some(KiPin {
        number,
        name,
        x,
        y,
        angle_deg,
        length,
        hide,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_benchmark_kicad_10_symbols() {
        let mut lib = KiSymbolLibrary::with_default_kicad_dirs();
        if !lib.is_available() {
            return;
        }
        let ids = [
            ("Amplifier_Operational:TL074", 1, true),
            ("Amplifier_Operational:TL074", 5, false),
            ("Device:R", 1, true),
            ("Device:C", 1, true),
            ("Device:C_Polarized", 1, true),
            ("Device:D_Schottky", 1, true),
            ("Device:R_Potentiometer", 1, true),
            ("Diode:BAT54S", 1, true),
            ("Connector_Audio:AudioJack2_SwitchT", 1, true),
            ("Connector_Generic:Conn_02x05_Odd_Even", 1, true),
            ("Connector:TestPoint", 1, true),
            ("power:GND", 1, true),
            ("power:+12V", 1, true),
            ("power:-12V", 1, true),
        ];
        for (id, unit, expect_gfx) in ids {
            let sym = lib
                .get(id)
                .unwrap_or_else(|| panic!("failed to load KiCad symbol {id}"))
                .clone();
            let u = sym.merged_unit(unit);
            assert!(!u.pins.is_empty(), "{id} unit {unit} had no pins");
            if expect_gfx {
                assert!(!u.graphics.is_empty(), "{id} unit {unit} had no graphics");
            }
        }
    }
}
