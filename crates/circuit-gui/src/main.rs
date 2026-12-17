mod canvas_view;
mod hud_drawers;
mod hud_part;
mod ipc_server;
mod kicad_sym;
mod minimap;
mod scene;
mod schematic_router;

use canvas_view::{CanvasPaintState, paint_rts_canvas};
use circuit_core::{
    DocumentSession, LayoutPoint, LayoutUnit, MutationOp, ReviewOwner, ReviewPinTargetInput,
    resolve_socket_path,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::WindowExt;
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::theme::{ActiveTheme, Theme, ThemeMode};
use gpui_kit::*;
use ipc_server::{CircuitDocument, start_ipc_server};
use minimap::{MinimapPaintState, MinimapTransform, paint_minimap};
use scene::{Camera, KiSymbolCache, SceneCache};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use uuid::Uuid;

gpui_kit::actions!(
    rts_schematic,
    [
        Undo,
        Redo,
        Save,
        Quit,
        FitView,
        RotateSelected,
        ClearHighlight,
        OpenCommandPalette
    ]
);

#[derive(Clone)]
enum PaletteAction {
    SelectUnit { component_id: Uuid, unit_id: Uuid },
    IlluminateNet(Uuid),
    FocusBlock(Uuid),
    JumpErc(String),
    JumpReviewPin(Uuid),
    ToggleDrawer(ActiveDrawer),
    FitCanvas,
    ClearHighlight,
    ToggleTheme,
    Undo,
    Redo,
    Save,
}

const DEFAULT_FIXTURE: &str =
    "fixtures/envelope-follower-u1/envelope_follower_u1.circuit.yaml";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveDrawer {
    None,
    Erc,
    Reviews,
    Nets,
}

#[derive(Debug, Clone)]
enum DragMode {
    PanCanvas {
        start_screen: Point<Pixels>,
        start_pan_x: f32,
        start_pan_y: f32,
    },
    MoveUnit {
        unit_id: Uuid,
        unit_label: String,
        before: LayoutUnit,
        start_world: (f32, f32),
        moved: bool,
    },
    MinimapPan,
}

pub struct RtsSchematicView {
    pub doc: Entity<CircuitDocument>,
    pub focus_handle: FocusHandle,
    pub camera: Camera,
    pub has_initial_fit: bool,
    pub scene: Rc<SceneCache>,
    pub ki_syms: Rc<KiSymbolCache>,
    pub is_dark: bool,

    // Interactive state
    pub selected_component: Option<Uuid>,
    pub selected_unit: Option<Uuid>,
    pub hovered_unit: Option<Uuid>,
    pub highlighted_net: Option<Uuid>,
    pub hovered_net: Option<Uuid>,
    pub focused_erc_key: Option<String>,
    pub active_drawer: ActiveDrawer,
    pub rewiring_pin: Option<(Uuid, Uuid, String)>,
    pub show_new_review_form: bool,
    pub status_toast: Option<String>,

    // Inputs for Part Details HUD & Review Pin creation
    pub value_input: Entity<InputState>,
    pub review_title_input: Entity<InputState>,
    pub review_body_input: Entity<InputState>,
    pub synced_component_key: Option<(Uuid, u64)>,
    pub syncing_inputs: bool,

    // Canvas & Minimap bounds recorded during prepaint
    pub canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub minimap_bounds: Rc<Cell<Bounds<Pixels>>>,
    drag: Option<DragMode>,
    _subscriptions: Vec<Subscription>,
}

impl RtsSchematicView {
    fn new(
        doc: Entity<CircuitDocument>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ki_syms = {
            let d = doc.read(cx);
            KiSymbolCache::load_for_circuit(&d.session.circuit)
        };

        let value_input = cx.new(|cx| InputState::new(window, cx).placeholder("Value (e.g. 10k)"));
        let review_title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Review pin title"));
        let review_body_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Comment / question"));

        let mut subs = Vec::new();
        subs.push(cx.observe(&doc, |this, _doc, cx| {
            this.synced_component_key = None;
            cx.notify();
        }));

        subs.push(cx.subscribe_in(
            &value_input,
            window,
            |this, _state, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.commit_value_input(window, cx, true);
                }
                InputEvent::Blur => {
                    this.commit_value_input(window, cx, false);
                }
                _ => {}
            },
        ));

        Self {
            doc,
            focus_handle: cx.focus_handle(),
            camera: Camera::default(),
            has_initial_fit: false,
            scene: Rc::new(SceneCache::default()),
            ki_syms: Rc::new(ki_syms),
            is_dark: true,
            selected_component: None,
            selected_unit: None,
            hovered_unit: None,
            highlighted_net: None,
            hovered_net: None,
            focused_erc_key: None,
            active_drawer: ActiveDrawer::None,
            rewiring_pin: None,
            show_new_review_form: false,
            status_toast: None,
            value_input,
            review_title_input,
            review_body_input,
            synced_component_key: None,
            syncing_inputs: false,
            canvas_bounds: Rc::new(Cell::new(Bounds::default())),
            minimap_bounds: Rc::new(Cell::new(Bounds::default())),
            drag: None,
            _subscriptions: subs,
        }
    }

    pub fn ensure_scene_fresh(&mut self, cx: &App) {
        let d = self.doc.read(cx);
        let key = (
            d.session.circuit.revision,
            scene::compute_layout_hash(&d.session.layout),
        );
        if self.scene.cache_key == key && !self.scene.units.is_empty() {
            return;
        }
        let erc = d.session.erc();
        let mut next = SceneCache::default();
        next.ensure_fresh(&d.session.circuit, &d.session.layout, &erc, &self.ki_syms);
        self.scene = Rc::new(next);
    }

    pub fn sync_value_input_if_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(comp_id) = self.selected_component else {
            return;
        };
        let (rev, current_val) = {
            let d = self.doc.read(cx);
            let val = d
                .session
                .circuit
                .components
                .iter()
                .find(|c| c.id == comp_id)
                .map(|c| c.value.clone())
                .unwrap_or_default();
            (d.session.circuit.revision, val)
        };
        if self.synced_component_key == Some((comp_id, rev)) {
            return;
        }
        self.synced_component_key = Some((comp_id, rev));
        self.syncing_inputs = true;
        self.value_input
            .update(cx, |inp, cx| inp.set_value(current_val, window, cx));
        self.syncing_inputs = false;
    }

    pub fn commit_value_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        refocus_root: bool,
    ) {
        if self.syncing_inputs {
            return;
        }
        let Some(comp_id) = self.selected_component else {
            return;
        };
        let new_val = self.value_input.read(cx).value().trim().to_string();
        let (refdes, old_val) = {
            let d = self.doc.read(cx);
            match d.session.circuit.components.iter().find(|c| c.id == comp_id) {
                Some(c) => (c.refdes.clone(), c.value.clone()),
                None => return,
            }
        };
        if !new_val.is_empty() && new_val != old_val {
            let res = self.doc.update(cx, |doc, cx| {
                doc.apply_ops(
                    format!("Edit {refdes} value -> {new_val}"),
                    vec![MutationOp::UpdateComponent {
                        component: comp_id.to_string(),
                        value: Some(new_val.clone()),
                        assembly_bucket: None,
                        lcsc: None,
                        mpn: None,
                        notes: None,
                    }],
                    cx,
                )
            });
            match res {
                Ok(()) => self.status_toast = Some(format!("Updated {refdes} value to {new_val}")),
                Err(e) => self.status_toast = Some(format!("Error: {e}")),
            }
        }
        if refocus_root {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    pub fn select_unit(&mut self, comp_id: Uuid, unit_id: Uuid, cx: &mut Context<Self>) {
        self.selected_component = Some(comp_id);
        self.selected_unit = Some(unit_id);
        self.rewiring_pin = None;
        self.synced_component_key = None;
        cx.notify();
    }

    pub fn toggle_highlight_net(&mut self, net_id: Uuid, cx: &mut Context<Self>) {
        if self.highlighted_net == Some(net_id) {
            self.highlighted_net = None;
        } else {
            self.highlighted_net = Some(net_id);
        }
        cx.notify();
    }

    pub fn jump_to_world(&mut self, wx: f32, wy: f32, min_zoom: Option<f32>, cx: &mut Context<Self>) {
        let bounds = self.canvas_bounds.get();
        self.camera.center_on(bounds, wx, wy, min_zoom);
        cx.notify();
    }

    pub fn fit_all(&mut self, cx: &mut Context<Self>) {
        self.ensure_scene_fresh(cx);
        let bounds = self.canvas_bounds.get();
        self.camera.fit_world(bounds, self.scene.world_bounds);
        cx.notify();
    }

    pub fn rotate_selected_unit(&mut self, cx: &mut Context<Self>) {
        let Some(unit_id) = self.selected_unit else {
            return;
        };
        let (unit_label, cur) = {
            let d = self.doc.read(cx);
            let label = d
                .session
                .circuit
                .components
                .iter()
                .find_map(|c| {
                    c.units
                        .iter()
                        .find(|u| u.id == unit_id)
                        .map(|u| scene::unit_display_label(&c.refdes, &u.suffix))
                })
                .unwrap_or_else(|| "Unit".to_string());
            let lu = d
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
            (label, lu)
        };
        let next_rot = (cur.rotation + 90.0) % 360.0;
        let _ = self.doc.update(cx, |doc, cx| {
            doc.apply_ops(
                format!("Rotate {unit_label} to {next_rot:.0}°"),
                vec![MutationOp::UpdateLayoutUnit {
                    unit_id,
                    x: cur.x,
                    y: cur.y,
                    rotation: Some(next_rot),
                }],
                cx,
            )
        });
        self.status_toast = Some(format!("Rotated {unit_label} to {next_rot:.0}°"));
        cx.notify();
    }

    pub fn create_human_review_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.review_title_input.read(cx).value().trim().to_string();
        let body = self.review_body_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            self.status_toast = Some("Enter a review pin title first".to_string());
            cx.notify();
            return;
        }
        let body_text = if body.is_empty() { title.clone() } else { body };

        let (target, pos) = if let (Some(comp_id), Some(unit_id)) =
            (self.selected_component, self.selected_unit)
        {
            let (refdes, unit_num, pos) = {
                let d = self.doc.read(cx);
                let (r, un) = d
                    .session
                    .circuit
                    .components
                    .iter()
                    .find(|c| c.id == comp_id)
                    .map(|c| {
                        let un = c
                            .units
                            .iter()
                            .find(|u| u.id == unit_id)
                            .map(|u| u.unit_number)
                            .unwrap_or(1);
                        (c.refdes.clone(), un)
                    })
                    .unwrap_or_else(|| (comp_id.to_string(), 1));
                let lp = d.session.layout.units.get(&unit_id).map(|lu| LayoutPoint {
                    x: lu.x - 16.0,
                    y: lu.y - 20.0,
                });
                (r, un, lp)
            };
            (
                ReviewPinTargetInput::Unit {
                    component: refdes,
                    unit: unit_num,
                },
                pos,
            )
        } else if let Some(net_id) = self.highlighted_net {
            let net_name = self
                .doc
                .read(cx)
                .session
                .circuit
                .net_name(net_id)
                .unwrap_or("NET")
                .to_string();
            (ReviewPinTargetInput::Net { net: net_name }, None)
        } else {
            (ReviewPinTargetInput::Circuit, None)
        };

        let res = self.doc.update(cx, |doc, cx| {
            doc.add_review_pin_at(
                target,
                ReviewOwner::Human,
                "brett".to_string(),
                title.clone(),
                body_text,
                pos,
                cx,
            )
        });
        match res {
            Ok(_) => {
                self.review_title_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.review_body_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.show_new_review_form = false;
                self.status_toast = Some(format!("Added human Review Pin: {title}"));
                self.focus_handle.focus(window, cx);
            }
            Err(err) => {
                self.status_toast = Some(format!("Review pin error: {err}"));
            }
        }
        cx.notify();
    }

    // --- Actions ---
    fn on_undo(&mut self, _: &Undo, _window: &mut Window, cx: &mut Context<Self>) {
        self.doc.update(cx, |doc, cx| {
            if let Some(label) = doc.session.undo() {
                self.status_toast = Some(format!("Undid: {label}"));
                cx.notify();
            }
        });
        self.synced_component_key = None;
        cx.notify();
    }

    fn on_redo(&mut self, _: &Redo, _window: &mut Window, cx: &mut Context<Self>) {
        self.doc.update(cx, |doc, cx| {
            if let Some(label) = doc.session.redo() {
                self.status_toast = Some(format!("Redid: {label}"));
                cx.notify();
            }
        });
        self.synced_component_key = None;
        cx.notify();
    }

    fn on_save(&mut self, _: &Save, _window: &mut Window, cx: &mut Context<Self>) {
        let res = self.doc.update(cx, |doc, cx| doc.save(cx));
        match res {
            Ok(()) => self.status_toast = Some("Saved circuit + layout to disk".to_string()),
            Err(err) => self.status_toast = Some(format!("Save failed: {err:#}")),
        }
        cx.notify();
    }

    fn on_fit_view(&mut self, _: &FitView, _window: &mut Window, cx: &mut Context<Self>) {
        self.fit_all(cx);
    }

    fn on_rotate_selected(
        &mut self,
        _: &RotateSelected,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rotate_selected_unit(cx);
    }

    fn on_clear_highlight(
        &mut self,
        _: &ClearHighlight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rewiring_pin.is_some() {
            self.rewiring_pin = None;
        } else if self.highlighted_net.is_some() {
            self.highlighted_net = None;
        } else if self.active_drawer != ActiveDrawer::None {
            self.active_drawer = ActiveDrawer::None;
        } else {
            self.selected_component = None;
            self.selected_unit = None;
            self.focused_erc_key = None;
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn on_open_command_palette(
        &mut self,
        _: &OpenCommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_command_palette(window, cx);
    }

    pub fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_scene_fresh(cx);
        let cmd_state = cx.new(|cx| CommandState::new(window, cx));
        cmd_state.update(cx, |s, cx| s.focus(window, cx));

        let (groups, actions_map) = {
            let doc_ref = self.doc.read(cx);
            let circuit = &doc_ref.session.circuit;
            let erc = doc_ref.session.erc();

            let mut groups: Vec<CommandGroup> = Vec::new();
            let mut actions_map: Vec<Vec<PaletteAction>> = Vec::new();

            // 1. Units & Components (first for instant component jumping!)
            let mut comp_group = CommandGroup::new().label("Components & Units");
            let mut comp_acts = Vec::new();
            for c in &circuit.components {
                for u in &c.units {
                    let lbl = scene::unit_display_label(&c.refdes, &u.suffix);
                    comp_group = comp_group.item(
                        CommandItem::new()
                            .label(format!("{lbl} — {}", c.value))
                            .keywords(vec![
                                c.refdes.clone(),
                                lbl.clone(),
                                c.value.clone(),
                                c.symbol_id.clone(),
                            ])
                            .icon(IconName::Cpu),
                    );
                    comp_acts.push(PaletteAction::SelectUnit {
                        component_id: c.id,
                        unit_id: u.id,
                    });
                }
            }
            groups.push(comp_group);
            actions_map.push(comp_acts);

            // 2. Actions & Views (including Dark / Light theme toggle)
            let mut act_group = CommandGroup::new().label("Actions & Views");
            let mut act_items = Vec::new();
            let theme_lbl = if self.is_dark {
                "Switch to Light Theme"
            } else {
                "Switch to Dark Theme"
            };
            let quick_actions = [
                (
                    theme_lbl,
                    "theme dark light mode flip appearance",
                    IconName::SunMoon,
                    PaletteAction::ToggleTheme,
                ),
                (
                    "Fit Schematic to View (F)",
                    "zoom fit reset camera overview",
                    IconName::Maximize2,
                    PaletteAction::FitCanvas,
                ),
                (
                    "Clear Net Illumination (Esc)",
                    "clear highlight reset dim",
                    IconName::X,
                    PaletteAction::ClearHighlight,
                ),
                (
                    "Toggle Nets Drawer",
                    "nets list rail illuminate",
                    IconName::GitBranch,
                    PaletteAction::ToggleDrawer(ActiveDrawer::Nets),
                ),
                (
                    "Toggle ERC Diagnostics Drawer",
                    "erc errors warnings diagnostics",
                    IconName::TriangleAlert,
                    PaletteAction::ToggleDrawer(ActiveDrawer::Erc),
                ),
                (
                    "Toggle Review Pins Drawer",
                    "review pins comments human agent",
                    IconName::MessageSquare,
                    PaletteAction::ToggleDrawer(ActiveDrawer::Reviews),
                ),
                (
                    "Undo Last Action (Cmd+Z)",
                    "undo cmd-z",
                    IconName::Undo2,
                    PaletteAction::Undo,
                ),
                (
                    "Redo Action (Cmd+Shift+Z)",
                    "redo cmd-shift-z",
                    IconName::Redo2,
                    PaletteAction::Redo,
                ),
                (
                    "Save Circuit & Layout (Cmd+S)",
                    "save disk yaml",
                    IconName::Save,
                    PaletteAction::Save,
                ),
            ];
            for (lbl, kw, icon, act) in quick_actions {
                act_group = act_group.item(
                    CommandItem::new()
                        .label(lbl)
                        .keywords(vec![kw.to_string()])
                        .icon(icon.clone()),
                );
                act_items.push(act);
            }
            groups.push(act_group);
            actions_map.push(act_items);

            // 3. Nets (illuminate across canvas + minimap)
            let mut net_group = CommandGroup::new().label("Nets (Illuminate)");
            let mut net_acts = Vec::new();
            for n in &circuit.nets {
                net_group = net_group.item(
                    CommandItem::new()
                        .label(if n.is_power_rail {
                            format!("⚡ {}", n.name)
                        } else {
                            n.name.clone()
                        })
                        .keywords(vec!["net".to_string(), n.name.clone()])
                        .icon(IconName::GitBranch),
                );
                net_acts.push(PaletteAction::IlluminateNet(n.id));
            }
            groups.push(net_group);
            actions_map.push(net_acts);

            // 4. Blocks
            let mut blk_group = CommandGroup::new().label("Blocks");
            let mut blk_acts = Vec::new();
            for b in &circuit.blocks {
                blk_group = blk_group.item(
                    CommandItem::new()
                        .label(b.name.clone())
                        .keywords(vec!["block".to_string(), b.name.clone()])
                        .icon(IconName::Folder),
                );
                blk_acts.push(PaletteAction::FocusBlock(b.id));
            }
            groups.push(blk_group);
            actions_map.push(blk_acts);

            // 5. Active ERC Diagnostics
            let active_erc: Vec<_> = erc.iter().filter(|d| !d.waived).collect();
            if !active_erc.is_empty() {
                let mut g = CommandGroup::new().label("ERC Diagnostics");
                let mut acts = Vec::new();
                for d in active_erc {
                    g = g.item(
                        CommandItem::new()
                            .label(format!("{} — {}", d.code, d.message))
                            .keywords(vec!["erc".to_string(), d.code.clone(), d.key.clone()])
                            .icon(IconName::TriangleAlert),
                    );
                    acts.push(PaletteAction::JumpErc(d.key.clone()));
                }
                groups.push(g);
                actions_map.push(acts);
            }

            // 6. Review Pins
            if !circuit.review_pins.is_empty() {
                let mut g = CommandGroup::new().label("Review Pins");
                let mut acts = Vec::new();
                for rp in &circuit.review_pins {
                    g = g.item(
                        CommandItem::new()
                            .label(format!("{} ({:?})", rp.title, rp.owner))
                            .keywords(vec!["review".to_string(), "pin".to_string()])
                            .icon(IconName::MessageSquare),
                    );
                    acts.push(PaletteAction::JumpReviewPin(rp.id));
                }
                groups.push(g);
                actions_map.push(acts);
            }

            (groups, actions_map)
        };

        let view_handle = cx.entity().clone();
        let root_focus = self.focus_handle.clone();

        window.open_dialog(cx, move |dialog, _, _| {
            let view_handle = view_handle.clone();
            let root_focus = root_focus.clone();
            let actions_map = actions_map.clone();
            let mut cmd = Command::new(&cmd_state)
                .placeholder("Select component, illuminate net, or switch theme...")
                .on_confirm(move |path, window, cx| {
                    if let Some(action) = actions_map
                        .get(path.section)
                        .and_then(|sec| sec.get(path.row))
                        .cloned()
                    {
                        view_handle.update(cx, |this, cx| match action {
                            PaletteAction::SelectUnit {
                                component_id,
                                unit_id,
                            } => {
                                this.select_unit(component_id, unit_id, cx);
                                if let Some(&idx) = this.scene.unit_by_id.get(&unit_id) {
                                    let u = &this.scene.units[idx];
                                    this.jump_to_world(u.wx, u.wy, Some(1.15), cx);
                                }
                            }
                            PaletteAction::IlluminateNet(net_id) => {
                                this.highlighted_net = Some(net_id);
                                cx.notify();
                            }
                            PaletteAction::FocusBlock(block_id) => {
                                if let Some(b) =
                                    this.scene.blocks.iter().find(|b| b.block_id == block_id)
                                {
                                    let cx_w = (b.x0 + b.x1) * 0.5;
                                    let cy_w = (b.y0 + b.y1) * 0.5;
                                    this.jump_to_world(cx_w, cy_w, Some(0.95), cx);
                                }
                            }
                            PaletteAction::JumpErc(key) => {
                                this.focused_erc_key = Some(key.clone());
                                this.active_drawer = ActiveDrawer::Erc;
                                if let Some(m) = this
                                    .scene
                                    .erc_markers
                                    .iter()
                                    .find(|m| m.key == key)
                                    .cloned()
                                {
                                    if let (Some(cid), Some(uid)) = (m.component_id, m.unit_id) {
                                        this.select_unit(cid, uid, cx);
                                    }
                                    if let Some(nid) = m.net_id {
                                        this.highlighted_net = Some(nid);
                                    }
                                    this.jump_to_world(m.wx, m.wy, Some(1.15), cx);
                                }
                                cx.notify();
                            }
                            PaletteAction::JumpReviewPin(pin_id) => {
                                this.active_drawer = ActiveDrawer::Reviews;
                                if let Some(m) = this
                                    .scene
                                    .review_markers
                                    .iter()
                                    .find(|m| m.pin_id == pin_id)
                                    .cloned()
                                {
                                    this.jump_to_world(m.wx, m.wy, Some(1.1), cx);
                                }
                                cx.notify();
                            }
                            PaletteAction::ToggleDrawer(drawer) => {
                                this.active_drawer = if this.active_drawer == drawer {
                                    ActiveDrawer::None
                                } else {
                                    drawer
                                };
                                cx.notify();
                            }
                            PaletteAction::FitCanvas => {
                                this.fit_all(cx);
                            }
                            PaletteAction::ClearHighlight => {
                                this.highlighted_net = None;
                                this.focused_erc_key = None;
                                cx.notify();
                            }
                            PaletteAction::ToggleTheme => {
                                this.is_dark = !this.is_dark;
                                let mode = if this.is_dark {
                                    ThemeMode::Dark
                                } else {
                                    ThemeMode::Light
                                };
                                Theme::change(mode, Some(window), cx);
                                cx.notify();
                            }
                            PaletteAction::Undo => {
                                this.doc.update(cx, |doc, cx| {
                                    if let Some(lbl) = doc.session.undo() {
                                        this.status_toast = Some(format!("Undid: {lbl}"));
                                        cx.notify();
                                    }
                                });
                                this.synced_component_key = None;
                                cx.notify();
                            }
                            PaletteAction::Redo => {
                                this.doc.update(cx, |doc, cx| {
                                    if let Some(lbl) = doc.session.redo() {
                                        this.status_toast = Some(format!("Redid: {lbl}"));
                                        cx.notify();
                                    }
                                });
                                this.synced_component_key = None;
                                cx.notify();
                            }
                            PaletteAction::Save => {
                                let res = this.doc.update(cx, |doc, cx| doc.save(cx));
                                match res {
                                    Ok(()) => this.status_toast = Some("Saved to disk".to_string()),
                                    Err(e) => {
                                        this.status_toast = Some(format!("Save failed: {e:#}"))
                                    }
                                }
                                cx.notify();
                            }
                        });
                    }
                    window.close_dialog(cx);
                    root_focus.focus(window, cx);
                });
            for g in groups.clone() {
                cmd = cmd.group(g);
            }
            dialog.w(px(560.0)).p_0().child(cmd)
        });
    }

    // --- Main Canvas Pointer Handlers ---
    fn on_canvas_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        self.ensure_scene_fresh(cx);
        let bounds = self.canvas_bounds.get();
        let (wx, wy) = self.camera.screen_to_world(bounds, event.position);

        // Middle click or Space+click -> Pan
        if event.button == MouseButton::Middle {
            self.drag = Some(DragMode::PanCanvas {
                start_screen: event.position,
                start_pan_x: self.camera.pan_x,
                start_pan_y: self.camera.pan_y,
            });
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }

        // 1. ERC beacon hit?
        if let Some(m) = self.scene.hit_test_erc(wx, wy, self.camera.zoom).cloned() {
            self.focused_erc_key = Some(m.key.clone());
            self.active_drawer = ActiveDrawer::Erc;
            if let (Some(cid), Some(uid)) = (m.component_id, m.unit_id) {
                self.select_unit(cid, uid, cx);
            }
            if let Some(nid) = m.net_id {
                self.highlighted_net = Some(nid);
            }
            self.jump_to_world(m.wx, m.wy, Some(1.1), cx);
            return;
        }

        // 2. Review Pin beacon hit?
        if let Some(m) = self.scene.hit_test_review(wx, wy, self.camera.zoom).cloned() {
            self.active_drawer = ActiveDrawer::Reviews;
            self.jump_to_world(m.wx, m.wy, Some(1.05), cx);
            return;
        }

        // 3. Power rail flag hit? -> Illuminate Net
        if let Some(net_id) = self.scene.hit_test_power_flag(wx, wy, self.camera.zoom) {
            self.toggle_highlight_net(net_id, cx);
            return;
        }

        // 4. Unit hit? -> Select + start drag
        if let Some((comp_id, unit_id)) = self.scene.hit_test_unit(wx, wy) {
            self.select_unit(comp_id, unit_id, cx);
            let (unit_label, before) = {
                let d = self.doc.read(cx);
                let label = self
                    .scene
                    .unit_by_id
                    .get(&unit_id)
                    .map(|&i| self.scene.units[i].unit_label.clone())
                    .unwrap_or_else(|| "Unit".to_string());
                let lu = d
                    .session
                    .layout
                    .units
                    .get(&unit_id)
                    .copied()
                    .unwrap_or(LayoutUnit {
                        x: (wx / scene::LAYOUT_SPREAD) as f64,
                        y: (wy / scene::LAYOUT_SPREAD) as f64,
                        rotation: 0.0,
                    });
                (label, lu)
            };
            self.drag = Some(DragMode::MoveUnit {
                unit_id,
                unit_label,
                before,
                start_world: (wx, wy),
                moved: false,
            });
            return;
        }

        // 5. Wire or local net label hit? -> Illuminate Net
        if let Some(net_id) = self.scene.hit_test_wire(wx, wy, self.camera.zoom) {
            self.toggle_highlight_net(net_id, cx);
            return;
        }

        // 6. Empty background -> start panning
        self.drag = Some(DragMode::PanCanvas {
            start_screen: event.position,
            start_pan_x: self.camera.pan_x,
            start_pan_y: self.camera.pan_y,
        });
        cx.notify();
    }

    fn on_canvas_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bounds = self.canvas_bounds.get();
        if let Some(drag) = self.drag.clone() {
            match drag {
                DragMode::PanCanvas {
                    start_screen,
                    start_pan_x,
                    start_pan_y,
                } => {
                    let dx: f32 = (event.position.x - start_screen.x).into();
                    let dy: f32 = (event.position.y - start_screen.y).into();
                    self.camera.pan_x = start_pan_x - dx / self.camera.zoom;
                    self.camera.pan_y = start_pan_y - dy / self.camera.zoom;
                    cx.notify();
                    return;
                }
                DragMode::MoveUnit {
                    unit_id,
                    unit_label,
                    before,
                    start_world,
                    ..
                } => {
                    let (wx, wy) = self.camera.screen_to_world(bounds, event.position);
                    let dwx = wx - start_world.0;
                    let dwy = wy - start_world.1;
                    if dwx.abs() > 2.0 || dwy.abs() > 2.0 {
                        let new_x =
                            ((before.x + (dwx / scene::LAYOUT_SPREAD) as f64) / 10.0).round() * 10.0;
                        let new_y =
                            ((before.y + (dwy / scene::LAYOUT_SPREAD) as f64) / 10.0).round() * 10.0;
                        self.doc.update(cx, |doc, cx| {
                            doc.session.layout.units.insert(
                                unit_id,
                                LayoutUnit {
                                    x: new_x,
                                    y: new_y,
                                    rotation: before.rotation,
                                },
                            );
                            cx.notify();
                        });
                        self.drag = Some(DragMode::MoveUnit {
                            unit_id,
                            unit_label,
                            before,
                            start_world,
                            moved: true,
                        });
                    }
                    return;
                }
                DragMode::MinimapPan => {
                    self.pan_camera_from_minimap(event.position, cx);
                    return;
                }
            }
        }

        // Hover hit-testing
        let (wx, wy) = self.camera.screen_to_world(bounds, event.position);
        let next_unit = self.scene.hit_test_unit(wx, wy).map(|(_, uid)| uid);
        let next_net = if next_unit.is_none() {
            self.scene
                .hit_test_power_flag(wx, wy, self.camera.zoom)
                .or_else(|| self.scene.hit_test_wire(wx, wy, self.camera.zoom))
        } else {
            None
        };
        if next_unit != self.hovered_unit || next_net != self.hovered_net {
            self.hovered_unit = next_unit;
            self.hovered_net = next_net;
            cx.notify();
        }
    }

    fn on_canvas_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(DragMode::MoveUnit {
            unit_id,
            unit_label,
            before,
            moved: true,
            ..
        }) = self.drag.take()
        {
            let after = self
                .doc
                .read(cx)
                .session
                .layout
                .units
                .get(&unit_id)
                .copied()
                .unwrap_or(before);
            if (after.x - before.x).abs() > 0.1 || (after.y - before.y).abs() > 0.1 {
                self.doc.update(cx, |doc, cx| {
                    doc.commit_drag_move(
                        unit_id,
                        before,
                        after,
                        format!("Move {unit_label}"),
                        cx,
                    );
                });
                self.status_toast = Some(format!("Moved {unit_label}"));
            }
        } else {
            self.drag = None;
        }
        cx.notify();
    }

    fn on_canvas_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        let bounds = self.canvas_bounds.get();
        match event.delta {
            ScrollDelta::Lines(delta) => {
                let factor = if delta.y > 0.0 { 1.12 } else { 1.0 / 1.12 };
                self.camera.zoom_around(bounds, event.position, factor);
            }
            ScrollDelta::Pixels(delta) => {
                let dx: f32 = delta.x.into();
                let dy: f32 = delta.y.into();
                if event.modifiers.platform || event.modifiers.control || event.modifiers.alt {
                    let factor = (1.0 + dy * 0.008).clamp(0.75, 1.35);
                    self.camera.zoom_around(bounds, event.position, factor);
                } else {
                    self.camera.pan_x -= dx / self.camera.zoom;
                    self.camera.pan_y -= dy / self.camera.zoom;
                }
            }
        }
        cx.notify();
    }

    fn on_canvas_pinch(
        &mut self,
        event: &PinchEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        let bounds = self.canvas_bounds.get();
        let factor = (1.0 + event.delta).clamp(0.70, 1.40);
        self.camera.zoom_around(bounds, event.position, factor);
        cx.notify();
    }

    // --- Minimap Handlers ---
    fn pan_camera_from_minimap(&mut self, screen_pos: Point<Pixels>, cx: &mut Context<Self>) {
        let mb = self.minimap_bounds.get();
        let tf = MinimapTransform::compute(mb, self.scene.world_bounds);
        let (wx, wy) = tf.mini_to_world(screen_pos);
        let cb = self.canvas_bounds.get();
        self.camera.center_on(cb, wx, wy, None);
        cx.notify();
    }

    fn on_minimap_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.focus_handle.focus(window, cx);
        if event.button == MouseButton::Left {
            self.drag = Some(DragMode::MinimapPan);
            self.pan_camera_from_minimap(event.position, cx);
        }
    }

    fn on_minimap_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if matches!(self.drag, Some(DragMode::MinimapPan)) {
            self.pan_camera_from_minimap(event.position, cx);
        }
    }

    fn on_minimap_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if matches!(self.drag, Some(DragMode::MinimapPan)) {
            self.drag = None;
            cx.notify();
        }
    }
}

