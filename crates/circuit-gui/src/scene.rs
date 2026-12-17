use crate::kicad_sym::{KiSymbolLibrary, KiUnitGraphics};
use crate::schematic_router::{ObstacleRect, RoutePin, RoutedNet, route_signal_nets};
use circuit_core::{
    AssemblyBucket, Circuit, ErcDiagnostic, ErcSeverity, PinState, ReviewOwner, ReviewPinTarget,
    ReviewStatus, SheetLayout,
};
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use uuid::Uuid;

pub const LAYOUT_SPREAD: f32 = 1.45;
pub const KICAD_MM_TO_WORLD: f32 = 3.2;

#[derive(Debug, Clone, Copy)]
pub struct Camera {
    pub pan_x: f32,
    pub pan_y: f32,
    pub zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            pan_x: 0.0,
            pan_y: 0.0,
            zoom: 0.85,
        }
    }
}

impl Camera {
    pub fn world_to_screen(&self, bounds: Bounds<Pixels>, wx: f32, wy: f32) -> Point<Pixels> {
        point(
            bounds.origin.x + px((wx - self.pan_x) * self.zoom),
            bounds.origin.y + px((wy - self.pan_y) * self.zoom),
        )
    }

    pub fn screen_to_world(&self, bounds: Bounds<Pixels>, pos: Point<Pixels>) -> (f32, f32) {
        let lx: f32 = (pos.x - bounds.origin.x).into();
        let ly: f32 = (pos.y - bounds.origin.y).into();
        (lx / self.zoom + self.pan_x, ly / self.zoom + self.pan_y)
    }

    pub fn center_on(&mut self, bounds: Bounds<Pixels>, wx: f32, wy: f32, min_zoom: Option<f32>) {
        if let Some(mz) = min_zoom {
            if self.zoom < mz {
                self.zoom = mz;
            }
        }
        let vw: f32 = bounds.size.width.into();
        let vh: f32 = bounds.size.height.into();
        if vw > 1.0 && vh > 1.0 {
            self.pan_x = wx - (vw * 0.5) / self.zoom;
            self.pan_y = wy - (vh * 0.5) / self.zoom;
        }
    }

    pub fn fit_world(&mut self, bounds: Bounds<Pixels>, world_bounds: (f32, f32, f32, f32)) {
        let vw: f32 = bounds.size.width.into();
        let vh: f32 = bounds.size.height.into();
        if vw < 20.0 || vh < 20.0 {
            return;
        }
        let (x0, y0, x1, y1) = world_bounds;
        let ww = (x1 - x0).max(200.0);
        let wh = (y1 - y0).max(150.0);
        // Leave breathing room for top tactical bar & bottom HUD
        let usable_w = (vw - 80.0).max(100.0);
        let usable_h = (vh - 130.0).max(100.0);
        let z = (usable_w / ww).min(usable_h / wh).clamp(0.25, 2.5);
        self.zoom = z;
        let cx = (x0 + x1) * 0.5;
        let cy = (y0 + y1) * 0.5;
        self.pan_x = cx - (vw * 0.5) / z;
        self.pan_y = cy - (vh * 0.5) / z - 12.0 / z;
    }

    pub fn visible_world_rect(&self, bounds: Bounds<Pixels>) -> (f32, f32, f32, f32) {
        let vw: f32 = bounds.size.width.into();
        let vh: f32 = bounds.size.height.into();
        let x0 = self.pan_x;
        let y0 = self.pan_y;
        let x1 = self.pan_x + vw / self.zoom;
        let y1 = self.pan_y + vh / self.zoom;
        (x0, y0, x1, y1)
    }

    pub fn zoom_around(&mut self, bounds: Bounds<Pixels>, screen_pos: Point<Pixels>, factor: f32) {
        let (wx, wy) = self.screen_to_world(bounds, screen_pos);
        let new_zoom = (self.zoom * factor).clamp(0.22, 4.5);
        self.zoom = new_zoom;
        let lx: f32 = (screen_pos.x - bounds.origin.x).into();
        let ly: f32 = (screen_pos.y - bounds.origin.y).into();
        self.pan_x = wx - lx / new_zoom;
        self.pan_y = wy - ly / new_zoom;
    }
}

