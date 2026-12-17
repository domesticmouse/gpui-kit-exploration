use crate::ipc_server::CircuitDocument;
use crate::kicad_sym::{FillKind, KiGraphic, KiSymbolLibrary, KiUnitGraphics};
use crate::schematic_router::{ObstacleRect, RoutePin, RoutedNet, route_signal_nets};
use crate::state::{
    CanvasFocusRequest, Selection, WorkbenchState, format_review_target, unit_display_label,
};
use circuit_core::{
    AssemblyBucket, Circuit, ErcDiagnostic, ErcSeverity, LayoutPoint, LayoutUnit, MutationOp,
    PinState, ReviewOwner, ReviewPin, ReviewPinTarget, ReviewPinTargetInput, ReviewStatus,
    SheetLayout,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
struct Camera {
    pan_x: f32,
    pan_y: f32,
    zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            pan_x: 0.0,
            pan_y: 0.0,
            zoom: 1.0,
        }
    }
}

impl Camera {
    fn world_to_screen(&self, bounds: Bounds<Pixels>, wx: f32, wy: f32) -> Point<Pixels> {
        point(
            bounds.origin.x + px((wx - self.pan_x) * self.zoom),
            bounds.origin.y + px((wy - self.pan_y) * self.zoom),
        )
    }

    fn screen_to_world(&self, bounds: Bounds<Pixels>, pos: Point<Pixels>) -> (f32, f32) {
        let lx: f32 = (pos.x - bounds.origin.x).into();
        let ly: f32 = (pos.y - bounds.origin.y).into();
        (lx / self.zoom + self.pan_x, ly / self.zoom + self.pan_y)
    }
}

const LAYOUT_SPREAD: f32 = 1.45;
const KICAD_MM_TO_WORLD: f32 = 3.2;

#[derive(Default)]
struct KiSymbolCache {
    units: HashMap<(String, u32), KiUnitGraphics>,
    power: HashMap<String, KiUnitGraphics>,
    loaded_symbols: usize,
}