impl Focusable for RtsSchematicView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for RtsSchematicView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_scene_fresh(cx);
        self.sync_value_input_if_needed(window, cx);

        // Initial zoom-to-fit on frame 1 using window viewport size
        if !self.has_initial_fit {
            let vp = window.viewport_size();
            let vw: f32 = vp.width.into();
            if vw > 100.0 {
                let init_bounds = Bounds::new(point(px(0.0), px(0.0)), vp);
                self.canvas_bounds.set(init_bounds);
                self.camera.fit_world(init_bounds, self.scene.world_bounds);
                self.has_initial_fit = true;
            }
        }

        let canvas_bounds_cell = self.canvas_bounds.clone();
        let minimap_bounds_cell = self.minimap_bounds.clone();
        let main_bounds_for_mini = self.canvas_bounds.get();
        let scene_for_main = self.scene.clone();
        let ki_syms_for_main = self.ki_syms.clone();
        let camera_snap = self.camera;
        let is_dark_snap = self.is_dark;
        let selected_unit_snap = self.selected_unit;
        let hovered_unit_snap = self.hovered_unit;
        let highlighted_net_snap = self.highlighted_net;
        let hovered_net_snap = self.hovered_net;
        let focused_erc_snap = self.focused_erc_key.clone();

        let scene_for_mini = self.scene.clone();

        // Main full-bleed schematic canvas
        let main_canvas = canvas(
            move |bounds, _window, _cx| {
                canvas_bounds_cell.set(bounds);
                bounds
            },
            move |bounds, _, window, cx| {
                let st = CanvasPaintState {
                    scene: &scene_for_main,
                    ki_syms: &ki_syms_for_main,
                    camera: camera_snap,
                    is_dark: is_dark_snap,
                    selected_unit: selected_unit_snap,
                    hovered_unit: hovered_unit_snap,
                    highlighted_net: highlighted_net_snap,
                    hovered_net: hovered_net_snap,
                    focused_erc_key: focused_erc_snap.as_deref(),
                };
                paint_rts_canvas(bounds, &st, window, cx);
            },
        )
        .size_full();

        // Corner Minimap canvas
        let minimap_canvas = canvas(
            move |bounds, _window, _cx| {
                minimap_bounds_cell.set(bounds);
                bounds
            },
            move |bounds, _, window, _cx| {
                let st = MinimapPaintState {
                    scene: &scene_for_mini,
                    camera: camera_snap,
                    main_viewport_bounds: main_bounds_for_mini,
                    is_dark: is_dark_snap,
                    selected_unit: selected_unit_snap,
                    highlighted_net: highlighted_net_snap,
                };
                paint_minimap(bounds, &st, window);
            },
        )
        .size_full();

        let dark = self.is_dark;
        let hud_border: Hsla = if dark {
            rgba(0x334155CC).into()
        } else {
            rgba(0xCBD5E1EE).into()
        };
        let hud_bg: Hsla = if dark {
            rgba(0x0B1120E6).into()
        } else {
            rgba(0xFFFFFFEE).into()
        };
        let muted: Hsla = cx.theme().muted_foreground;

        let top_bar = self.render_top_tactical_bar(window, cx);
        let active_drawer_ui = self.render_active_drawer(window, cx);
        let part_hud_ui = self.render_part_details_hud(window, cx);
        let zoom_pct = (self.camera.zoom * 100.0).round() as i32;

        div()
            .id("rts-schematic-root")
            .key_context("RtsSchematicRoot")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_fit_view))
            .on_action(cx.listener(Self::on_rotate_selected))
            .on_action(cx.listener(Self::on_clear_highlight))
            .on_action(cx.listener(Self::on_open_command_palette))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_canvas_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_canvas_mouse_down))
            .on_mouse_move(cx.listener(Self::on_canvas_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_canvas_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_canvas_mouse_up))
            .on_scroll(cx.listener(Self::on_canvas_scroll))
            .on_pinch(cx.listener(Self::on_canvas_pinch))
            .size_full()
            .relative()
            .overflow_hidden()
            .child(main_canvas)
            // Floating Top Tactical Bar
            .child(top_bar)
            // Floating Side Tactical Drawer (ERC / Review Pins / Nets)
            .children(active_drawer_ui)
            // Floating Bottom-Left RTS Part Details HUD Card
            .children(part_hud_ui)
            // Floating Bottom-Right Corner Minimap HUD
            .child(
                div()
                    .id("rts-minimap-hud")
                    .occlude()
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_pinch(|_, _, cx| cx.stop_propagation())
                    .absolute()
                    .right_3()
                    .bottom_3()
                    .w(px(270.0))
                    .h(px(178.0))
                    .rounded_lg()
                    .border_1()
                    .border_color(hud_border)
                    .bg(hud_bg)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .px_2p5()
                            .py_1()
                            .border_b_1()
                            .border_color(hud_border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(muted)
                                    .child("TACTICAL MINIMAP"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!("{zoom_pct}% • Drag to pan")),
                            ),
                    )
                    .child(
                        div()
                            .id("rts-minimap-surface")
                            .flex_1()
                            .size_full()
                            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_minimap_mouse_down))
                            .on_mouse_move(cx.listener(Self::on_minimap_mouse_move))
                            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_minimap_mouse_up))
                            .child(minimap_canvas),
                    ),
            )
    }
}