#[derive(Default)]
pub struct KiSymbolCache {
    pub units: HashMap<(String, u32), KiUnitGraphics>,
    pub power: HashMap<String, KiUnitGraphics>,
    pub loaded_symbols: usize,
}

impl KiSymbolCache {
    pub fn load_for_circuit(circuit: &Circuit) -> Self {
        let mut lib = KiSymbolLibrary::with_default_kicad_dirs();
        if !lib.is_available() {
            return Self::default();
        }
        let mut cache = Self::default();
        let mut seen_syms = HashSet::new();
        for comp in &circuit.components {
            if let Some(sym) = lib.get(&comp.symbol_id).cloned() {
                seen_syms.insert(comp.symbol_id.clone());
                for unit in &comp.units {
                    let key = (comp.symbol_id.clone(), unit.unit_number);
                    cache
                        .units
                        .entry(key)
                        .or_insert_with(|| sym.merged_unit(unit.unit_number));
                }
            }
        }
        for pwr_name in ["GND", "+12V", "-12V"] {
            let lib_id = format!("power:{pwr_name}");
            if let Some(sym) = lib.get(&lib_id).cloned() {
                cache.power.insert(pwr_name.to_string(), sym.merged_unit(1));
            }
        }
        cache.loaded_symbols = seen_syms.len();
        cache
    }
}

#[derive(Debug, Clone)]
pub struct PinGeom {
    pub component_id: Uuid,
    pub unit_id: Uuid,
    pub pin_number: String,
    pub pin_name: String,
    pub wx: f32,
    pub wy: f32,
    pub bx: f32,
    pub by: f32,
    pub dir_x: f32,
    pub dir_y: f32,
    pub state: PinState,
    pub net_id: Option<Uuid>,
    pub net_name: Option<String>,
    pub is_power_rail: bool,
    pub hide: bool,
}

#[derive(Debug, Clone)]
pub struct UnitGeom {
    pub component_id: Uuid,
    pub unit_id: Uuid,
    pub unit_number: u32,
    pub refdes: String,
    pub unit_label: String,
    pub value: String,
    pub symbol_id: String,
    pub block_id: Option<Uuid>,
    pub assembly_bucket: AssemblyBucket,
    pub wx: f32,
    pub wy: f32,
    pub rotation_deg: f32,
    pub bbox: (f32, f32, f32, f32),
    pub pins: Vec<PinGeom>,
    pub connected_net_ids: HashSet<Uuid>,
    pub has_ki_sym: bool,
}

#[derive(Debug, Clone)]
pub struct BlockGeom {
    pub block_id: Uuid,
    pub name: String,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub color_idx: usize,
}

#[derive(Debug, Clone)]
pub struct PowerFlagGeom {
    pub net_id: Uuid,
    pub net_name: String,
    pub wx: f32,
    pub wy: f32,
    pub dir_x: f32,
    pub dir_y: f32,
    pub unit_id: Uuid,
}