impl KiSymbolCache {
    fn load_for_circuit(circuit: &Circuit) -> Self {
        let mut lib = KiSymbolLibrary::with_default_kicad_dirs();
        if !lib.is_available() {
            return Self::default();
        }
        let mut cache = Self::default();
        let mut seen_syms = std::collections::HashSet::new();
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
struct UnitGeom {
    component_id: Uuid,
    unit_id: Uuid,
    unit_number: u32,
    refdes: String,
    label: String,
    value: String,
    symbol_id: String,
    bucket: AssemblyBucket,
    block_id: Option<Uuid>,
    cx: f32,
    cy: f32,
    rotation_deg: f32,
    half_w: f32,
    half_h: f32,
    pins: Vec<PinGeom>,
}

#[derive(Debug, Clone)]
struct PinGeom {
    component_id: Uuid,
    unit_id: Uuid,
    pin_number: String,
    pin_name: String,
    state: PinState,
    wx: f32,
    wy: f32,
    stub_x: f32,
    stub_y: f32,
}

#[derive(Debug, Clone)]
struct ReviewPinGeom {
    id: Uuid,
    owner: ReviewOwner,
    status: ReviewStatus,
    title: String,
    wx: f32,
    wy: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HoverTarget {
    Unit {
        component_id: Uuid,
        unit_id: Uuid,
    },
    Pin {
        component_id: Uuid,
        unit_id: Uuid,
        pin_number: String,
    },
    ReviewPin(Uuid),
}

#[derive(Debug, Clone)]
enum ActiveOverlay {
    PinWiring {
        unit_id: Uuid,
        pin_number: String,
    },
    ReviewPin(Uuid),
    NewReviewPin {
        world_pos: LayoutPoint,
        target: ReviewPinTargetInput,
        target_label: String,
    },
}

#[derive(Debug, Clone)]
struct UnitDragState {
    unit_id: Uuid,
    label: String,
    start_layout: LayoutUnit,
    grab_dx: f32,
    grab_dy: f32,
    moved: bool,
}

#[derive(Debug, Clone)]
struct PanDragState {
    start_mouse: Point<Pixels>,
    start_pan_x: f32,
    start_pan_y: f32,
}

pub struct HybridCanvasPanel {
    doc: Entity<CircuitDocument>,
    wb: Entity<WorkbenchState>,
    ki_cache: Rc<KiSymbolCache>,
    route_cache: Option<(u64, Rc<Vec<RoutedNet>>)>,
    camera: Camera,
    did_initial_fit: bool,
    last_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    hovered: Option<HoverTarget>,
    unit_drag: Option<UnitDragState>,
    pan_drag: Option<PanDragState>,
    space_pan_mode: bool,
    drop_pin_mode: bool,
    overlay: Option<ActiveOverlay>,
    new_pin_title_input: Entity<InputState>,
    new_pin_body_input: Entity<InputState>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl HybridCanvasPanel {
    pub fn new(
        doc: Entity<CircuitDocument>,
        wb: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ki_cache = Rc::new(KiSymbolCache::load_for_circuit(
            &doc.read(cx).session.circuit,
        ));
        let new_pin_title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Review pin title..."));
        let new_pin_body_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Observation or question..."));

        let doc_sub = cx.observe(&doc, |_this, _doc, cx| {
            cx.notify();
        });
        let wb_sub = cx.observe(&wb, |this, wb, cx| {
            let pending = wb.read(cx).pending_canvas_focus.clone();
            if let Some(req) = pending {
                wb.update(cx, |w, _| {
                    w.pending_canvas_focus = None;
                });
                this.apply_focus_request(req, cx);
            }
            cx.notify();
        });

        Self {
            doc,
            wb,
            ki_cache,
            route_cache: None,
            camera: Camera::default(),
            did_initial_fit: false,
            last_bounds: Rc::new(Cell::new(None)),
            hovered: None,
            unit_drag: None,
            pan_drag: None,
            space_pan_mode: false,
            drop_pin_mode: false,
            overlay: None,
            new_pin_title_input,
            new_pin_body_input,
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![doc_sub, wb_sub],
        }
    }

    fn fit_to_circuit(&mut self, cx: &App) {
        let Some(bounds) = self.last_bounds.get() else {
            return;
        };
        let bw: f32 = bounds.size.width.into();
        let bh: f32 = bounds.size.height.into();
        if bw < 20.0 || bh < 20.0 {
            return;
        }
        let doc_ref = self.doc.read(cx);
        let units = build_unit_geoms(&doc_ref.session.circuit, &doc_ref.session.layout, &self.ki_cache);
        if units.is_empty() {
            return;
        }
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        for u in &units {
            min_x = min_x.min(u.cx - u.half_w - 50.0);
            max_x = max_x.max(u.cx + u.half_w + 50.0);
            min_y = min_y.min(u.cy - u.half_h - 45.0);
            max_y = max_y.max(u.cy + u.half_h + 45.0);
        }
        let world_w = (max_x - min_x).max(200.0);
        let world_h = (max_y - min_y).max(160.0);
        let zoom = ((bw - 48.0) / world_w)
            .min((bh - 48.0) / world_h)
            .clamp(0.35, 1.5);
        let center_x = (min_x + max_x) * 0.5;
        let center_y = (min_y + max_y) * 0.5;
        self.camera.zoom = zoom;
        self.camera.pan_x = center_x - (bw * 0.5) / zoom;
        self.camera.pan_y = center_y - (bh * 0.5) / zoom;
        self.did_initial_fit = true;
    }

    fn center_on_world(&mut self, wx: f32, wy: f32, min_zoom: Option<f32>) {
        let Some(bounds) = self.last_bounds.get() else {
            return;
        };
        let bw: f32 = bounds.size.width.into();
        let bh: f32 = bounds.size.height.into();
        if bw < 20.0 || bh < 20.0 {
            return;
        }
        if let Some(mz) = min_zoom {
            self.camera.zoom = self.camera.zoom.max(mz).min(2.2);
        }
        self.camera.pan_x = wx - (bw * 0.5) / self.camera.zoom;
        self.camera.pan_y = wy - (bh * 0.5) / self.camera.zoom;
    }

    fn apply_focus_request(&mut self, req: CanvasFocusRequest, cx: &App) {
        match req {
            CanvasFocusRequest::FitAll => self.fit_to_circuit(cx),
            CanvasFocusRequest::Selection(sel) => {
                let doc_ref = self.doc.read(cx);
                let circuit = &doc_ref.session.circuit;
                let layout = &doc_ref.session.layout;
                let units = build_unit_geoms(circuit, layout, &self.ki_cache);
                let rpins = build_review_pin_geoms(circuit, layout, &units);

                match sel {
                    Selection::Pin {
                        unit_id,
                        pin_number,
                        ..
                    } => {
                        if let Some(u) = units.iter().find(|u| u.unit_id == unit_id) {
                            if let Some(p) = u.pins.iter().find(|p| p.pin_number == pin_number) {
                                self.center_on_world(p.wx, p.wy, Some(1.35));
                            } else {
                                self.center_on_world(u.cx, u.cy, Some(1.25));
                            }
                        }
                    }
                    Selection::Unit { unit_id, .. } => {
                        if let Some(u) = units.iter().find(|u| u.unit_id == unit_id) {
                            self.center_on_world(u.cx, u.cy, Some(1.2));
                        }
                    }
                    Selection::Component(comp_id) => {
                        let matching: Vec<&UnitGeom> =
                            units.iter().filter(|u| u.component_id == comp_id).collect();
                        if !matching.is_empty() {
                            let avg_x =
                                matching.iter().map(|u| u.cx).sum::<f32>() / matching.len() as f32;
                            let avg_y =
                                matching.iter().map(|u| u.cy).sum::<f32>() / matching.len() as f32;
                            self.center_on_world(avg_x, avg_y, Some(1.05));
                        }
                    }
                    Selection::Block(block_id) => {
                        let matching: Vec<&UnitGeom> = units
                            .iter()
                            .filter(|u| u.block_id == Some(block_id))
                            .collect();
                        if !matching.is_empty() {
                            let avg_x =
                                matching.iter().map(|u| u.cx).sum::<f32>() / matching.len() as f32;
                            let avg_y =
                                matching.iter().map(|u| u.cy).sum::<f32>() / matching.len() as f32;
                            self.center_on_world(avg_x, avg_y, Some(0.95));
                        }
                    }
                    Selection::Net(net_id) => {
                        let pts: Vec<(f32, f32)> = units
                            .iter()
                            .flat_map(|u| u.pins.iter())
                            .filter(|p| {
                                matches!(p.state, PinState::Connected { net_id: n } if n == net_id)
                            })
                            .map(|p| (p.wx, p.wy))
                            .collect();
                        if !pts.is_empty() {
                            let avg_x = pts.iter().map(|p| p.0).sum::<f32>() / pts.len() as f32;
                            let avg_y = pts.iter().map(|p| p.1).sum::<f32>() / pts.len() as f32;
                            self.center_on_world(avg_x, avg_y, Some(1.05));
                        }
                    }
                    Selection::ReviewPin(rpin_id) => {
                        if let Some(rp) = rpins.iter().find(|r| r.id == rpin_id) {
                            self.center_on_world(rp.wx, rp.wy, Some(1.25));
                            self.overlay = Some(ActiveOverlay::ReviewPin(rpin_id));
                        }
                    }
                    Selection::None => {}
                }
            }
        }
    }

    fn rotate_selected_unit(&mut self, cx: &mut Context<Self>) {
        let sel = self.wb.read(cx).selection.clone();
        let unit_id = match sel {
            Selection::Unit { unit_id, .. } | Selection::Pin { unit_id, .. } => Some(unit_id),
            Selection::Component(comp_id) => self
                .doc
                .read(cx)
                .session
                .circuit
                .components
                .iter()
                .find(|c| c.id == comp_id)
                .and_then(|c| c.units.first().map(|u| u.id)),
            _ => None,
        };
        let Some(unit_id) = unit_id else {
            return;
        };
        let (x, y, next_rot) = {
            let d = self.doc.read(cx);
            let cur = d
                .session
                .layout
                .units
                .get(&unit_id)
                .copied()
                .unwrap_or(LayoutUnit {
                    x: 200.0,
                    y: 200.0,
                    rotation: 0.0,
                });
            (cur.x, cur.y, (cur.rotation + 90.0) % 360.0)
        };
        self.doc.update(cx, |d, cx| {
            let _ = d.apply_ops(
                "Rotate unit 90°",
                vec![MutationOp::UpdateLayoutUnit {
                    unit_id,
                    x,
                    y,
                    rotation: Some(next_rot),
                }],
                cx,
            );
        });
        cx.notify();
    }

    fn get_or_compute_routes(
        &mut self,
        circuit: &Circuit,
        layout: &SheetLayout,
    ) -> Rc<Vec<RoutedNet>> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        circuit.revision.hash(&mut h);
        for (uid, lu) in &layout.units {
            uid.hash(&mut h);
            lu.x.to_bits().hash(&mut h);
            lu.y.to_bits().hash(&mut h);
            lu.rotation.to_bits().hash(&mut h);
        }
        let key = h.finish();
        if let Some((cached_key, cached)) = &self.route_cache
            && *cached_key == key
        {
            return cached.clone();
        }

        let units = build_unit_geoms(circuit, layout, &self.ki_cache);
        let obstacles: Vec<ObstacleRect> = units
            .iter()
            .map(|u| ObstacleRect {
                x0: u.cx - u.half_w,
                y0: u.cy - u.half_h,
                x1: u.cx + u.half_w,
                y1: u.cy + u.half_h,
            })
            .collect();

        let net_map: HashMap<Uuid, &circuit_core::Net> =
            circuit.nets.iter().map(|n| (n.id, n)).collect();
        let mut net_pins: HashMap<Uuid, Vec<RoutePin>> = HashMap::new();
        for u in &units {
            let is_tp = u.symbol_id.contains("TestPoint");
            for p in &u.pins {
                if let PinState::Connected { net_id } = p.state {
                    let dx = p.wx - p.stub_x;
                    let dy = p.wy - p.stub_y;
                    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
                    net_pins.entry(net_id).or_default().push(RoutePin {
                        wx: p.wx,
                        wy: p.wy,
                        dir_x: dx / len,
                        dir_y: dy / len,
                        is_test_point: is_tp,
                    });
                }
            }
        }

        let mut signal_nets = Vec::new();
        for (net_id, pins) in net_pins {
            let Some(net) = net_map.get(&net_id) else {
                continue;
            };
            if net.is_power_rail
                || net.name.contains("12V")
                || net.name.eq_ignore_ascii_case("GND")
            {
                continue;
            }
            signal_nets.push((net_id, net.name.clone(), pins));
        }

        let routed = Rc::new(route_signal_nets(&signal_nets, &obstacles));
        self.route_cache = Some((key, routed.clone()));
        routed
    }

    fn zoom_by(&mut self, factor: f32, anchor_screen: Option<Point<Pixels>>) {
        let Some(bounds) = self.last_bounds.get() else {
            return;
        };
        let anchor = anchor_screen.unwrap_or_else(|| {
            point(
                bounds.origin.x + bounds.size.width * 0.5,
                bounds.origin.y + bounds.size.height * 0.5,
            )
        });
        let (wx_before, wy_before) = self.camera.screen_to_world(bounds, anchor);
        let new_zoom = (self.camera.zoom * factor).clamp(0.20, 6.0);
        self.camera.zoom = new_zoom;
        let lx: f32 = (anchor.x - bounds.origin.x).into();
        let ly: f32 = (anchor.y - bounds.origin.y).into();
        self.camera.pan_x = wx_before - lx / new_zoom;
        self.camera.pan_y = wy_before - ly / new_zoom;
    }

    fn hit_test(&self, world_x: f32, world_y: f32, cx: &App) -> Option<HoverTarget> {
        let doc_ref = self.doc.read(cx);
        let units = build_unit_geoms(&doc_ref.session.circuit, &doc_ref.session.layout, &self.ki_cache);
        let rpins = build_review_pin_geoms(&doc_ref.session.circuit, &doc_ref.session.layout, &units);

        // 1. Review Pins (top layer)
        let rpin_radius = (14.0 / self.camera.zoom).clamp(10.0, 22.0);
        for rp in rpins.iter().rev() {
            let dx = world_x - rp.wx;
            let dy = world_y - rp.wy;
            if dx * dx + dy * dy <= rpin_radius * rpin_radius {
                return Some(HoverTarget::ReviewPin(rp.id));
            }
        }

        // 2. Pin terminals
        let pin_radius = (9.5 / self.camera.zoom).clamp(7.0, 15.0);
        for u in units.iter().rev() {
            for p in &u.pins {
                let dx = world_x - p.wx;
                let dy = world_y - p.wy;
                if dx * dx + dy * dy <= pin_radius * pin_radius {
                    return Some(HoverTarget::Pin {
                        component_id: p.component_id,
                        unit_id: p.unit_id,
                        pin_number: p.pin_number.clone(),
                    });
                }
            }
        }

        // 3. Unit bodies
        for u in units.iter().rev() {
            if (world_x - u.cx).abs() <= u.half_w + 4.0 && (world_y - u.cy).abs() <= u.half_h + 4.0
            {
                return Some(HoverTarget::Unit {
                    component_id: u.component_id,
                    unit_id: u.unit_id,
                });
            }
        }

        None
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        let Some(bounds) = self.last_bounds.get() else {
            return;
        };

        // Middle-click or Space-pan mode always pans
        if event.button == MouseButton::Middle || self.space_pan_mode {
            self.pan_drag = Some(PanDragState {
                start_mouse: event.position,
                start_pan_x: self.camera.pan_x,
                start_pan_y: self.camera.pan_y,
            });
            cx.notify();
            return;
        }

        if event.button != MouseButton::Left {
            return;
        }

        let (wx, wy) = self.camera.screen_to_world(bounds, event.position);
        let hit = self.hit_test(wx, wy, cx);

        // Drop Review Pin mode (or Shift+Click)
        if self.drop_pin_mode || event.modifiers.shift {
            let (target, target_label) = self.resolve_drop_target(&hit, wx, wy, cx);
            self.new_pin_title_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            self.new_pin_body_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            self.overlay = Some(ActiveOverlay::NewReviewPin {
                world_pos: LayoutPoint {
                    x: (wx / LAYOUT_SPREAD) as f64,
                    y: (wy / LAYOUT_SPREAD) as f64,
                },
                target,
                target_label,
            });
            self.drop_pin_mode = false;
            cx.notify();
            return;
        }

        match hit {
            Some(HoverTarget::ReviewPin(rpin_id)) => {
                self.overlay = Some(ActiveOverlay::ReviewPin(rpin_id));
                self.wb.update(cx, |wb, cx| {
                    wb.select(Selection::ReviewPin(rpin_id), cx);
                });
                cx.notify();
            }
            Some(HoverTarget::Pin {
                component_id,
                unit_id,
                pin_number,
            }) => {
                self.overlay = Some(ActiveOverlay::PinWiring {
                    unit_id,
                    pin_number: pin_number.clone(),
                });
                self.wb.update(cx, |wb, cx| {
                    wb.select(
                        Selection::Pin {
                            component_id,
                            unit_id,
                            pin_number,
                        },
                        cx,
                    );
                });
                cx.notify();
            }
            Some(HoverTarget::Unit {
                component_id,
                unit_id,
            }) => {
                self.overlay = None;
                let (start_layout, label) = {
                    let doc_ref = self.doc.read(cx);
                    let start = doc_ref
                        .session
                        .layout
                        .units
                        .get(&unit_id)
                        .copied()
                        .unwrap_or(LayoutUnit {
                            x: wx as f64,
                            y: wy as f64,
                            rotation: 0.0,
                        });
                    let lbl = doc_ref
                        .session
                        .circuit
                        .components
                        .iter()
                        .find(|c| c.id == component_id)
                        .and_then(|c| {
                            c.units
                                .iter()
                                .find(|u| u.id == unit_id)
                                .map(|u| unit_display_label(c, u))
                        })
                        .unwrap_or_else(|| "Unit".to_string());
                    (start, lbl)
                };

                self.unit_drag = Some(UnitDragState {
                    unit_id,
                    label,
                    start_layout,
                    grab_dx: wx - (start_layout.x as f32) * LAYOUT_SPREAD,
                    grab_dy: wy - (start_layout.y as f32) * LAYOUT_SPREAD,
                    moved: false,
                });

                self.wb.update(cx, |wb, cx| {
                    wb.select(
                        Selection::Unit {
                            component_id,
                            unit_id,
                        },
                        cx,
                    );
                });
                cx.notify();
            }
            None => {
                // Clicked empty canvas: dismiss floating popover and start background pan
                self.overlay = None;
                self.pan_drag = Some(PanDragState {
                    start_mouse: event.position,
                    start_pan_x: self.camera.pan_x,
                    start_pan_y: self.camera.pan_y,
                });
                cx.notify();
            }
        }
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = self.last_bounds.get() else {
            return;
        };

        if let Some(pan) = &self.pan_drag {
            let dx: f32 = (event.position.x - pan.start_mouse.x).into();
            let dy: f32 = (event.position.y - pan.start_mouse.y).into();
            self.camera.pan_x = pan.start_pan_x - dx / self.camera.zoom;
            self.camera.pan_y = pan.start_pan_y - dy / self.camera.zoom;
            cx.notify();
            return;
        }

        if let Some(drag) = &mut self.unit_drag {
            let (wx, wy) = self.camera.screen_to_world(bounds, event.position);
            let new_x = (((wx - drag.grab_dx) / LAYOUT_SPREAD) / 5.0).round() * 5.0;
            let new_y = (((wy - drag.grab_dy) / LAYOUT_SPREAD) / 5.0).round() * 5.0;
            let unit_id = drag.unit_id;
            let rot = drag.start_layout.rotation;
            if (new_x as f64 - drag.start_layout.x).abs() > 0.5
                || (new_y as f64 - drag.start_layout.y).abs() > 0.5
            {
                drag.moved = true;
            }
            // Live-update layout coordinates directly without notifying sibling panes
            // so pan/drag stays locked smooth at 120 FPS.
            self.doc.update(cx, |doc, _cx| {
                doc.session.layout.units.insert(
                    unit_id,
                    LayoutUnit {
                        x: new_x as f64,
                        y: new_y as f64,
                        rotation: rot,
                    },
                );
            });
            cx.notify();
            return;
        }

        let (wx, wy) = self.camera.screen_to_world(bounds, event.position);
        let new_hover = self.hit_test(wx, wy, cx);
        if new_hover != self.hovered {
            self.hovered = new_hover;
            cx.notify();
        }
    }

    fn on_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pan_drag.take().is_some() {
            cx.notify();
        }

        if let Some(drag) = self.unit_drag.take() {
            if drag.moved {
                let after = self
                    .doc
                    .read(cx)
                    .session
                    .layout
                    .units
                    .get(&drag.unit_id)
                    .copied()
                    .unwrap_or(drag.start_layout);
                let label = format!("Move {}", drag.label);
                self.doc.update(cx, |doc, cx| {
                    doc.commit_drag_move(drag.unit_id, drag.start_layout, after, label, cx);
                });
            }
            cx.notify();
        }
    }

    fn on_pinch(
        &mut self,
        event: &PinchEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let factor = (1.0 + event.delta).clamp(0.70, 1.40);
        self.zoom_by(factor, Some(event.position));
        cx.stop_propagation();
        cx.notify();
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zoom_modifier =
            event.modifiers.platform || event.modifiers.control || event.modifiers.alt;

        match event.delta {
            ScrollDelta::Lines(lines) => {
                // Discrete mouse wheel zooms around cursor (KiCad convention)
                let factor = (1.0 + lines.y * 0.14).clamp(0.72, 1.38);
                self.zoom_by(factor, Some(event.position));
            }
            ScrollDelta::Pixels(px_delta) => {
                let dx: f32 = px_delta.x.into();
                let dy: f32 = px_delta.y.into();
                if zoom_modifier {
                    let factor = (1.0 + dy * 0.012).clamp(0.75, 1.35);
                    self.zoom_by(factor, Some(event.position));
                } else {
                    self.camera.pan_x -= dx / self.camera.zoom;
                    self.camera.pan_y -= dy / self.camera.zoom;
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn resolve_drop_target(
        &self,
        hit: &Option<HoverTarget>,
        wx: f32,
        wy: f32,
        cx: &App,
    ) -> (ReviewPinTargetInput, String) {
        let doc_ref = self.doc.read(cx);
        let circuit = &doc_ref.session.circuit;
        match hit {
            Some(HoverTarget::Pin {
                component_id,
                unit_id,
                pin_number,
            }) => {
                if let Some(c) = circuit.components.iter().find(|c| c.id == *component_id)
                    && let Some(u) = c.units.iter().find(|u| u.id == *unit_id)
                {
                    return (
                        ReviewPinTargetInput::Pin {
                            component: c.refdes.clone(),
                            pin: pin_number.clone(),
                        },
                        format!("Pin {}.{}", unit_display_label(c, u), pin_number),
                    );
                }
            }
            Some(HoverTarget::Unit {
                component_id,
                unit_id,
            }) => {
                if let Some(c) = circuit.components.iter().find(|c| c.id == *component_id)
                    && let Some(u) = c.units.iter().find(|u| u.id == *unit_id)
                {
                    return (
                        ReviewPinTargetInput::Unit {
                            component: c.refdes.clone(),
                            unit: u.unit_number,
                        },
                        format!("Unit {}", unit_display_label(c, u)),
                    );
                }
            }
            _ => {
                // Check if inside a Block region
                let units = build_unit_geoms(circuit, &doc_ref.session.layout, &self.ki_cache);
                for block in &circuit.blocks {
                    if let Some((x0, y0, x1, y1)) = block_bounds(block.id, &units)
                        && wx >= x0
                        && wx <= x1
                        && wy >= y0
                        && wy <= y1
                    {
                        return (
                            ReviewPinTargetInput::Block {
                                block: block.name.clone(),
                            },
                            format!("Block {}", block.name),
                        );
                    }
                }
            }
        }
        (ReviewPinTargetInput::Circuit, "Circuit".to_string())
    }

    fn render_overlay(
        &mut self,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let overlay = self.overlay.clone()?;
        let bg = cx.theme().popover;
        let fg = cx.theme().popover_foreground;
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let bw: f32 = bounds.size.width.into();
        let bh: f32 = bounds.size.height.into();

        match overlay {
            ActiveOverlay::PinWiring {
                unit_id,
                pin_number,
            } => {
                let doc_ref = self.doc.read(cx);
                let circuit = &doc_ref.session.circuit;
                let units = build_unit_geoms(circuit, &doc_ref.session.layout, &self.ki_cache);
                let unit_geom = units.iter().find(|u| u.unit_id == unit_id)?;
                let pin_geom = unit_geom
                    .pins
                    .iter()
                    .find(|p| p.pin_number == pin_number)?;
                let sp = self.camera.world_to_screen(bounds, pin_geom.wx, pin_geom.wy);
                let card_w = 270.0_f32;
                let card_h = 310.0_f32;
                let lx: f32 = (sp.x - bounds.origin.x).into();
                let ly: f32 = (sp.y - bounds.origin.y).into();
                let left = (lx + 14.0).clamp(8.0, (bw - card_w - 8.0).max(8.0));
                let top = (ly - 20.0).clamp(8.0, (bh - card_h - 8.0).max(8.0));

                let comp_refdes = unit_geom.refdes.clone();
                let unit_label = unit_geom.label.clone();
                let unit_num = unit_geom.unit_number;
                let pin_name = pin_geom.pin_name.clone();
                let pin_state = pin_geom.state.clone();
                let current_net_label = match &pin_state {
                    PinState::Connected { net_id } => circuit
                        .net_name(*net_id)
                        .unwrap_or("<missing>")
                        .to_string(),
                    PinState::Floating => "Floating".to_string(),
                    PinState::NoConnect => "No-Connect".to_string(),
                };
                let pin_world = LayoutPoint {
                    x: pin_geom.wx as f64,
                    y: pin_geom.wy as f64,
                };
                let nets: Vec<(Uuid, String, bool)> = circuit
                    .nets
                    .iter()
                    .map(|n| (n.id, n.name.clone(), n.is_power_rail))
                    .collect();

                let mut net_buttons = Vec::new();
                for (net_id, net_name, is_pwr) in nets {
                    let is_current = matches!(pin_state, PinState::Connected { net_id: cur } if cur == net_id);
                    let refdes_c = comp_refdes.clone();
                    let pin_c = pin_number.clone();
                    let net_c = net_name.clone();
                    let btn = Button::new(SharedString::from(format!("pop-net-{net_id}")))
                        .label(if is_pwr {
                            format!("⚡ {net_name}")
                        } else {
                            net_name.clone()
                        })
                        .xsmall()
                        .when(is_current, |b| b.primary())
                        .when(!is_current, |b| b.ghost())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.doc.update(cx, |d, cx| {
                                let _ = d.session.apply_batch(
                                    None,
                                    Some(format!("Connect {refdes_c}.{pin_c} -> {net_c}")),
                                    &[MutationOp::ConnectPin {
                                        component: refdes_c.clone(),
                                        unit: Some(unit_num),
                                        pin: pin_c.clone(),
                                        net: net_c.clone(),
                                    }],
                                );
                                cx.notify();
                            });
                            cx.notify();
                        }));
                    net_buttons.push(btn);
                }

                let refdes_disc = comp_refdes.clone();
                let pin_disc = pin_number.clone();
                let refdes_nc = comp_refdes.clone();
                let pin_nc = pin_number.clone();
                let refdes_rp = comp_refdes.clone();
                let pin_rp = pin_number.clone();
                let target_lbl = format!("Pin {unit_label}.{pin_number}");

                Some(
                    v_flex()
                        .id("canvas-pin-popover")
                        .occlude()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(card_w))
                        .max_h(px(card_h))
                        .p_3()
                        .gap_2()
                        .rounded_lg()
                        .bg(bg)
                        .text_color(fg)
                        .border_1()
                        .border_color(border)
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_mouse_move(|_, _, cx| cx.stop_propagation())
                        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .on_pinch(|_, _, cx| cx.stop_propagation())
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_semibold()
                                        .child(format!("{unit_label}.{pin_number} ({pin_name})")),
                                )
                                .child(
                                    Button::new("close-pin-pop")
                                        .icon(IconName::X)
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.overlay = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .text_xs()
                                .text_color(muted)
                                .child("Current:")
                                .child(Badge::new().child(current_net_label)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(muted)
                                .child("Wire to Net:"),
                        )
                        .child(
                            div()
                                .id("pin-pop-nets-scroll")
                                .flex()
                                .flex_wrap()
                                .gap_1()
                                .max_h(px(140.0))
                                .overflow_y_scroll()
                                .children(net_buttons),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .pt_1()
                                .border_t_1()
                                .border_color(border)
                                .child(
                                    Button::new("pop-disconnect")
                                        .label("Float")
                                        .xsmall()
                                        .outline()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.doc.update(cx, |d, cx| {
                                                let _ = d.session.apply_batch(
                                                    None,
                                                    Some(format!("Disconnect {refdes_disc}.{pin_disc}")),
                                                    &[MutationOp::DisconnectPin {
                                                        component: refdes_disc.clone(),
                                                        unit: Some(unit_num),
                                                        pin: pin_disc.clone(),
                                                    }],
                                                );
                                                cx.notify();
                                            });
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("pop-nc")
                                        .label("No-Connect")
                                        .xsmall()
                                        .outline()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.doc.update(cx, |d, cx| {
                                                let _ = d.session.apply_batch(
                                                    None,
                                                    Some(format!("No-Connect {refdes_nc}.{pin_nc}")),
                                                    &[MutationOp::SetPinNoConnect {
                                                        component: refdes_nc.clone(),
                                                        unit: Some(unit_num),
                                                        pin: pin_nc.clone(),
                                                    }],
                                                );
                                                cx.notify();
                                            });
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("pop-add-rpin")
                                        .label("+ Review Pin")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.new_pin_title_input.update(cx, |inp, cx| {
                                                inp.set_value("", window, cx)
                                            });
                                            this.new_pin_body_input.update(cx, |inp, cx| {
                                                inp.set_value("", window, cx)
                                            });
                                            this.overlay = Some(ActiveOverlay::NewReviewPin {
                                                world_pos: LayoutPoint {
                                                    x: pin_world.x + 18.0,
                                                    y: pin_world.y - 18.0,
                                                },
                                                target: ReviewPinTargetInput::Pin {
                                                    component: refdes_rp.clone(),
                                                    pin: pin_rp.clone(),
                                                },
                                                target_label: target_lbl.clone(),
                                            });
                                            cx.notify();
                                        })),
                                ),
                        )
                        .into_any_element(),
                )
            }
            ActiveOverlay::ReviewPin(rpin_id) => {
                let doc_ref = self.doc.read(cx);
                let circuit = &doc_ref.session.circuit;
                let rpin = circuit.review_pins.iter().find(|p| p.id == rpin_id)?.clone();
                let units = build_unit_geoms(circuit, &doc_ref.session.layout, &self.ki_cache);
                let rpins = build_review_pin_geoms(circuit, &doc_ref.session.layout, &units);
                let rp_geom = rpins.iter().find(|r| r.id == rpin_id)?;

                let sp = self.camera.world_to_screen(bounds, rp_geom.wx, rp_geom.wy);
                let card_w = 290.0_f32;
                let card_h = 260.0_f32;
                let lx: f32 = (sp.x - bounds.origin.x).into();
                let ly: f32 = (sp.y - bounds.origin.y).into();
                let left = (lx + 16.0).clamp(8.0, (bw - card_w - 8.0).max(8.0));
                let top = (ly - 24.0).clamp(8.0, (bh - card_h - 8.0).max(8.0));

                let target_desc = format_review_target(circuit, &rpin.target);
                let is_open = rpin.status == ReviewStatus::Open;
                let owner_lbl = match rpin.owner {
                    ReviewOwner::Human => "Human",
                    ReviewOwner::Agent => "Agent",
                };

                let mut comment_divs = Vec::new();
                for c in &rpin.comments {
                    comment_divs.push(
                        v_flex()
                            .gap_0p5()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(border)
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(muted)
                                    .child(c.author.clone()),
                            )
                            .child(div().text_xs().child(c.body.clone())),
                    );
                }

                Some(
                    v_flex()
                        .id("canvas-rpin-popover")
                        .occlude()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(card_w))
                        .max_h(px(card_h))
                        .p_3()
                        .gap_2()
                        .rounded_lg()
                        .bg(bg)
                        .text_color(fg)
                        .border_1()
                        .border_color(border)
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_mouse_move(|_, _, cx| cx.stop_propagation())
                        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .on_pinch(|_, _, cx| cx.stop_propagation())
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .child(Badge::new().child(owner_lbl))
                                        .child(Badge::new().child(if is_open {
                                            "Open"
                                        } else {
                                            "Resolved"
                                        })),
                                )
                                .child(
                                    Button::new("close-rpin-pop")
                                        .icon(IconName::X)
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.overlay = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(div().text_sm().font_semibold().child(rpin.title.clone()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(format!("Target: {target_desc}")),
                        )
                        .child(
                            v_flex()
                                .id("rpin-pop-comments")
                                .gap_1()
                                .max_h(px(110.0))
                                .overflow_y_scroll()
                                .children(comment_divs),
                        )
                        .child(
                            h_flex()
                                .justify_end()
                                .pt_1()
                                .border_t_1()
                                .border_color(border)
                                .child(
                                    Button::new("pop-toggle-resolve")
                                        .label(if is_open {
                                            "Resolve Pin"
                                        } else {
                                            "Reopen Pin"
                                        })
                                        .xsmall()
                                        .when(is_open, |b| b.primary())
                                        .when(!is_open, |b| b.outline())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.doc.update(cx, |d, cx| {
                                                let _ = d.session.apply_batch(
                                                    None,
                                                    Some(if is_open {
                                                        "Resolve review pin".to_string()
                                                    } else {
                                                        "Reopen review pin".to_string()
                                                    }),
                                                    &[MutationOp::ResolveReviewPin {
                                                        id: rpin_id.to_string(),
                                                        resolved: is_open,
                                                    }],
                                                );
                                                cx.notify();
                                            });
                                            cx.notify();
                                        })),
                                ),
                        )
                        .into_any_element(),
                )
            }
            ActiveOverlay::NewReviewPin {
                world_pos,
                target,
                target_label,
            } => {
                let sp = self.camera.world_to_screen(
                    bounds,
                    world_pos.x as f32 * LAYOUT_SPREAD,
                    world_pos.y as f32 * LAYOUT_SPREAD,
                );
                let card_w = 290.0_f32;
                let card_h = 220.0_f32;
                let lx: f32 = (sp.x - bounds.origin.x).into();
                let ly: f32 = (sp.y - bounds.origin.y).into();
                let left = (lx + 14.0).clamp(8.0, (bw - card_w - 8.0).max(8.0));
                let top = (ly - 20.0).clamp(8.0, (bh - card_h - 8.0).max(8.0));

                Some(
                    v_flex()
                        .id("canvas-new-rpin-popover")
                        .occlude()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(card_w))
                        .p_3()
                        .gap_2()
                        .rounded_lg()
                        .bg(bg)
                        .text_color(fg)
                        .border_1()
                        .border_color(border)
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_mouse_move(|_, _, cx| cx.stop_propagation())
                        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .on_pinch(|_, _, cx| cx.stop_propagation())
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_semibold()
                                        .child("Drop Human Review Pin"),
                                )
                                .child(
                                    Button::new("close-new-rpin-pop")
                                        .icon(IconName::X)
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.overlay = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div().text_xs().text_color(muted).child(format!(
                                "Target: {target_label}  @ ({:.0}, {:.0})",
                                world_pos.x, world_pos.y
                            )),
                        )
                        .child(Input::new(&self.new_pin_title_input).xsmall())
                        .child(Input::new(&self.new_pin_body_input).xsmall())
                        .child(
                            h_flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    Button::new("cancel-new-rpin")
                                        .label("Cancel")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.overlay = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("create-new-rpin")
                                        .label("Create Pin")
                                        .xsmall()
                                        .primary()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let title = this
                                                .new_pin_title_input
                                                .read(cx)
                                                .value()
                                                .trim()
                                                .to_string();
                                            let body = this
                                                .new_pin_body_input
                                                .read(cx)
                                                .value()
                                                .trim()
                                                .to_string();
                                            let final_title = if title.is_empty() {
                                                format!("Review {target_label}")
                                            } else {
                                                title
                                            };
                                            let final_body = if body.is_empty() {
                                                "Dropped from Hybrid Canvas".to_string()
                                            } else {
                                                body
                                            };
                                            let created = this.doc.update(cx, |d, cx| {
                                                d.add_review_pin_at(
                                                    target.clone(),
                                                    ReviewOwner::Human,
                                                    "human".to_string(),
                                                    final_title,
                                                    final_body,
                                                    Some(world_pos),
                                                    cx,
                                                )
                                            });
                                            if let Ok(pin_id) = created {
                                                this.overlay =
                                                    Some(ActiveOverlay::ReviewPin(pin_id));
                                                this.wb.update(cx, |wb, cx| {
                                                    wb.select(Selection::ReviewPin(pin_id), cx);
                                                });
                                                this.focus_handle.focus(window, cx);
                                            }
                                            cx.notify();
                                        })),
                                ),
                        )
                        .into_any_element(),
                )
            }
        }
    }
}