fn main() {
    let fixture_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_FIXTURE));
    let sock_path = resolve_socket_path(None);

    let session = DocumentSession::open(&fixture_path)
        .unwrap_or_else(|err| panic!("failed to load circuit {}: {err:#}", fixture_path.display()));

    let app = gpui_kit::platform::application().with_assets(gpui_kit::assets::Assets);
    app.run(move |cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);

        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_window_closed(|cx, _window_id| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-k", OpenCommandPalette, None),
            KeyBinding::new("cmd-z", Undo, Some("RtsSchematicRoot")),
            KeyBinding::new("cmd-shift-z", Redo, Some("RtsSchematicRoot")),
            KeyBinding::new("cmd-s", Save, Some("RtsSchematicRoot")),
            KeyBinding::new("f", FitView, Some("RtsSchematicRoot")),
            KeyBinding::new("r", RotateSelected, Some("RtsSchematicRoot")),
            KeyBinding::new("escape", ClearHighlight, Some("RtsSchematicRoot")),
        ]);

        let doc = cx.new(|_| CircuitDocument::new(session, sock_path.clone(), false));
        let ipc_active = match start_ipc_server(sock_path.clone(), doc.clone(), cx) {
            Ok(active) => active,
            Err(err) => {
                eprintln!("circuit-gui: IPC startup failed: {err:#}");
                false
            }
        };
        doc.update(cx, |d, cx| {
            d.ipc_active = ipc_active;
            cx.notify();
        });

        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1440.0), px(900.0)),
                cx,
            ))),
            ..Default::default()
        };

        let _ = gpui_kit::open_window(window_options, cx, |window, cx| {
            let view = cx.new(|cx| RtsSchematicView::new(doc, window, cx));
            let focus = view.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            view
        });
    });
}