#[derive(Debug, Clone)]
pub struct ErcMarkerGeom {
    pub key: String,
    pub code: String,
    pub severity: ErcSeverity,
    pub message: String,
    pub waived: bool,
    pub wx: f32,
    pub wy: f32,
    pub component_id: Option<Uuid>,
    pub unit_id: Option<Uuid>,
    pub net_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct ReviewMarkerGeom {
    pub pin_id: Uuid,
    pub title: String,
    pub owner: ReviewOwner,
    pub status: ReviewStatus,
    pub wx: f32,
    pub wy: f32,
    pub target: ReviewPinTarget,
}

#[derive(Default)]
pub struct SceneCache {
    pub cache_key: (u64, u64),
    pub units: Vec<UnitGeom>,
    pub unit_by_id: HashMap<Uuid, usize>,
    pub blocks: Vec<BlockGeom>,
    pub routed_nets: Vec<RoutedNet>,
    pub power_flags: Vec<PowerFlagGeom>,
    pub erc_markers: Vec<ErcMarkerGeom>,
    pub review_markers: Vec<ReviewMarkerGeom>,
    pub net_to_units: HashMap<Uuid, HashSet<Uuid>>,
    pub world_bounds: (f32, f32, f32, f32),
}

pub fn unit_display_label(refdes: &str, suffix: &str) -> String {
    if suffix.is_empty() {
        refdes.to_string()
    } else {
        format!("{refdes}{suffix}")
    }
}

pub fn ki_to_world_offset(kx: f32, ky: f32, rotation_deg: f32) -> (f32, f32) {
    // KiCad +Y is up; canvas +Y is down.
    let rx = kx * KICAD_MM_TO_WORLD;
    let ry = -ky * KICAD_MM_TO_WORLD;
    let rad = rotation_deg.to_radians();
    let (s, c) = rad.sin_cos();
    (rx * c - ry * s, rx * s + ry * c)
}

pub fn compute_layout_hash(layout: &SheetLayout) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (id, u) in &layout.units {
        id.hash(&mut h);
        u.x.to_bits().hash(&mut h);
        u.y.to_bits().hash(&mut h);
        u.rotation.to_bits().hash(&mut h);
    }
    for (id, p) in &layout.review_pins {
        id.hash(&mut h);
        p.x.to_bits().hash(&mut h);
        p.y.to_bits().hash(&mut h);
    }
    h.finish()
}

impl SceneCache {
    pub fn ensure_fresh(
        &mut self,
        circuit: &Circuit,
        layout: &SheetLayout,
        erc: &[ErcDiagnostic],
        ki_syms: &KiSymbolCache,
    ) {
        let key = (circuit.revision, compute_layout_hash(layout));
        if self.cache_key == key && !self.units.is_empty() {
            return;
        }
        self.rebuild(circuit, layout, erc, ki_syms, key);
    }