impl EventEmitter<PanelEvent> for HybridCanvasPanel {}

impl Focusable for HybridCanvasPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for HybridCanvasPanel {
    fn panel_name(&self) -> &'static str {
        "HybridCanvasPanel"
    }

    fn closable(&self, _cx: &App) -> bool {
        false
    }
}

impl Panel for HybridCanvasPanel {
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_1p5()
            .items_center()
            .child(Icon::new(IconName::Compass).xsmall())
            .child("Sheet Canvas")
    }
}

impl Render for HybridCanvasPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.did_initial_fit && self.last_bounds.get().is_some() {
            self.fit_to_circuit(cx);
        }

        let theme = cx.theme();
        let bg = theme.background;
        let border = theme.border;
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let primary = theme.primary;
        let is_dark = theme.mode.is_dark();

        let zoom_pct = (self.camera.zoom * 100.0).round() as i32;
        let space_pan = self.space_pan_mode;
        let drop_pin = self.drop_pin_mode;

        // Snapshot render inputs for the canvas paint closure
        let (circuit, layout, erc_diags) = {
            let doc_ref = self.doc.read(cx);
            (
                doc_ref.session.circuit.clone(),
                doc_ref.session.layout.clone(),
                doc_ref.session.erc(),
            )
        };
        let routed_nets = self.get_or_compute_routes(&circuit, &layout);
        let selection = self.wb.read(cx).selection.clone();
        let hovered = self.hovered.clone();
        let camera = self.camera;
        let bounds_cell = self.last_bounds.clone();
        let ki_cache = self.ki_cache.clone();
        let loaded_kicad_count = self.ki_cache.loaded_symbols;
        let font = window.text_style().font();

        let overlay_el = self
            .last_bounds
            .get()
            .and_then(|b| self.render_overlay(b, window, cx));

        v_flex()
            .size_full()
            .bg(bg)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let mods = event.keystroke.modifiers;
                if mods.platform || mods.control {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "space" => {
                        if !this.space_pan_mode {
                            this.space_pan_mode = true;
                            cx.notify();
                        }
                    }
                    "r" => {
                        this.rotate_selected_unit(cx);
                    }
                    "=" | "+" => {
                        this.zoom_by(1.22, None);
                        cx.notify();
                    }
                    "-" => {
                        this.zoom_by(0.82, None);
                        cx.notify();
                    }
                    "0" | "f" => {
                        this.fit_to_circuit(cx);
                        cx.notify();
                    }
                    _ => {}
                }
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                if event.keystroke.key == "space" && this.space_pan_mode {
                    this.space_pan_mode = false;
                    cx.notify();
                }
            }))
            // Canvas mini-toolbar
            .child(
                h_flex()
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .border_b_1()
                    .border_color(border)
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(
                                Button::new("canvas-fit")
                                    .label("Fit")
                                    .icon(IconName::Maximize2)
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.fit_to_circuit(cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("canvas-zoom-out")
                                    .label("-")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.zoom_by(0.85, None);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .min_w(px(40.0))
                                    .text_center()
                                    .child(format!("{zoom_pct}%")),
                            )
                            .child(
                                Button::new("canvas-zoom-in")
                                    .label("+")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.zoom_by(1.18, None);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("canvas-pan-mode")
                                    .label(if space_pan { "Pan: ON" } else { "Pan" })
                                    .icon(IconName::Move)
                                    .xsmall()
                                    .when(space_pan, |b| b.primary())
                                    .when(!space_pan, |b| b.ghost())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.space_pan_mode = !this.space_pan_mode;
                                        if this.space_pan_mode {
                                            this.drop_pin_mode = false;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("canvas-rotate")
                                    .label("Rotate (R)")
                                    .icon(IconName::RotateCw)
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.rotate_selected_unit(cx);
                                    })),
                            )
                            .child(
                                Button::new("canvas-drop-pin")
                                    .label(if drop_pin {
                                        "Click Canvas to Drop Pin..."
                                    } else {
                                        "Drop Review Pin"
                                    })
                                    .icon(IconName::MessageSquare)
                                    .xsmall()
                                    .when(drop_pin, |b| b.primary())
                                    .when(!drop_pin, |b| b.outline())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.drop_pin_mode = !this.drop_pin_mode;
                                        if this.drop_pin_mode {
                                            this.space_pan_mode = false;
                                            this.overlay = None;
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(Badge::new().child(if loaded_kicad_count > 0 {
                                format!("KiCad 10 Symbols ({loaded_kicad_count})")
                            } else {
                                "Fallback Symbols".to_string()
                            }))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Scroll: Pan • Cmd+Scroll: Zoom • Drag Unit • Click Pin: Wire"),
                            ),
                    ),
            )
            // Main interactive canvas + floating occlusion-aware popovers
            .child(
                div()
                    .id("hybrid-canvas-viewport")
                    .relative()
                    .flex_1()
                    .size_full()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
                    .on_scroll(cx.listener(Self::on_scroll_wheel))
                    .on_pinch(cx.listener(Self::on_pinch))
                    .child(
                        canvas(
                            move |bounds, _window, _cx| {
                                bounds_cell.set(Some(bounds));
                            },
                            move |bounds, _state, window, cx| {
                                window.with_content_mask(
                                    Some(ContentMask { bounds }),
                                    |window| {
                                        paint_sheet(
                                            bounds,
                                            camera,
                                            &circuit,
                                            &layout,
                                            &ki_cache,
                                            &routed_nets,
                                            &erc_diags,
                                            &selection,
                                            &hovered,
                                            &font,
                                            is_dark,
                                            fg,
                                            muted,
                                            primary,
                                            window,
                                            cx,
                                        );
                                    },
                                );
                            },
                        )
                        .size_full(),
                    )
                    .when_some(overlay_el, |d, ov| d.child(ov)),
            )
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_sheet(
    bounds: Bounds<Pixels>,
    camera: Camera,
    circuit: &Circuit,
    layout: &SheetLayout,
    ki_cache: &KiSymbolCache,
    routed_nets: &[RoutedNet],
    erc_diags: &[ErcDiagnostic],
    selection: &Selection,
    hovered: &Option<HoverTarget>,
    font: &Font,
    is_dark: bool,
    fg: Hsla,
    muted: Hsla,
    primary: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    // Authentic KiCad schematic paper / dark canvas background
    let canvas_bg = if is_dark {
        hsla(0.61, 0.16, 0.12, 1.0)
    } else {
        hsla(0.12, 0.20, 0.98, 1.0)
    };
    window.paint_quad(fill(bounds, canvas_bg));

    let units = build_unit_geoms(circuit, layout, ki_cache);
    let rpins = build_review_pin_geoms(circuit, layout, &units);

    // Determine highlighted Net (from Selection or Hover)
    let highlighted_net_id: Option<Uuid> = match selection {
        Selection::Net(id) => Some(*id),
        Selection::Pin {
            unit_id,
            pin_number,
            ..
        } => units
            .iter()
            .find(|u| u.unit_id == *unit_id)
            .and_then(|u| u.pins.iter().find(|p| p.pin_number == *pin_number))
            .and_then(|p| match p.state {
                PinState::Connected { net_id } => Some(net_id),
                _ => None,
            }),
        _ => match hovered {
            Some(HoverTarget::Pin {
                unit_id,
                pin_number,
                ..
            }) => units
                .iter()
                .find(|u| u.unit_id == *unit_id)
                .and_then(|u| u.pins.iter().find(|p| p.pin_number == *pin_number))
                .and_then(|p| match p.state {
                    PinState::Connected { net_id } => Some(net_id),
                    _ => None,
                }),
            _ => None,
        },
    };

    // Index active ERC issues by pin key ("REF:PIN") and net id
    let mut erc_pin_keys: HashMap<String, ErcSeverity> = HashMap::new();
    let mut erc_net_ids: HashMap<Uuid, ErcSeverity> = HashMap::new();
    for d in erc_diags {
        if d.waived {
            continue;
        }
        let parts: Vec<&str> = d.key.split(':').collect();
        if parts.len() == 3 && matches!(parts[0], "FLOATING_PIN" | "DANGLING_NET_REF") {
            erc_pin_keys.insert(format!("{}:{}", parts[1], parts[2]), d.severity);
        }
        if let Some(tid) = d.target_id {
            erc_net_ids.insert(tid, d.severity);
        }
    }

    // 1. Background grid via paint_quad (zero path tessellation)
    let grid_step = if camera.zoom < 0.55 { 40.0 } else { 20.0 };
    let (wmin_x, wmin_y) = camera.screen_to_world(bounds, bounds.origin);
    let (wmax_x, wmax_y) = camera.screen_to_world(
        bounds,
        point(
            bounds.origin.x + bounds.size.width,
            bounds.origin.y + bounds.size.height,
        ),
    );
    let dot_color = if is_dark {
        hsla(0.0, 0.0, 1.0, 0.08)
    } else {
        hsla(0.0, 0.0, 0.0, 0.09)
    };
    let start_gx = (wmin_x / grid_step).floor() as i32;
    let end_gx = (wmax_x / grid_step).ceil() as i32;
    let start_gy = (wmin_y / grid_step).floor() as i32;
    let end_gy = (wmax_y / grid_step).ceil() as i32;
    if (end_gx - start_gx) * (end_gy - start_gy) < 6000 {
        for gx in start_gx..=end_gx {
            for gy in start_gy..=end_gy {
                let sp = camera.world_to_screen(bounds, gx as f32 * grid_step, gy as f32 * grid_step);
                window.paint_quad(fill(
                    Bounds::new(sp, size(px(1.5), px(1.5))),
                    dot_color,
                ));
            }
        }
    }

    // 2. Functional Block regions
    let block_palette = [
        hsla(0.58, 0.55, 0.50, 0.07),
        hsla(0.38, 0.55, 0.45, 0.07),
        hsla(0.78, 0.50, 0.55, 0.07),
        hsla(0.10, 0.65, 0.50, 0.07),
        hsla(0.00, 0.00, 0.55, 0.07),
    ];
    for (idx, block) in circuit.blocks.iter().enumerate() {
        if let Some((x0, y0, x1, y1)) = block_bounds(block.id, &units) {
            let p0 = camera.world_to_screen(bounds, x0, y0);
            let p1 = camera.world_to_screen(bounds, x1, y1);
            let rect = Bounds::from_corners(p0, p1);
            let is_sel = matches!(selection, Selection::Block(id) if *id == block.id);
            let fill_col = block_palette[idx % block_palette.len()];
            let border_col = if is_sel {
                primary
            } else if is_dark {
                hsla(0.0, 0.0, 1.0, 0.14)
            } else {
                hsla(0.0, 0.0, 0.0, 0.14)
            };
            window.paint_quad(PaintQuad {
                bounds: rect,
                corner_radii: Corners::all(px(8.0 * camera.zoom.clamp(0.6, 1.4))),
                background: fill_col.into(),
                border_widths: Edges::all(px(if is_sel { 2.0 } else { 1.0 })),
                border_color: border_col,
                border_style: BorderStyle::Solid,
            });
            paint_label(
                &block.name.to_uppercase(),
                point(p0.x + px(8.0), p0.y + px(5.0)),
                (10.5 * camera.zoom).clamp(8.5, 14.0),
                if is_sel { primary } else { muted },
                font,
                window,
                cx,
            );
        }
    }

    // 3. Obstacle-avoiding orthogonal A* signal wires + KiCad junction dots + local net labels
    let net_map: HashMap<Uuid, &circuit_core::Net> =
        circuit.nets.iter().map(|n| (n.id, n)).collect();
    let label_bg = if is_dark {
        hsla(0.61, 0.18, 0.14, 0.94)
    } else {
        hsla(0.12, 0.25, 0.98, 0.96)
    };

    for rnet in routed_nets {
        let is_hl = highlighted_net_id == Some(rnet.net_id);
        let wire_col = if is_hl {
            hsla(0.13, 0.95, 0.54, 1.0)
        } else if is_dark {
            hsla(0.39, 0.65, 0.54, 0.92)
        } else {
            hsla(0.35, 0.95, 0.26, 0.94)
        };
        let thickness = if is_hl {
            (2.8 * camera.zoom).clamp(2.0, 5.0)
        } else {
            (1.6 * camera.zoom).clamp(1.2, 3.0)
        };

        for &((x0, y0), (x1, y1)) in &rnet.segments {
            paint_manhattan_segment(bounds, camera, x0, y0, x1, y1, thickness, wire_col, window);
        }

        for &(jx, jy) in &rnet.junctions {
            let sp = camera.world_to_screen(bounds, jx, jy);
            paint_filled_circle(sp, (3.2 * camera.zoom).clamp(2.4, 5.2), wire_col, window);
        }

        // Local KiCad net-label flags (for TestPoints & very long cross-block jumps)
        for &(wx, wy, dx, dy) in &rnet.local_labels {
            let ex = wx + dx * 10.0;
            let ey = wy + dy * 10.0;
            paint_manhattan_segment(bounds, camera, wx, wy, ex, ey, thickness, wire_col, window);
            let sp = camera.world_to_screen(bounds, ex, ey);
            let fs = (8.0 * camera.zoom).clamp(7.0, 10.5);
            let est_w = rnet.net_name.len() as f32 * fs * 0.6 + 8.0;
            let pos = if dx < -0.5 {
                point(sp.x - px(est_w + 2.0), sp.y - px(fs * 0.6))
            } else if dx > 0.5 {
                point(sp.x + px(4.0), sp.y - px(fs * 0.6))
            } else if dy < -0.5 {
                point(sp.x - px(est_w * 0.45), sp.y - px(fs + 6.0))
            } else {
                point(sp.x - px(est_w * 0.45), sp.y + px(4.0))
            };
            paint_pill_label(
                &rnet.net_name,
                pos,
                fs,
                wire_col,
                label_bg,
                font,
                window,
                cx,
            );
        }

        // Paint net name pill ONLY when highlighted (hovered/selected) or zoomed way in
        if (is_hl || camera.zoom >= 1.75)
            && let Some((mx, my)) = rnet.label_anchor
        {
            let sp = camera.world_to_screen(bounds, mx, my);
            paint_pill_label(
                &rnet.net_name,
                point(sp.x + px(4.0), sp.y - px(12.0)),
                (9.0 * camera.zoom).clamp(8.5, 11.5),
                wire_col,
                label_bg,
                font,
                window,
                cx,
            );
        }
    }

    // 4. Units, KiCad 10 Vector Symbols, Pins, Real KiCad Power Symbols, and ERC badges
    // Authentic KiCad Eeschema palette: maroon #840000 outlines + pale cream #FFFFC2 fills in Light mode
    let sym_bg = if is_dark {
        hsla(0.61, 0.16, 0.18, 0.96)
    } else {
        hsla(0.16, 0.95, 0.89, 0.96)
    };
    let sym_stroke = if is_dark {
        hsla(0.09, 0.72, 0.66, 1.0)
    } else {
        hsla(0.0, 0.95, 0.27, 1.0)
    };
    let refdes_col = if is_dark {
        fg
    } else {
        hsla(0.0, 0.85, 0.30, 1.0)
    };
    let value_col = if is_dark {
        hsla(0.58, 0.72, 0.72, 0.92)
    } else {
        hsla(0.66, 0.85, 0.32, 0.92)
    };

    for u in &units {
        // Frustum cull
        let sp0 = camera.world_to_screen(bounds, u.cx - u.half_w - 50.0, u.cy - u.half_h - 50.0);
        let sp1 = camera.world_to_screen(bounds, u.cx + u.half_w + 50.0, u.cy + u.half_h + 50.0);
        if sp1.x < bounds.origin.x
            || sp0.x > bounds.origin.x + bounds.size.width
            || sp1.y < bounds.origin.y
            || sp0.y > bounds.origin.y + bounds.size.height
        {
            continue;
        }

        let is_selected = match selection {
            Selection::Unit { unit_id, .. } => *unit_id == u.unit_id,
            Selection::Component(cid) => *cid == u.component_id,
            Selection::Pin { unit_id, .. } => *unit_id == u.unit_id,
            _ => false,
        };
        let is_hovered = matches!(
            hovered,
            Some(HoverTarget::Unit { unit_id, .. }) if *unit_id == u.unit_id
        );

        let stroke_col = if is_selected {
            primary
        } else if is_hovered {
            hsla(0.13, 0.90, 0.60, 1.0)
        } else if u.bucket == AssemblyBucket::Dnp {
            muted
        } else {
            sym_stroke
        };

        paint_unit_symbol(
            bounds,
            camera,
            u,
            ki_cache.units.get(&(u.symbol_id.clone(), u.unit_number)),
            sym_bg,
            stroke_col,
            is_selected,
            is_dark,
            window,
        );

        // Unit refdes & value labels (KiCad maroon refdes + navy value)
        let top_pt = camera.world_to_screen(bounds, u.cx - u.half_w, u.cy - u.half_h - 11.0);
        paint_label(
            &u.label,
            top_pt,
            (9.5 * camera.zoom).clamp(8.0, 13.0),
            if is_selected { primary } else { refdes_col },
            font,
            window,
            cx,
        );
        if is_selected || is_hovered || camera.zoom >= 0.95 {
            let bot_pt = camera.world_to_screen(bounds, u.cx - u.half_w, u.cy + u.half_h + 2.0);
            paint_label(
                &u.value,
                bot_pt,
                (8.2 * camera.zoom).clamp(7.0, 10.8),
                value_col,
                font,
                window,
                cx,
            );
        }

        // Pins
        for p in &u.pins {
            let p_screen = camera.world_to_screen(bounds, p.wx, p.wy);
            let s_screen = camera.world_to_screen(bounds, p.stub_x, p.stub_y);

            // Pin lead stub
            paint_manhattan_segment(
                bounds,
                camera,
                p.stub_x,
                p.stub_y,
                p.wx,
                p.wy,
                (1.5 * camera.zoom).clamp(1.0, 2.6),
                stroke_col,
                window,
            );

            let pin_sel = matches!(
                selection,
                Selection::Pin { unit_id, pin_number, .. }
                    if *unit_id == p.unit_id && *pin_number == p.pin_number
            );
            let pin_hov = matches!(
                hovered,
                Some(HoverTarget::Pin { unit_id, pin_number, .. })
                    if *unit_id == p.unit_id && *pin_number == p.pin_number
            );
            let pin_erc = erc_pin_keys.get(&format!("{}:{}", u.refdes, p.pin_number));
            let net_erc = match p.state {
                PinState::Connected { net_id } => erc_net_ids.get(&net_id),
                _ => None,
            };

            let pin_col = if pin_sel || pin_hov {
                hsla(0.13, 0.95, 0.58, 1.0)
            } else {
                match p.state {
                    PinState::Connected { .. } => hsla(0.39, 0.70, 0.50, 1.0),
                    PinState::Floating => hsla(0.0, 0.85, 0.58, 1.0),
                    PinState::NoConnect => muted,
                }
            };
            let radius = if pin_sel || pin_hov {
                (4.2 * camera.zoom).clamp(3.2, 6.5)
            } else {
                (2.3 * camera.zoom).clamp(1.8, 4.0)
            };
            paint_filled_circle(p_screen, radius, pin_col, window);

            // Real KiCad Power Symbol (GND / +12V / -12V) or compact rail flag placed cleanly OUTSIDE pin
            if let PinState::Connected { net_id } = p.state
                && let Some(net) = net_map.get(&net_id)
                && (net.is_power_rail
                    || net.name.contains("12V")
                    || net.name.eq_ignore_ascii_case("GND"))
            {
                let is_hl = highlighted_net_id == Some(net_id);
                let rail_col = if is_hl {
                    hsla(0.13, 0.95, 0.58, 1.0)
                } else if net.name.starts_with('+') {
                    hsla(0.0, 0.85, 0.42, 0.95)
                } else if net.name.starts_with('-') {
                    hsla(0.60, 0.80, 0.48, 0.95)
                } else {
                    hsla(0.38, 0.65, 0.34, 0.92)
                };

                // Render authentic KiCad power:GND / power:+12V / power:-12V geometry if available
                let pwr_key = if net.name.eq_ignore_ascii_case("GND") {
                    Some("GND")
                } else if net.name == "+12V" {
                    Some("+12V")
                } else if net.name == "-12V" {
                    Some("-12V")
                } else {
                    None
                };
                if let Some(key) = pwr_key
                    && let Some(ki_pwr) = ki_cache.power.get(key)
                {
                    paint_ki_graphics(
                        bounds,
                        camera,
                        p.wx,
                        p.wy,
                        0.0,
                        KICAD_MM_TO_WORLD * 0.85,
                        &ki_pwr.graphics,
                        sym_bg,
                        rail_col,
                        1.15,
                        window,
                    );
                }

                // Show text label for non-GND rails, or GND when hovered/selected
                let show_text = !net.name.eq_ignore_ascii_case("GND")
                    || is_hl
                    || pin_sel
                    || pin_hov;
                if show_text {
                    let short_lbl: &str = if is_hl || pin_sel || pin_hov || camera.zoom >= 1.25 {
                        net.name.as_str()
                    } else if net.name == "+12V" || net.name == "-12V" || net.name == "GND" {
                        net.name.as_str()
                    } else if net.name.starts_with('+') {
                        "+12*"
                    } else {
                        "-12*"
                    };
                    let dx_dir = p.wx - p.stub_x;
                    let dy_dir = p.wy - p.stub_y;
                    let fs = (7.8 * camera.zoom).clamp(7.0, 10.5);
                    let est_w = short_lbl.len() as f32 * fs * 0.58;
                    let offset = if pwr_key.is_some() { 11.0 * camera.zoom } else { 4.0 };
                    let lbl_pos = if dx_dir < -0.5 {
                        point(p_screen.x - px(est_w + 5.0), p_screen.y - px(fs * 0.55))
                    } else if dx_dir > 0.5 {
                        point(p_screen.x + px(5.0), p_screen.y - px(fs * 0.55))
                    } else if dy_dir < -0.5 {
                        point(p_screen.x - px(est_w * 0.5), p_screen.y - px(fs + offset))
                    } else {
                        point(p_screen.x - px(est_w * 0.5), p_screen.y + px(offset))
                    };
                    paint_label(short_lbl, lbl_pos, fs, rail_col, font, window, cx);
                }
            }

            // Pin number ONLY when hovered/selected or zoomed way in
            if pin_sel || pin_hov || is_selected || is_hovered || camera.zoom >= 1.55 {
                let mid_x = (p_screen.x + s_screen.x) * 0.5;
                let mid_y = (p_screen.y + s_screen.y) * 0.5;
                paint_label(
                    &p.pin_number,
                    point(mid_x - px(2.5), mid_y - px(8.5)),
                    (7.5 * camera.zoom).clamp(6.8, 10.0),
                    muted,
                    font,
                    window,
                    cx,
                );
            }

            // ERC badge on offending pin or undriven power rail
            if let Some(sev) = pin_erc.or(net_erc) {
                let badge_col = match sev {
                    ErcSeverity::Error => hsla(0.0, 0.85, 0.55, 1.0),
                    ErcSeverity::Warning => hsla(0.10, 0.90, 0.52, 1.0),
                    ErcSeverity::Info => hsla(0.58, 0.80, 0.55, 1.0),
                };
                let bpos = point(p_screen.x - px(8.0), p_screen.y - px(12.0));
                paint_filled_circle(bpos, (5.2 * camera.zoom).clamp(4.0, 7.5), badge_col, window);
                paint_label(
                    "!",
                    point(bpos.x - px(2.0), bpos.y - px(5.5)),
                    (8.5 * camera.zoom).clamp(7.5, 11.0),
                    hsla(0.0, 0.0, 1.0, 1.0),
                    font,
                    window,
                    cx,
                );
            }
        }
    }

    // 5. Review Pin markers (top layer)
    for rp in &rpins {
        let sp = camera.world_to_screen(bounds, rp.wx, rp.wy);
        let is_sel = matches!(selection, Selection::ReviewPin(id) if *id == rp.id);
        let is_hov = matches!(hovered, Some(HoverTarget::ReviewPin(id)) if *id == rp.id);
        let base_col = match (rp.owner, rp.status) {
            (ReviewOwner::Human, ReviewStatus::Open) => hsla(0.11, 0.92, 0.54, 1.0),
            (ReviewOwner::Agent, ReviewStatus::Open) => hsla(0.76, 0.82, 0.62, 1.0),
            (_, ReviewStatus::Resolved) => hsla(0.39, 0.50, 0.45, 0.65),
        };
        let r = if is_sel || is_hov {
            (10.5 * camera.zoom).clamp(8.0, 15.0)
        } else {
            (8.0 * camera.zoom).clamp(6.5, 12.0)
        };
        if is_sel || is_hov {
            paint_filled_circle(sp, r + 3.0, hsla(0.0, 0.0, 1.0, 0.35), window);
        }
        paint_filled_circle(sp, r, base_col, window);
        let glyph = match (rp.owner, rp.status) {
            (_, ReviewStatus::Resolved) => "✓",
            (ReviewOwner::Human, ReviewStatus::Open) => "H",
            (ReviewOwner::Agent, ReviewStatus::Open) => "A",
        };
        paint_label(
            glyph,
            point(sp.x - px(3.5), sp.y - px(5.5)),
            (9.5 * camera.zoom).clamp(8.0, 12.5),
            hsla(0.0, 0.0, 1.0, 1.0),
            font,
            window,
            cx,
        );
        if is_sel || is_hov {
            paint_pill_label(
                &rp.title,
                point(sp.x + px(r + 5.0), sp.y - px(7.0)),
                (9.5 * camera.zoom).clamp(8.5, 12.0),
                base_col,
                if is_dark {
                    hsla(0.0, 0.0, 0.10, 0.92)
                } else {
                    hsla(0.0, 0.0, 1.0, 0.95)
                },
                font,
                window,
                cx,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_unit_symbol(
    bounds: Bounds<Pixels>,
    camera: Camera,
    u: &UnitGeom,
    ki_unit: Option<&KiUnitGraphics>,
    fill_col: Hsla,
    stroke_col: Hsla,
    is_selected: bool,
    is_dark: bool,
    window: &mut Window,
) {
    // Primary path: render authentic KiCad 10 `.kicad_sym` vector primitives!
    if let Some(ki) = ki_unit
        && !ki.graphics.is_empty()
    {
        let width_mul = if is_selected { 1.7 } else { 1.15 };
        paint_ki_graphics(
            bounds,
            camera,
            u.cx,
            u.cy,
            u.rotation_deg,
            KICAD_MM_TO_WORLD,
            &ki.graphics,
            fill_col,
            stroke_col,
            width_mul,
            window,
        );
        if is_selected {
            let p0 = camera.world_to_screen(bounds, u.cx - u.half_w - 3.0, u.cy - u.half_h - 3.0);
            let p1 = camera.world_to_screen(bounds, u.cx + u.half_w + 3.0, u.cy + u.half_h + 3.0);
            window.paint_quad(PaintQuad {
                bounds: Bounds::from_corners(p0, p1),
                corner_radii: Corners::all(px(3.0)),
                background: hsla(0.0, 0.0, 0.0, 0.0).into(),
                border_widths: Edges::all(px(1.5)),
                border_color: stroke_col.opacity(0.65),
                border_style: BorderStyle::Solid,
            });
        }
        return;
    }

    // Fallback when KiCad symbol libraries are unavailable (or U1E power-only unit with no body graphics)
    let sw = (if is_selected { 2.4 } else { 1.5 } * camera.zoom).clamp(1.2, 3.5);
    let p0 = camera.world_to_screen(bounds, u.cx - u.half_w, u.cy - u.half_h);
    let p1 = camera.world_to_screen(bounds, u.cx + u.half_w, u.cy + u.half_h);
    let rect = Bounds::from_corners(p0, p1);
    let box_bg = if u.symbol_id.contains("TL074") && u.unit_number == 5 {
        if is_dark {
            hsla(0.08, 0.35, 0.18, 0.95)
        } else {
            hsla(0.16, 0.95, 0.89, 0.96)
        }
    } else {
        fill_col
    };
    window.paint_quad(PaintQuad {
        bounds: rect,
        corner_radii: Corners::all(px(3.0 * camera.zoom.clamp(0.6, 1.4))),
        background: box_bg.into(),
        border_widths: Edges::all(px(sw)),
        border_color: stroke_col,
        border_style: BorderStyle::Solid,
    });
}

fn ki_to_world(cx: f32, cy: f32, rot_deg: f32, scale: f32, kx: f32, ky: f32) -> (f32, f32) {
    let rad = rot_deg.to_radians();
    let (s, c) = rad.sin_cos();
    let rx = kx * c - ky * s;
    let ry = kx * s + ky * c;
    // KiCad symbol +Y is up; screen/world +Y is down.
    (cx + rx * scale, cy - ry * scale)
}

#[allow(clippy::too_many_arguments)]
fn paint_ki_graphics(
    bounds: Bounds<Pixels>,
    camera: Camera,
    cx: f32,
    cy: f32,
    rot_deg: f32,
    scale: f32,
    graphics: &[KiGraphic],
    fill_col: Hsla,
    stroke_col: Hsla,
    width_mul: f32,
    window: &mut Window,
) {
    for g in graphics {
        match g {
            KiGraphic::Polyline { pts, width, fill } => {
                if pts.len() < 2 {
                    continue;
                }
                let screen_pts: Vec<Point<Pixels>> = pts
                    .iter()
                    .map(|&(kx, ky)| {
                        let (wx, wy) = ki_to_world(cx, cy, rot_deg, scale, kx, ky);
                        camera.world_to_screen(bounds, wx, wy)
                    })
                    .collect();

                if *fill != FillKind::None && screen_pts.len() >= 3 {
                    let fcol = if *fill == FillKind::Outline {
                        stroke_col
                    } else {
                        fill_col
                    };
                    let mut pb = PathBuilder::fill();
                    pb.move_to(screen_pts[0]);
                    for &pt in &screen_pts[1..] {
                        pb.line_to(pt);
                    }
                    pb.close();
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, fcol);
                    }
                }

                let sw = (*width * scale * camera.zoom * width_mul).clamp(1.1, 3.6);
                let mut pb = PathBuilder::stroke(px(sw));
                pb.move_to(screen_pts[0]);
                for &pt in &screen_pts[1..] {
                    pb.line_to(pt);
                }
                if let Ok(path) = pb.build() {
                    window.paint_path(path, stroke_col);
                }
            }
            KiGraphic::Rectangle {
                x0,
                y0,
                x1,
                y1,
                width,
                fill,
            } => {
                let corners_ki = [(*x0, *y0), (*x1, *y0), (*x1, *y1), (*x0, *y1)];
                let spts: Vec<Point<Pixels>> = corners_ki
                    .iter()
                    .map(|&(kx, ky)| {
                        let (wx, wy) = ki_to_world(cx, cy, rot_deg, scale, kx, ky);
                        camera.world_to_screen(bounds, wx, wy)
                    })
                    .collect();
                if *fill != FillKind::None {
                    let fcol = if *fill == FillKind::Outline {
                        stroke_col
                    } else {
                        fill_col
                    };
                    let mut pb = PathBuilder::fill();
                    pb.move_to(spts[0]);
                    for &pt in &spts[1..] {
                        pb.line_to(pt);
                    }
                    pb.close();
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, fcol);
                    }
                }
                let sw = (*width * scale * camera.zoom * width_mul).clamp(1.1, 3.6);
                let mut pb = PathBuilder::stroke(px(sw));
                pb.move_to(spts[0]);
                for &pt in &spts[1..] {
                    pb.line_to(pt);
                }
                pb.line_to(spts[0]);
                if let Ok(path) = pb.build() {
                    window.paint_path(path, stroke_col);
                }
            }
            KiGraphic::Circle {
                cx: kx,
                cy: ky,
                radius,
                width,
                fill,
            } => {
                let (wx, wy) = ki_to_world(cx, cy, rot_deg, scale, *kx, *ky);
                let sp = camera.world_to_screen(bounds, wx, wy);
                let r = (*radius * scale * camera.zoom).max(1.5);
                if *fill != FillKind::None {
                    let fcol = if *fill == FillKind::Outline {
                        stroke_col
                    } else {
                        fill_col
                    };
                    paint_filled_circle(sp, r, fcol, window);
                }
                let sw = (*width * scale * camera.zoom * width_mul).clamp(1.1, 3.6);
                paint_stroked_circle(sp, r, sw, stroke_col, window);
            }
            KiGraphic::Arc {
                start,
                mid,
                end,
                width,
                fill: _,
            } => {
                let arc_pts = sample_3pt_arc(*start, *mid, *end, 12);
                let spts: Vec<Point<Pixels>> = arc_pts
                    .iter()
                    .map(|&(kx, ky)| {
                        let (wx, wy) = ki_to_world(cx, cy, rot_deg, scale, kx, ky);
                        camera.world_to_screen(bounds, wx, wy)
                    })
                    .collect();
                if spts.len() >= 2 {
                    let sw = (*width * scale * camera.zoom * width_mul).clamp(1.1, 3.6);
                    let mut pb = PathBuilder::stroke(px(sw));
                    pb.move_to(spts[0]);
                    for &pt in &spts[1..] {
                        pb.line_to(pt);
                    }
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, stroke_col);
                    }
                }
            }
        }
    }
}