    fn rebuild(
        &mut self,
        circuit: &Circuit,
        layout: &SheetLayout,
        erc: &[ErcDiagnostic],
        ki_syms: &KiSymbolCache,
        key: (u64, u64),
    ) {
        self.cache_key = key;
        self.units.clear();
        self.unit_by_id.clear();
        self.blocks.clear();
        self.routed_nets.clear();
        self.power_flags.clear();
        self.erc_markers.clear();
        self.review_markers.clear();
        self.net_to_units.clear();

        let net_map: HashMap<Uuid, (&str, bool)> = circuit
            .nets
            .iter()
            .map(|n| (n.id, (n.name.as_str(), n.is_power_rail)))
            .collect();

        // 1. Build UnitGeoms + PinGeoms
        let mut fallback_idx = 0usize;
        for comp in &circuit.components {
            for unit in &comp.units {
                let (wx, wy, rot_deg) = if let Some(lu) = layout.units.get(&unit.id) {
                    (
                        lu.x as f32 * LAYOUT_SPREAD,
                        lu.y as f32 * LAYOUT_SPREAD,
                        lu.rotation as f32,
                    )
                } else {
                    let col = (fallback_idx % 8) as f32;
                    let row = (fallback_idx / 8) as f32;
                    fallback_idx += 1;
                    (180.0 + col * 180.0, 140.0 + row * 140.0, 0.0)
                };

                let ki_unit = ki_syms.units.get(&(comp.symbol_id.clone(), unit.unit_number));
                let has_ki_sym = ki_unit.is_some();

                let mut pins = Vec::with_capacity(unit.pins.len());
                let mut connected_net_ids = HashSet::new();

                if let Some(ku) = ki_unit {
                    let mut min_x = f32::MAX;
                    let mut min_y = f32::MAX;
                    let mut max_x = f32::MIN;
                    let mut max_y = f32::MIN;

                    // Compute rotated bbox from KiCad bounds
                    for &(kx, ky) in &[
                        (ku.min_x, ku.min_y),
                        (ku.max_x, ku.min_y),
                        (ku.min_x, ku.max_y),
                        (ku.max_x, ku.max_y),
                    ] {
                        let (dx, dy) = ki_to_world_offset(kx, ky, rot_deg);
                        min_x = min_x.min(wx + dx);
                        min_y = min_y.min(wy + dy);
                        max_x = max_x.max(wx + dx);
                        max_y = max_y.max(wy + dy);
                    }

                    for p in &unit.pins {
                        let (net_id, net_name, is_power_rail) = match p.state {
                            PinState::Connected { net_id } => {
                                connected_net_ids.insert(net_id);
                                self.net_to_units.entry(net_id).or_default().insert(unit.id);
                                let (name, pwr) = net_map
                                    .get(&net_id)
                                    .copied()
                                    .unwrap_or(("?", false));
                                (Some(net_id), Some(name.to_string()), pwr)
                            }
                            _ => (None, None, false),
                        };

                        if let Some(kp) = ku.pins.iter().find(|k| k.number == p.number) {
                            let (tx, ty) = ki_to_world_offset(kp.x, kp.y, rot_deg);
                            let (kbx, kby) = kp.body_end();
                            let (bx_off, by_off) = ki_to_world_offset(kbx, kby, rot_deg);
                            let pwx = wx + tx;
                            let pwy = wy + ty;
                            let pbx = wx + bx_off;
                            let pby = wy + by_off;
                            let vx = pwx - pbx;
                            let vy = pwy - pby;
                            let len = (vx * vx + vy * vy).sqrt().max(0.001);
                            pins.push(PinGeom {
                                component_id: comp.id,
                                unit_id: unit.id,
                                pin_number: p.number.clone(),
                                pin_name: p.name.clone(),
                                wx: pwx,
                                wy: pwy,
                                bx: pbx,
                                by: pby,
                                dir_x: vx / len,
                                dir_y: vy / len,
                                state: p.state.clone(),
                                net_id,
                                net_name,
                                is_power_rail,
                                hide: kp.hide,
                            });
                        } else {
                            pins.push(PinGeom {
                                component_id: comp.id,
                                unit_id: unit.id,
                                pin_number: p.number.clone(),
                                pin_name: p.name.clone(),
                                wx,
                                wy,
                                bx: wx,
                                by: wy,
                                dir_x: 1.0,
                                dir_y: 0.0,
                                state: p.state.clone(),
                                net_id,
                                net_name,
                                is_power_rail,
                                hide: false,
                            });
                        }
                    }

                    let pad = 6.0;
                    let idx = self.units.len();
                    self.unit_by_id.insert(unit.id, idx);
                    self.units.push(UnitGeom {
                        component_id: comp.id,
                        unit_id: unit.id,
                        unit_number: unit.unit_number,
                        refdes: comp.refdes.clone(),
                        unit_label: unit_display_label(&comp.refdes, &unit.suffix),
                        value: comp.value.clone(),
                        symbol_id: comp.symbol_id.clone(),
                        block_id: unit.block_id,
                        assembly_bucket: comp.assembly_bucket,
                        wx,
                        wy,
                        rotation_deg: rot_deg,
                        bbox: (min_x - pad, min_y - pad, max_x + pad, max_y + pad),
                        pins,
                        connected_net_ids,
                        has_ki_sym,
                    });
                } else {
                    // Fallback schematic box layout when KiCad symbols are unavailable
                    let n_pins = unit.pins.len().max(1);
                    let half_w = 24.0;
                    let half_h = ((n_pins.div_ceil(2) as f32) * 10.0).max(16.0);
                    let mut left_i = 0usize;
                    let mut right_i = 0usize;
                    let left_count = n_pins.div_ceil(2);
                    let right_count = n_pins / 2;

                    for (i, p) in unit.pins.iter().enumerate() {
                        let (net_id, net_name, is_power_rail) = match p.state {
                            PinState::Connected { net_id } => {
                                connected_net_ids.insert(net_id);
                                self.net_to_units.entry(net_id).or_default().insert(unit.id);
                                let (name, pwr) = net_map
                                    .get(&net_id)
                                    .copied()
                                    .unwrap_or(("?", false));
                                (Some(net_id), Some(name.to_string()), pwr)
                            }
                            _ => (None, None, false),
                        };

                        let (local_bx, local_by, local_tx, local_ty) = if i % 2 == 0 {
                            let y = if left_count <= 1 {
                                0.0
                            } else {
                                -half_h + 10.0 + (left_i as f32) * (2.0 * (half_h - 10.0) / (left_count - 1) as f32)
                            };
                            left_i += 1;
                            (-half_w, y, -half_w - 12.0, y)
                        } else {
                            let y = if right_count <= 1 {
                                0.0
                            } else {
                                -half_h + 10.0 + (right_i as f32) * (2.0 * (half_h - 10.0) / (right_count - 1) as f32)
                            };
                            right_i += 1;
                            (half_w, y, half_w + 12.0, y)
                        };

                        let rad = rot_deg.to_radians();
                        let (s, c) = rad.sin_cos();
                        let rot = |x: f32, y: f32| (wx + x * c - y * s, wy + x * s + y * c);
                        let (pbx, pby) = rot(local_bx, local_by);
                        let (pwx, pwy) = rot(local_tx, local_ty);
                        let vx = pwx - pbx;
                        let vy = pwy - pby;
                        let len = (vx * vx + vy * vy).sqrt().max(0.001);

                        pins.push(PinGeom {
                            component_id: comp.id,
                            unit_id: unit.id,
                            pin_number: p.number.clone(),
                            pin_name: p.name.clone(),
                            wx: pwx,
                            wy: pwy,
                            bx: pbx,
                            by: pby,
                            dir_x: vx / len,
                            dir_y: vy / len,
                            state: p.state.clone(),
                            net_id,
                            net_name,
                            is_power_rail,
                            hide: false,
                        });
                    }

                    let idx = self.units.len();
                    self.unit_by_id.insert(unit.id, idx);
                    self.units.push(UnitGeom {
                        component_id: comp.id,
                        unit_id: unit.id,
                        unit_number: unit.unit_number,
                        refdes: comp.refdes.clone(),
                        unit_label: unit_display_label(&comp.refdes, &unit.suffix),
                        value: comp.value.clone(),
                        symbol_id: comp.symbol_id.clone(),
                        block_id: unit.block_id,
                        assembly_bucket: comp.assembly_bucket,
                        wx,
                        wy,
                        rotation_deg: rot_deg,
                        bbox: (wx - half_w - 6.0, wy - half_h - 6.0, wx + half_w + 6.0, wy + half_h + 6.0),
                        pins,
                        connected_net_ids,
                        has_ki_sym,
                    });
                }
            }
        }

        // 2. Build BlockGeoms around member units
        for (bi, blk) in circuit.blocks.iter().enumerate() {
            let mut x0 = f32::MAX;
            let mut y0 = f32::MAX;
            let mut x1 = f32::MIN;
            let mut y1 = f32::MIN;
            let mut count = 0usize;
            for u in &self.units {
                if u.block_id == Some(blk.id) {
                    x0 = x0.min(u.bbox.0);
                    y0 = y0.min(u.bbox.1);
                    x1 = x1.max(u.bbox.2);
                    y1 = y1.max(u.bbox.3);
                    count += 1;
                }
            }
            if count > 0 {
                self.blocks.push(BlockGeom {
                    block_id: blk.id,
                    name: blk.name.clone(),
                    x0: x0 - 44.0,
                    y0: y0 - 48.0,
                    x1: x1 + 44.0,
                    y1: y1 + 38.0,
                    color_idx: bi,
                });
            }
        }

        // 3. Collect signal nets & power flags
        let mut signal_net_pins: HashMap<Uuid, (String, Vec<RoutePin>)> = HashMap::new();
        for u in &self.units {
            let is_tp = u.symbol_id.contains("TestPoint") || u.refdes.starts_with("TP");
            for p in &u.pins {
                let Some(nid) = p.net_id else { continue };
                let nname = p.net_name.clone().unwrap_or_default();
                if p.is_power_rail {
                    self.power_flags.push(PowerFlagGeom {
                        net_id: nid,
                        net_name: nname,
                        wx: p.wx,
                        wy: p.wy,
                        dir_x: p.dir_x,
                        dir_y: p.dir_y,
                        unit_id: u.unit_id,
                    });
                } else {
                    signal_net_pins
                        .entry(nid)
                        .or_insert_with(|| (nname, Vec::new()))
                        .1
                        .push(RoutePin {
                            wx: p.wx,
                            wy: p.wy,
                            dir_x: p.dir_x,
                            dir_y: p.dir_y,
                            is_test_point: is_tp,
                        });
                }
            }
        }

        // 4. Route signal nets with obstacle avoidance
        let obstacles: Vec<ObstacleRect> = self
            .units
            .iter()
            .map(|u| ObstacleRect {
                x0: u.bbox.0 + 4.0,
                y0: u.bbox.1 + 4.0,
                x1: u.bbox.2 - 4.0,
                y1: u.bbox.3 - 4.0,
            })
            .collect();

        let mut net_list: Vec<(Uuid, String, Vec<RoutePin>)> = signal_net_pins
            .into_iter()
            .map(|(id, (name, pins))| (id, name, pins))
            .collect();
        net_list.sort_by(|a, b| a.1.cmp(&b.1));
        self.routed_nets = route_signal_nets(&net_list, &obstacles);

        // 5. Build ERC markers
        for diag in erc {
            if let Some((wx, wy, comp_id, unit_id, net_id)) = self.resolve_erc_anchor(circuit, diag) {
                self.erc_markers.push(ErcMarkerGeom {
                    key: diag.key.clone(),
                    code: diag.code.clone(),
                    severity: diag.severity,
                    message: diag.message.clone(),
                    waived: diag.waived,
                    wx,
                    wy,
                    component_id: comp_id,
                    unit_id,
                    net_id,
                });
            }
        }

        // 6. Build Review Pin markers
        for rpin in &circuit.review_pins {
            let (wx, wy) = if let Some(lp) = layout.review_pins.get(&rpin.id) {
                (lp.x as f32 * LAYOUT_SPREAD, lp.y as f32 * LAYOUT_SPREAD)
            } else {
                self.resolve_review_target_anchor(&rpin.target)
                    .unwrap_or((160.0, 100.0))
            };
            self.review_markers.push(ReviewMarkerGeom {
                pin_id: rpin.id,
                title: rpin.title.clone(),
                owner: rpin.owner,
                status: rpin.status,
                wx,
                wy,
                target: rpin.target.clone(),
            });
        }

        // 7. Compute overall world bounds
        let mut wx0 = f32::MAX;
        let mut wy0 = f32::MAX;
        let mut wx1 = f32::MIN;
        let mut wy1 = f32::MIN;
        for b in &self.blocks {
            wx0 = wx0.min(b.x0);
            wy0 = wy0.min(b.y0);
            wx1 = wx1.max(b.x1);
            wy1 = wy1.max(b.y1);
        }
        for u in &self.units {
            wx0 = wx0.min(u.bbox.0 - 24.0);
            wy0 = wy0.min(u.bbox.1 - 24.0);
            wx1 = wx1.max(u.bbox.2 + 24.0);
            wy1 = wy1.max(u.bbox.3 + 24.0);
        }
        if wx0 == f32::MAX {
            self.world_bounds = (0.0, 0.0, 1200.0, 800.0);
        } else {
            self.world_bounds = (wx0 - 40.0, wy0 - 40.0, wx1 + 40.0, wy1 + 40.0);
        }
    }

    fn resolve_erc_anchor(
        &self,
        circuit: &Circuit,
        diag: &ErcDiagnostic,
    ) -> Option<(f32, f32, Option<Uuid>, Option<Uuid>, Option<Uuid>)> {
        if let Some(tid) = diag.target_id {
            // Match Unit
            if let Some(&idx) = self.unit_by_id.get(&tid) {
                let u = &self.units[idx];
                // If message mentions a floating pin number, anchor on that pin
                for p in &u.pins {
                    if matches!(p.state, PinState::Floating)
                        && diag.key.contains(&format!(":{}", p.pin_number))
                    {
                        return Some((p.wx, p.wy, Some(u.component_id), Some(u.unit_id), None));
                    }
                }
                return Some((
                    u.bbox.2 - 4.0,
                    u.bbox.1 + 4.0,
                    Some(u.component_id),
                    Some(u.unit_id),
                    None,
                ));
            }
            // Match Component
            if let Some(u) = self.units.iter().find(|u| u.component_id == tid) {
                return Some((
                    u.bbox.2 - 4.0,
                    u.bbox.1 + 4.0,
                    Some(u.component_id),
                    Some(u.unit_id),
                    None,
                ));
            }
            // Match Net
            if circuit.nets.iter().any(|n| n.id == tid) {
                if let Some(rn) = self.routed_nets.iter().find(|r| r.net_id == tid) {
                    if let Some((ax, ay)) = rn.label_anchor {
                        return Some((ax, ay, None, None, Some(tid)));
                    }
                }
                if let Some(pf) = self.power_flags.iter().find(|p| p.net_id == tid) {
                    return Some((pf.wx, pf.wy, None, Some(pf.unit_id), Some(tid)));
                }
                if let Some(unit_ids) = self.net_to_units.get(&tid) {
                    if let Some(uid) = unit_ids.iter().next() {
                        if let Some(&idx) = self.unit_by_id.get(uid) {
                            let u = &self.units[idx];
                            if let Some(p) = u.pins.iter().find(|p| p.net_id == Some(tid)) {
                                return Some((p.wx, p.wy, Some(u.component_id), Some(u.unit_id), Some(tid)));
                            }
                        }
                    }
                }
            }
        }
        // Fallback: try matching refdes in message
        for u in &self.units {
            if diag.message.contains(&u.unit_label) || diag.message.contains(&u.refdes) {
                return Some((
                    u.bbox.2 - 4.0,
                    u.bbox.1 + 4.0,
                    Some(u.component_id),
                    Some(u.unit_id),
                    None,
                ));
            }
        }
        None
    }