/// Sample a KiCad 3-point circular arc `(start, mid, end)` into `segs` polyline points.
fn sample_3pt_arc(
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    segs: usize,
) -> Vec<(f32, f32)> {
    let (x1, y1) = p1;
    let (x2, y2) = p2;
    let (x3, y3) = p3;
    let d = 2.0 * (x1 * (y2 - y3) + x2 * (y3 - y1) + x3 * (y1 - y2));
    if d.abs() < 1e-5 {
        return vec![p1, p2, p3];
    }
    let ux = ((x1 * x1 + y1 * y1) * (y2 - y3)
        + (x2 * x2 + y2 * y2) * (y3 - y1)
        + (x3 * x3 + y3 * y3) * (y1 - y2))
        / d;
    let uy = ((x1 * x1 + y1 * y1) * (x3 - x2)
        + (x2 * x2 + y2 * y2) * (x1 - x3)
        + (x3 * x3 + y3 * y3) * (x2 - x1))
        / d;
    let r = ((x1 - ux).powi(2) + (y1 - uy).powi(2)).sqrt();
    let a1 = (y1 - uy).atan2(x1 - ux);
    let a2 = (y2 - uy).atan2(x2 - ux);
    let a3 = (y3 - uy).atan2(x3 - ux);

    let norm = |a: f32| a.rem_euclid(std::f32::consts::TAU);
    let d12 = norm(a2 - a1);
    let d13 = norm(a3 - a1);
    let sweep = if d12 < d13 {
        d13
    } else {
        d13 - std::f32::consts::TAU
    };

    let mut out = Vec::with_capacity(segs + 1);
    for i in 0..=segs {
        let t = i as f32 / segs as f32;
        let a = a1 + sweep * t;
        out.push((ux + r * a.cos(), uy + r * a.sin()));
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn paint_manhattan_segment(
    bounds: Bounds<Pixels>,
    camera: Camera,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: Hsla,
    window: &mut Window,
) {
    let p0 = camera.world_to_screen(bounds, x0, y0);
    let p1 = camera.world_to_screen(bounds, x1, y1);
    let min_x = p0.x.min(p1.x) - px(thickness * 0.5);
    let max_x = p0.x.max(p1.x) + px(thickness * 0.5);
    let min_y = p0.y.min(p1.y) - px(thickness * 0.5);
    let max_y = p0.y.max(p1.y) + px(thickness * 0.5);
    window.paint_quad(fill(
        Bounds::from_corners(point(min_x, min_y), point(max_x, max_y)),
        color,
    ));
}

fn paint_filled_circle(center: Point<Pixels>, radius: f32, color: Hsla, window: &mut Window) {
    let segs = 12;
    let mut pb = PathBuilder::fill();
    for i in 0..segs {
        let ang = (i as f32 / segs as f32) * std::f32::consts::TAU;
        let pt = point(
            center.x + px(radius * ang.cos()),
            center.y + px(radius * ang.sin()),
        );
        if i == 0 {
            pb.move_to(pt);
        } else {
            pb.line_to(pt);
        }
    }
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn paint_stroked_circle(
    center: Point<Pixels>,
    radius: f32,
    stroke_w: f32,
    color: Hsla,
    window: &mut Window,
) {
    let segs = 14;
    let mut pb = PathBuilder::stroke(px(stroke_w));
    for i in 0..=segs {
        let ang = (i as f32 / segs as f32) * std::f32::consts::TAU;
        let pt = point(
            center.x + px(radius * ang.cos()),
            center.y + px(radius * ang.sin()),
        );
        if i == 0 {
            pb.move_to(pt);
        } else {
            pb.line_to(pt);
        }
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn paint_label(
    text: &str,
    origin: Point<Pixels>,
    font_size: f32,
    color: Hsla,
    font: &Font,
    window: &mut Window,
    cx: &mut App,
) {
    if text.is_empty() {
        return;
    }
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(
        SharedString::from(text.to_string()),
        px(font_size),
        &[run],
        None,
    );
    let _ = shaped.paint(origin, px(font_size * 1.25), TextAlign::Left, None, window, cx);
}

#[allow(clippy::too_many_arguments)]
fn paint_pill_label(
    text: &str,
    origin: Point<Pixels>,
    font_size: f32,
    color: Hsla,
    bg: Hsla,
    font: &Font,
    window: &mut Window,
    cx: &mut App,
) {
    if text.is_empty() {
        return;
    }
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(
        SharedString::from(text.to_string()),
        px(font_size),
        &[run],
        None,
    );
    let pad_x = px(4.0);
    let pad_y = px(2.0);
    let pill = Bounds::new(
        point(origin.x - pad_x, origin.y - pad_y),
        size(shaped.width + pad_x * 2.0, px(font_size * 1.25) + pad_y * 2.0),
    );
    window.paint_quad(PaintQuad {
        bounds: pill,
        corner_radii: Corners::all(px(3.0)),
        background: bg.into(),
        border_widths: Edges::all(px(1.0)),
        border_color: color.opacity(0.45),
        border_style: BorderStyle::Solid,
    });
    let _ = shaped.paint(origin, px(font_size * 1.25), TextAlign::Left, None, window, cx);
}

fn build_unit_geoms(
    circuit: &Circuit,
    layout: &SheetLayout,
    ki_cache: &KiSymbolCache,
) -> Vec<UnitGeom> {
    let mut out = Vec::new();
    let mut fallback_idx = 0usize;

    for comp in &circuit.components {
        for unit in &comp.units {
            let (cx, cy, rotation_deg) = if let Some(lu) = layout.units.get(&unit.id) {
                (
                    lu.x as f32 * LAYOUT_SPREAD,
                    lu.y as f32 * LAYOUT_SPREAD,
                    lu.rotation as f32,
                )
            } else {
                let col = (fallback_idx % 8) as f32;
                let row = (fallback_idx / 8) as f32;
                fallback_idx += 1;
                (
                    (120.0 + col * 140.0) * LAYOUT_SPREAD,
                    (120.0 + row * 100.0) * LAYOUT_SPREAD,
                    0.0,
                )
            };

            if let Some(ki) = ki_cache.units.get(&(comp.symbol_id.clone(), unit.unit_number))
                && !ki.pins.is_empty()
            {
                let mut min_wx = f32::MAX;
                let mut max_wx = f32::MIN;
                let mut min_wy = f32::MAX;
                let mut max_wy = f32::MIN;
                for &(kx, ky) in &[
                    (ki.min_x, ki.min_y),
                    (ki.max_x, ki.min_y),
                    (ki.max_x, ki.max_y),
                    (ki.min_x, ki.max_y),
                ] {
                    let (wx, wy) = ki_to_world(cx, cy, rotation_deg, KICAD_MM_TO_WORLD, kx, ky);
                    min_wx = min_wx.min(wx);
                    max_wx = max_wx.max(wx);
                    min_wy = min_wy.min(wy);
                    max_wy = max_wy.max(wy);
                }
                let half_w = ((max_wx - min_wx) * 0.5).max(10.0);
                let half_h = ((max_wy - min_wy) * 0.5).max(10.0);

                let mut pins = Vec::with_capacity(unit.pins.len());
                for p in &unit.pins {
                    if let Some(kp) = ki.pins.iter().find(|kp| kp.number == p.number) {
                        let (wx, wy) =
                            ki_to_world(cx, cy, rotation_deg, KICAD_MM_TO_WORLD, kp.x, kp.y);
                        let (bx, by) = kp.body_end();
                        let (stub_x, stub_y) =
                            ki_to_world(cx, cy, rotation_deg, KICAD_MM_TO_WORLD, bx, by);
                        pins.push(PinGeom {
                            component_id: comp.id,
                            unit_id: unit.id,
                            pin_number: p.number.clone(),
                            pin_name: p.name.clone(),
                            state: p.state.clone(),
                            wx,
                            wy,
                            stub_x,
                            stub_y,
                        });
                    }
                }

                out.push(UnitGeom {
                    component_id: comp.id,
                    unit_id: unit.id,
                    unit_number: unit.unit_number,
                    refdes: comp.refdes.clone(),
                    label: unit_display_label(comp, unit),
                    value: comp.value.clone(),
                    symbol_id: comp.symbol_id.clone(),
                    bucket: comp.assembly_bucket,
                    block_id: unit.block_id,
                    cx,
                    cy,
                    rotation_deg,
                    half_w,
                    half_h,
                    pins,
                });
                continue;
            }

            let (half_w, half_h) = if comp.symbol_id.contains("TL074") && unit.unit_number <= 4 {
                (22.0, 19.0)
            } else if comp.symbol_id.contains("TL074") && unit.unit_number == 5 {
                (20.0, 14.0)
            } else if comp.symbol_id.contains("TestPoint") {
                (8.0, 8.0)
            } else if unit.pins.len() <= 2 {
                (14.0, 6.5)
            } else if unit.pins.len() <= 4 {
                (18.0, 13.0)
            } else {
                (24.0, ((unit.pins.len() as f32 * 0.5).ceil() * 8.0).max(20.0))
            };

            let stub_len = 6.0_f32;
            let mut pins = Vec::with_capacity(unit.pins.len());
            if comp.symbol_id.contains("TL074") && unit.unit_number <= 4 {
                for p in &unit.pins {
                    let (wx, wy, sx, sy) = match p.name.as_str() {
                        "+" => (cx - half_w - stub_len, cy - 8.0, cx - half_w, cy - 8.0),
                        "-" => (cx - half_w - stub_len, cy + 8.0, cx - half_w, cy + 8.0),
                        _ => (cx + half_w + stub_len, cy, cx + half_w, cy),
                    };
                    pins.push(PinGeom {
                        component_id: comp.id,
                        unit_id: unit.id,
                        pin_number: p.number.clone(),
                        pin_name: p.name.clone(),
                        state: p.state.clone(),
                        wx,
                        wy,
                        stub_x: sx,
                        stub_y: sy,
                    });
                }
            } else if comp.symbol_id.contains("TL074") && unit.unit_number == 5 {
                for p in &unit.pins {
                    let is_pos = p.number == "4" || p.name.contains('+');
                    let (wx, wy, sx, sy) = if is_pos {
                        (cx, cy - half_h - stub_len, cx, cy - half_h)
                    } else {
                        (cx, cy + half_h + stub_len, cx, cy + half_h)
                    };
                    pins.push(PinGeom {
                        component_id: comp.id,
                        unit_id: unit.id,
                        pin_number: p.number.clone(),
                        pin_name: p.name.clone(),
                        state: p.state.clone(),
                        wx,
                        wy,
                        stub_x: sx,
                        stub_y: sy,
                    });
                }
            } else if unit.pins.len() == 1 {
                let p = &unit.pins[0];
                pins.push(PinGeom {
                    component_id: comp.id,
                    unit_id: unit.id,
                    pin_number: p.number.clone(),
                    pin_name: p.name.clone(),
                    state: p.state.clone(),
                    wx: cx,
                    wy: cy + half_h + stub_len,
                    stub_x: cx,
                    stub_y: cy + half_h,
                });
            } else if unit.pins.len() == 2 {
                for (i, p) in unit.pins.iter().enumerate() {
                    let (wx, sx) = if i == 0 {
                        (cx - half_w - stub_len, cx - half_w)
                    } else {
                        (cx + half_w + stub_len, cx + half_w)
                    };
                    pins.push(PinGeom {
                        component_id: comp.id,
                        unit_id: unit.id,
                        pin_number: p.number.clone(),
                        pin_name: p.name.clone(),
                        state: p.state.clone(),
                        wx,
                        wy: cy,
                        stub_x: sx,
                        stub_y: cy,
                    });
                }
            } else {
                let left_count = unit.pins.len().div_ceil(2);
                let right_count = unit.pins.len() - left_count;
                for (i, p) in unit.pins.iter().enumerate() {
                    let (wx, wy, sx, sy) = if i < left_count {
                        let frac = if left_count <= 1 {
                            0.0
                        } else {
                            (i as f32 / (left_count - 1) as f32) * 2.0 - 1.0
                        };
                        let y = cy + frac * (half_h - 4.0);
                        (cx - half_w - stub_len, y, cx - half_w, y)
                    } else {
                        let ri = i - left_count;
                        let frac = if right_count <= 1 {
                            0.0
                        } else {
                            (ri as f32 / (right_count - 1) as f32) * 2.0 - 1.0
                        };
                        let y = cy + frac * (half_h - 4.0);
                        (cx + half_w + stub_len, y, cx + half_w, y)
                    };
                    pins.push(PinGeom {
                        component_id: comp.id,
                        unit_id: unit.id,
                        pin_number: p.number.clone(),
                        pin_name: p.name.clone(),
                        state: p.state.clone(),
                        wx,
                        wy,
                        stub_x: sx,
                        stub_y: sy,
                    });
                }
            }

            out.push(UnitGeom {
                component_id: comp.id,
                unit_id: unit.id,
                unit_number: unit.unit_number,
                refdes: comp.refdes.clone(),
                label: unit_display_label(comp, unit),
                value: comp.value.clone(),
                symbol_id: comp.symbol_id.clone(),
                bucket: comp.assembly_bucket,
                block_id: unit.block_id,
                cx,
                cy,
                rotation_deg,
                half_w,
                half_h,
                pins,
            });
        }
    }

    out
}

fn build_review_pin_geoms(
    circuit: &Circuit,
    layout: &SheetLayout,
    units: &[UnitGeom],
) -> Vec<ReviewPinGeom> {
    let mut out = Vec::new();
    for (idx, rp) in circuit.review_pins.iter().enumerate() {
        let (wx, wy) = if let Some(pt) = layout.review_pins.get(&rp.id) {
            (pt.x as f32 * LAYOUT_SPREAD, pt.y as f32 * LAYOUT_SPREAD)
        } else {
            auto_anchor_review_pin(rp, units, idx)
        };
        out.push(ReviewPinGeom {
            id: rp.id,
            owner: rp.owner,
            status: rp.status,
            title: rp.title.clone(),
            wx,
            wy,
        });
    }
    out
}

fn auto_anchor_review_pin(rp: &ReviewPin, units: &[UnitGeom], idx: usize) -> (f32, f32) {
    match &rp.target {
        ReviewPinTarget::Pin {
            unit_id,
            pin_number,
            ..
        } => {
            if let Some(u) = units.iter().find(|u| u.unit_id == *unit_id) {
                if let Some(p) = u.pins.iter().find(|p| p.pin_number == *pin_number) {
                    return (p.wx + 16.0, p.wy - 16.0);
                }
                return (u.cx + u.half_w + 14.0, u.cy - u.half_h - 10.0);
            }
        }
        ReviewPinTarget::Unit { unit_id, .. } => {
            if let Some(u) = units.iter().find(|u| u.unit_id == *unit_id) {
                return (u.cx + u.half_w + 14.0, u.cy - u.half_h - 10.0);
            }
        }
        ReviewPinTarget::Component { component_id } => {
            if let Some(u) = units.iter().find(|u| u.component_id == *component_id) {
                return (u.cx + u.half_w + 14.0, u.cy - u.half_h - 10.0);
            }
        }
        ReviewPinTarget::Block { block_id } => {
            if let Some((_x0, y0, x1, _)) = block_bounds(*block_id, units) {
                return (x1 - 18.0, y0 + 18.0);
            }
        }
        ReviewPinTarget::Net { net_id } => {
            for u in units {
                for p in &u.pins {
                    if matches!(p.state, PinState::Connected { net_id: n } if n == *net_id) {
                        return (p.wx + 16.0, p.wy - 16.0);
                    }
                }
            }
        }
        ReviewPinTarget::Circuit => {}
    }
    (80.0 + (idx as f32) * 32.0, 50.0)
}

fn block_bounds(block_id: Uuid, units: &[UnitGeom]) -> Option<(f32, f32, f32, f32)> {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    let mut found = false;

    for u in units {
        if u.block_id == Some(block_id) {
            found = true;
            min_x = min_x.min(u.cx - u.half_w - 18.0);
            max_x = max_x.max(u.cx + u.half_w + 18.0);
            min_y = min_y.min(u.cy - u.half_h - 24.0);
            max_y = max_y.max(u.cy + u.half_h + 16.0);
        }
    }

    if found {
        Some((min_x, min_y, max_x, max_y))
    } else {
        None
    }
}