    pub fn resolve_review_target_anchor(&self, target: &ReviewPinTarget) -> Option<(f32, f32)> {
        match target {
            ReviewPinTarget::Circuit => Some((self.world_bounds.0 + 80.0, self.world_bounds.1 + 70.0)),
            ReviewPinTarget::Block { block_id } => self
                .blocks
                .iter()
                .find(|b| b.block_id == *block_id)
                .map(|b| (b.x1 - 24.0, b.y0 + 18.0)),
            ReviewPinTarget::Component { component_id } => self
                .units
                .iter()
                .find(|u| u.component_id == *component_id)
                .map(|u| (u.bbox.0 + 4.0, u.bbox.1 - 8.0)),
            ReviewPinTarget::Unit { unit_id, .. } => self
                .unit_by_id
                .get(unit_id)
                .map(|&idx| {
                    let u = &self.units[idx];
                    (u.bbox.0 + 4.0, u.bbox.1 - 8.0)
                }),
            ReviewPinTarget::Pin {
                unit_id,
                pin_number,
                ..
            } => self.unit_by_id.get(unit_id).and_then(|&idx| {
                self.units[idx]
                    .pins
                    .iter()
                    .find(|p| p.pin_number == *pin_number)
                    .map(|p| (p.wx + p.dir_x * 10.0, p.wy + p.dir_y * 10.0))
            }),
            ReviewPinTarget::Net { net_id } => {
                if let Some(rn) = self.routed_nets.iter().find(|r| r.net_id == *net_id) {
                    if let Some(a) = rn.label_anchor {
                        return Some(a);
                    }
                }
                self.power_flags
                    .iter()
                    .find(|pf| pf.net_id == *net_id)
                    .map(|pf| (pf.wx, pf.wy))
            }
        }
    }

    pub fn is_unit_on_net(&self, unit_id: Uuid, net_id: Uuid) -> bool {
        self.net_to_units
            .get(&net_id)
            .is_some_and(|set| set.contains(&unit_id))
    }

    pub fn hit_test_erc(&self, wx: f32, wy: f32, zoom: f32) -> Option<&ErcMarkerGeom> {
        let r = 13.0 / zoom.max(0.35);
        let r2 = r * r;
        self.erc_markers
            .iter()
            .filter(|m| !m.waived)
            .find(|m| {
                let dx = wx - m.wx;
                let dy = wy - m.wy;
                dx * dx + dy * dy <= r2
            })
    }

    pub fn hit_test_review(&self, wx: f32, wy: f32, zoom: f32) -> Option<&ReviewMarkerGeom> {
        let r = 13.0 / zoom.max(0.35);
        let r2 = r * r;
        self.review_markers.iter().find(|m| {
            let dx = wx - m.wx;
            let dy = wy - m.wy;
            dx * dx + dy * dy <= r2
        })
    }

    pub fn hit_test_power_flag(&self, wx: f32, wy: f32, zoom: f32) -> Option<Uuid> {
        let r = 16.0 / zoom.max(0.4);
        let r2 = r * r;
        for pf in &self.power_flags {
            let fx = pf.wx + pf.dir_x * 16.0;
            let fy = pf.wy + pf.dir_y * 16.0;
            let dx = wx - fx;
            let dy = wy - fy;
            if dx * dx + dy * dy <= r2 {
                return Some(pf.net_id);
            }
        }
        None
    }

    pub fn hit_test_wire(&self, wx: f32, wy: f32, zoom: f32) -> Option<Uuid> {
        let tol = (8.0 / zoom.max(0.35)).clamp(4.0, 18.0);
        let tol2 = tol * tol;
        // Check local net labels first
        for rn in &self.routed_nets {
            for &(lx, ly, dx, dy) in &rn.local_labels {
                let cx = lx + dx * 24.0;
                let cy = ly + dy * 14.0;
                let ddx = wx - cx;
                let ddy = wy - cy;
                if ddx * ddx + ddy * ddy <= (tol * 2.2) * (tol * 2.2) {
                    return Some(rn.net_id);
                }
            }
        }
        // Check wire segments
        for rn in &self.routed_nets {
            for &((x0, y0), (x1, y1)) in &rn.segments {
                if point_to_segment_dist2(wx, wy, x0, y0, x1, y1) <= tol2 {
                    return Some(rn.net_id);
                }
            }
        }
        None
    }

    pub fn hit_test_unit(&self, wx: f32, wy: f32) -> Option<(Uuid, Uuid)> {
        // Iterate in reverse so top-most rendered unit wins
        for u in self.units.iter().rev() {
            if wx >= u.bbox.0 && wx <= u.bbox.2 && wy >= u.bbox.1 && wy <= u.bbox.3 {
                return Some((u.component_id, u.unit_id));
            }
        }
        None
    }
}

fn point_to_segment_dist2(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len2 = dx * dx + dy * dy;
    if len2 < 1e-6 {
        let ex = px - x0;
        let ey = py - y0;
        return ex * ex + ey * ey;
    }
    let t = (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0);
    let proj_x = x0 + t * dx;
    let proj_y = y0 + t * dy;
    let ex = px - proj_x;
    let ey = py - proj_y;
    ex * ex + ey * ey
}

pub fn format_review_target(circuit: &Circuit, target: &ReviewPinTarget) -> String {
    match target {
        ReviewPinTarget::Circuit => "Circuit".to_string(),
        ReviewPinTarget::Block { block_id } => circuit
            .block_name(*block_id)
            .map(|n| format!("Block: {n}"))
            .unwrap_or_else(|| "Block (orphaned)".to_string()),
        ReviewPinTarget::Component { component_id } => circuit
            .components
            .iter()
            .find(|c| c.id == *component_id)
            .map(|c| format!("{} ({})", c.refdes, c.value))
            .unwrap_or_else(|| "Component (orphaned)".to_string()),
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
                    .map(|u| unit_display_label(&c.refdes, &u.suffix))
            })
            .unwrap_or_else(|| "Unit (orphaned)".to_string()),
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
                    .map(|u| format!("{}.pin{}", unit_display_label(&c.refdes, &u.suffix), pin_number))
            })
            .unwrap_or_else(|| format!("Pin {pin_number} (orphaned)")),
        ReviewPinTarget::Net { net_id } => circuit
            .net_name(*net_id)
            .map(|n| format!("Net: {n}"))
            .unwrap_or_else(|| "Net (orphaned)".to_string()),
    }
}
