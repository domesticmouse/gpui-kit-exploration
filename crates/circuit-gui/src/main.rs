mod ipc_server;
mod kicad_sym;
mod panels;
mod schematic_router;
mod state;

use circuit_core::{DocumentSession, ErcSeverity, ReviewStatus, resolve_socket_path};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::dock::{
    DockArea, DockLayout, DockPlacement, DockSkin, PanelId, panel_handle,
};
use gpui_kit::component::theme::{ActiveTheme, Theme, ThemeMode};
use gpui_kit::component::{Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use ipc_server::{CircuitDocument, start_ipc_server};
use panels::bom::{BomPanel, CancelInlineEdit};
use panels::bottom::{ErcPanel, ReviewPinsPanel};
use panels::canvas::HybridCanvasPanel;
use panels::inspector::InspectorPanel;
use panels::outline::OutlinePanel;
use state::{
    CanvasFocusRequest, FocusTargetPanel, Selection, WorkbenchState, unit_display_label,
};
use std::path::PathBuf;
use std::rc::Rc;
use uuid::Uuid;

gpui_kit::actions!(
    circuit_hybrid,
    [Undo, Redo, Save, OpenCommandPalette, Quit]
);

const DEFAULT_FIXTURE: &str =
    "fixtures/envelope-follower-u1/envelope_follower_u1.circuit.yaml";

#[derive(Clone)]
enum PaletteAction {
    SelectBlock(Uuid),
    SelectComponent(Uuid),
    SelectUnit { component_id: Uuid, unit_id: Uuid },
    SelectNet(Uuid),
    JumpErc(usize),
    JumpReviewPin(usize),
    FocusPanel(FocusTargetPanel),
    FitCanvas,
    ToggleTheme,
    Undo,
    Redo,
    Save,
}

struct HybridCanvasApp {
    doc: Entity<CircuitDocument>,
    wb: Entity<WorkbenchState>,
    dock_area: Entity<DockArea>,
    _dock_skin: Rc<DockSkin>,
    canvas_panel_id: PanelId,
    bom_panel_id: PanelId,
    erc_panel_id: PanelId,
    rpins_panel_id: PanelId,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl HybridCanvasApp {
    fn new(
        doc: Entity<CircuitDocument>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let wb = cx.new(|_| WorkbenchState::new());

        let (dock_area, dock_skin) = DockSkin::dock_area("hybrid-canvas-dock", Some(1), window, cx);

        let outline = cx.new(|cx| OutlinePanel::new(doc.clone(), wb.clone(), cx));
        let canvas_panel = cx.new(|cx| HybridCanvasPanel::new(doc.clone(), wb.clone(), window, cx));
        let bom = cx.new(|cx| BomPanel::new(doc.clone(), wb.clone(), window, cx));
        let inspector = cx.new(|cx| InspectorPanel::new(doc.clone(), wb.clone(), window, cx));
        let erc = cx.new(|cx| ErcPanel::new(doc.clone(), wb.clone(), cx));
        let rpins = cx.new(|cx| ReviewPinsPanel::new(doc.clone(), wb.clone(), window, cx));

        let outline_handle = panel_handle(outline);
        let canvas_handle = panel_handle(canvas_panel);
        let bom_handle = panel_handle(bom);
        let inspector_handle = panel_handle(inspector);
        let erc_handle = panel_handle(erc);
        let rpins_handle = panel_handle(rpins);

        let canvas_panel_id = canvas_handle.panel_id(cx);
        let bom_panel_id = bom_handle.panel_id(cx);
        let erc_panel_id = erc_handle.panel_id(cx);
        let rpins_panel_id = rpins_handle.panel_id(cx);

        dock_area.update(cx, |area, cx| {
            area.set_center(
                DockLayout::tabs()
                    .panel_view(canvas_handle, cx)
                    .panel_view(bom_handle, cx)
                    .active_index(0),
                window,
                cx,
            );
            area.set_dock(
                DockPlacement::Left,
                DockLayout::tabs().panel_view(outline_handle, cx),
                window,
                cx,
            );
            area.set_dock_size(DockPlacement::Left, px(245.), window, cx);

            area.set_dock(
                DockPlacement::Right,
                DockLayout::tabs().panel_view(inspector_handle, cx),
                window,
                cx,
            );
            area.set_dock_size(DockPlacement::Right, px(345.), window, cx);

            area.set_dock(
                DockPlacement::Bottom,
                DockLayout::tabs()
                    .panel_view(erc_handle, cx)
                    .panel_view(rpins_handle, cx)
                    .active_index(0),
                window,
                cx,
            );
            area.set_dock_size(DockPlacement::Bottom, px(195.), window, cx);
        });

        let doc_sub = cx.observe(&doc, |_this, _doc, cx| {
            cx.notify();
        });
        let wb_sub = cx.observe(&wb, |_this, _wb, cx| {
            cx.notify();
        });

        Self {
            doc,
            wb,
            dock_area,
            _dock_skin: dock_skin,
            canvas_panel_id,
            bom_panel_id,
            erc_panel_id,
            rpins_panel_id,
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![doc_sub, wb_sub],
        }
    }

    fn on_undo(&mut self, _: &Undo, _window: &mut Window, cx: &mut Context<Self>) {
        self.doc.update(cx, |doc, cx| {
            doc.undo(cx);
        });
    }

    fn on_redo(&mut self, _: &Redo, _window: &mut Window, cx: &mut Context<Self>) {
        self.doc.update(cx, |doc, cx| {
            doc.redo(cx);
        });
    }

    fn on_save(&mut self, _: &Save, _window: &mut Window, cx: &mut Context<Self>) {
        self.doc.update(cx, |doc, cx| {
            if let Err(err) = doc.save(cx) {
                eprintln!("circuit-gui: save failed: {err:#}");
            }
        });
    }

    fn on_open_command_palette(
        &mut self,
        _: &OpenCommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_command_palette(window, cx);
    }

    fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cmd_state = cx.new(|cx| CommandState::new(window, cx));
        cmd_state.update(cx, |s, cx| s.focus(window, cx));

        let (groups, actions_map) = {
            let doc_ref = self.doc.read(cx);
            let circuit = &doc_ref.session.circuit;
            let erc = doc_ref.session.erc();

            let mut groups: Vec<CommandGroup> = Vec::new();
            let mut actions_map: Vec<Vec<PaletteAction>> = Vec::new();

            // 1. Actions & Views
            let mut act_group = CommandGroup::new().label("Actions & Views");
            let mut act_items = Vec::new();
            let quick_actions = [
                ("Fit Sheet Canvas", "zoom fit reset view", IconName::Maximize2, PaletteAction::FitCanvas),
                ("Focus Sheet Canvas", "canvas schematic visual", IconName::Compass, PaletteAction::FocusPanel(FocusTargetPanel::Canvas)),
                ("Focus BOM Table", "bom parts table", IconName::Table, PaletteAction::FocusPanel(FocusTargetPanel::Bom)),
                ("Focus ERC Drawer", "erc diagnostics errors", IconName::TriangleAlert, PaletteAction::FocusPanel(FocusTargetPanel::Erc)),
                ("Focus Review Pins", "review pins comments", IconName::MessageSquare, PaletteAction::FocusPanel(FocusTargetPanel::ReviewPins)),
                ("Toggle Light / Dark Theme", "theme dark light", IconName::SunMoon, PaletteAction::ToggleTheme),
                ("Undo Last Action", "undo cmd-z", IconName::Undo2, PaletteAction::Undo),
                ("Redo Action", "redo cmd-shift-z", IconName::Redo2, PaletteAction::Redo),
                ("Save Circuit & Layout", "save disk yaml", IconName::Save, PaletteAction::Save),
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

            // 2. ERC Diagnostics
            let active_erc: Vec<(usize, &circuit_core::ErcDiagnostic)> = erc
                .iter()
                .enumerate()
                .filter(|(_, d)| !d.waived)
                .collect();
            if !active_erc.is_empty() {
                let mut g = CommandGroup::new().label("ERC Diagnostics");
                let mut acts = Vec::new();
                for (idx, d) in active_erc {
                    g = g.item(
                        CommandItem::new()
                            .label(format!("{} — {}", d.code, d.message))
                            .keywords(vec!["erc".to_string(), d.code.clone(), d.key.clone()])
                            .icon(IconName::TriangleAlert),
                    );
                    acts.push(PaletteAction::JumpErc(idx));
                }
                groups.push(g);
                actions_map.push(acts);
            }

            // 3. Review Pins
            if !circuit.review_pins.is_empty() {
                let mut g = CommandGroup::new().label("Review Pins");
                let mut acts = Vec::new();
                for (idx, rp) in circuit.review_pins.iter().enumerate() {
                    g = g.item(
                        CommandItem::new()
                            .label(format!("{} ({:?})", rp.title, rp.owner))
                            .keywords(vec!["review".to_string(), "pin".to_string()])
                            .icon(IconName::MessageSquare),
                    );
                    acts.push(PaletteAction::JumpReviewPin(idx));
                }
                groups.push(g);
                actions_map.push(acts);
            }

            // 4. Blocks
            let mut blk_group = CommandGroup::new().label("Blocks");
            let mut blk_acts = Vec::new();
            for b in &circuit.blocks {
                blk_group = blk_group.item(
                    CommandItem::new()
                        .label(b.name.clone())
                        .keywords(vec!["block".to_string()])
                        .icon(IconName::Folder),
                );
                blk_acts.push(PaletteAction::SelectBlock(b.id));
            }
            groups.push(blk_group);
            actions_map.push(blk_acts);

            // 5. Units & Components
            let mut comp_group = CommandGroup::new().label("Units & Components");
            let mut comp_acts = Vec::new();
            for c in &circuit.components {
                if c.units.len() > 1 {
                    for u in &c.units {
                        let lbl = unit_display_label(c, u);
                        comp_group = comp_group.item(
                            CommandItem::new()
                                .label(format!("{lbl} — {}", c.value))
                                .keywords(vec![c.refdes.clone(), c.value.clone()])
                                .icon(IconName::Cpu),
                        );
                        comp_acts.push(PaletteAction::SelectUnit {
                            component_id: c.id,
                            unit_id: u.id,
                        });
                    }
                } else {
                    comp_group = comp_group.item(
                        CommandItem::new()
                            .label(format!("{} — {}", c.refdes, c.value))
                            .keywords(vec![c.refdes.clone(), c.value.clone()])
                            .icon(IconName::Cpu),
                    );
                    comp_acts.push(PaletteAction::SelectComponent(c.id));
                }
            }
            groups.push(comp_group);
            actions_map.push(comp_acts);

            // 6. Nets
            let mut net_group = CommandGroup::new().label("Nets");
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
                net_acts.push(PaletteAction::SelectNet(n.id));
            }
            groups.push(net_group);
            actions_map.push(net_acts);

            (groups, actions_map)
        };

        let doc_handle = self.doc.clone();
        let wb_handle = self.wb.clone();
        let root_focus = self.focus_handle.clone();

        window.open_dialog(cx, move |dialog, _, _| {
            let doc_handle = doc_handle.clone();
            let wb_handle = wb_handle.clone();
            let root_focus = root_focus.clone();
            let actions_map = actions_map.clone();
            let mut cmd = Command::new(&cmd_state)
                .placeholder("Jump to Block, Unit, Net, ERC, Review Pin, or Action...")
                .on_confirm(move |path, window, cx| {
                    if let Some(action) = actions_map
                        .get(path.section)
                        .and_then(|sec| sec.get(path.row))
                        .cloned()
                    {
                        match action {
                            PaletteAction::SelectBlock(id) => {
                                wb_handle.update(cx, |wb, cx| {
                                    wb.select_and_focus(
                                        Selection::Block(id),
                                        FocusTargetPanel::Canvas,
                                        cx,
                                    );
                                });
                            }
                            PaletteAction::SelectComponent(id) => {
                                wb_handle.update(cx, |wb, cx| {
                                    wb.select_and_focus(
                                        Selection::Component(id),
                                        FocusTargetPanel::Canvas,
                                        cx,
                                    );
                                });
                            }
                            PaletteAction::SelectUnit {
                                component_id,
                                unit_id,
                            } => {
                                wb_handle.update(cx, |wb, cx| {
                                    wb.select_and_focus(
                                        Selection::Unit {
                                            component_id,
                                            unit_id,
                                        },
                                        FocusTargetPanel::Canvas,
                                        cx,
                                    );
                                });
                            }
                            PaletteAction::SelectNet(id) => {
                                wb_handle.update(cx, |wb, cx| {
                                    wb.select_and_focus(
                                        Selection::Net(id),
                                        FocusTargetPanel::Canvas,
                                        cx,
                                    );
                                });
                            }
                            PaletteAction::JumpErc(idx) => {
                                let (circuit, diag) = {
                                    let d = doc_handle.read(cx);
                                    (d.session.circuit.clone(), d.session.erc().get(idx).cloned())
                                };
                                if let Some(diag) = diag {
                                    wb_handle.update(cx, |wb, cx| {
                                        wb.jump_to_diagnostic(&circuit, &diag, cx);
                                    });
                                }
                            }
                            PaletteAction::JumpReviewPin(idx) => {
                                let (circuit, rp) = {
                                    let d = doc_handle.read(cx);
                                    (
                                        d.session.circuit.clone(),
                                        d.session.circuit.review_pins.get(idx).cloned(),
                                    )
                                };
                                if let Some(rp) = rp {
                                    wb_handle.update(cx, |wb, cx| {
                                        wb.jump_to_review_pin(&circuit, &rp, cx);
                                    });
                                }
                            }
                            PaletteAction::FocusPanel(panel) => {
                                wb_handle.update(cx, |wb, cx| {
                                    wb.pending_panel_focus = Some(panel);
                                    cx.notify();
                                });
                            }
                            PaletteAction::FitCanvas => {
                                wb_handle.update(cx, |wb, cx| {
                                    wb.request_canvas_focus(CanvasFocusRequest::FitAll, cx);
                                });
                            }
                            PaletteAction::ToggleTheme => {
                                let next = if cx.theme().mode.is_dark() {
                                    ThemeMode::Light
                                } else {
                                    ThemeMode::Dark
                                };
                                Theme::change(next, Some(window), cx);
                            }
                            PaletteAction::Undo => {
                                doc_handle.update(cx, |d, cx| {
                                    d.undo(cx);
                                });
                            }
                            PaletteAction::Redo => {
                                doc_handle.update(cx, |d, cx| {
                                    d.redo(cx);
                                });
                            }
                            PaletteAction::Save => {
                                doc_handle.update(cx, |d, cx| {
                                    let _ = d.save(cx);
                                });
                            }
                        }
                    }
                    window.close_dialog(cx);
                    root_focus.focus(window, cx);
                });

            for g in &groups {
                cmd = cmd.group(g.clone());
            }

            dialog
                .width(px(600.))
                .p_0()
                .overlay_closable(true)
                .close_button(false)
                .child(cmd)
        });
    }
}

impl Focusable for HybridCanvasApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for HybridCanvasApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Consume any cross-pane panel focus request
        if let Some(target) = self.wb.read(cx).pending_panel_focus {
            self.wb.update(cx, |wb, _| {
                wb.pending_panel_focus = None;
            });
            let panel_id = match target {
                FocusTargetPanel::Canvas => self.canvas_panel_id,
                FocusTargetPanel::Bom => self.bom_panel_id,
                FocusTargetPanel::Erc => self.erc_panel_id,
                FocusTargetPanel::ReviewPins => self.rpins_panel_id,
            };
            self.dock_area.update(cx, |area, cx| {
                area.select_panel(panel_id, window, cx);
            });
        }

        let theme = cx.theme();
        let bg = theme.background;
        let fg = theme.foreground;
        let border = theme.border;
        let muted = theme.muted_foreground;
        let is_dark = theme.mode.is_dark();

        let doc_ref = self.doc.read(cx);
        let session = &doc_ref.session;
        let circuit = &session.circuit;
        let erc = session.erc();
        let erc_errors = erc
            .iter()
            .filter(|d| !d.waived && d.severity == ErcSeverity::Error)
            .count();
        let erc_warnings = erc
            .iter()
            .filter(|d| !d.waived && d.severity == ErcSeverity::Warning)
            .count();
        let open_rpins = circuit
            .review_pins
            .iter()
            .filter(|p| p.status == ReviewStatus::Open)
            .count();

        let circuit_name = circuit.name.clone();
        let revision = circuit.revision;
        let dirty = session.dirty;
        let can_undo = session.can_undo();
        let can_redo = session.can_redo();
        let ipc_active = doc_ref.ipc_active;
        let last_event = self
            .wb
            .read(cx)
            .status_message
            .clone()
            .or_else(|| session.last_event.clone())
            .unwrap_or_else(|| "Ready".to_string());
        let block_count = circuit.blocks.len();
        let comp_count = circuit.components.len();
        let unit_count = circuit.total_units();
        let net_count = circuit.nets.len();

        v_flex()
            .key_context("HybridCanvasRoot")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_open_command_palette))
            .size_full()
            .bg(bg)
            .text_color(fg)
            // Top Toolbar
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .border_b_1()
                    .border_color(border)
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_sm().font_semibold().child(circuit_name))
                            .child(Badge::new().child("Prototype C • Hybrid Canvas"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!("rev {revision}")),
                            )
                            .child(Badge::new().child(if dirty { "Dirty" } else { "Clean" }))
                            .child(Badge::new().child(if ipc_active {
                                "IPC Live"
                            } else {
                                "IPC Inactive"
                            })),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(
                                Button::new("cmd-palette-btn")
                                    .label("Cmd+K")
                                    .icon(IconName::Search)
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_command_palette(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("theme-btn")
                                    .icon(IconName::SunMoon)
                                    .label(if is_dark { "Light" } else { "Dark" })
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|_this, _, window, cx| {
                                        let next = if cx.theme().mode.is_dark() {
                                            ThemeMode::Light
                                        } else {
                                            ThemeMode::Dark
                                        };
                                        Theme::change(next, Some(window), cx);
                                    })),
                            )
                            .child(
                                Button::new("undo-btn")
                                    .label("Undo")
                                    .xsmall()
                                    .ghost()
                                    .disabled(!can_undo)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.doc.update(cx, |d, cx| {
                                            d.undo(cx);
                                        });
                                    })),
                            )
                            .child(
                                Button::new("redo-btn")
                                    .label("Redo")
                                    .xsmall()
                                    .ghost()
                                    .disabled(!can_redo)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.doc.update(cx, |d, cx| {
                                            d.redo(cx);
                                        });
                                    })),
                            )
                            .child(
                                Button::new("save-btn")
                                    .label("Save")
                                    .xsmall()
                                    .primary()
                                    .disabled(!dirty)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.doc.update(cx, |d, cx| {
                                            let _ = d.save(cx);
                                        });
                                    })),
                            ),
                    ),
            )
            // Main DockArea
            .child(div().flex_1().overflow_hidden().child(self.dock_area.clone()))
            // Bottom Status Bar
            .child(
                h_flex()
                    .px_3()
                    .py_1()
                    .gap_4()
                    .border_t_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted)
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_3()
                            .child(format!(
                                "{block_count} Blocks • {comp_count} Components • {unit_count} Units • {net_count} Nets"
                            ))
                            .child(format!(
                                "ERC: {erc_errors} err / {erc_warnings} warn • Review Pins: {open_rpins} open"
                            )),
                    )
                    .child(div().truncate().child(format!("Last: {last_event}"))),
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
        cx.on_window_closed(|cx, _window_id| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        cx.on_action(|_: &Quit, cx| {
            cx.quit();
        });

        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-z", Undo, Some("HybridCanvasRoot")),
            KeyBinding::new("cmd-shift-z", Redo, Some("HybridCanvasRoot")),
            KeyBinding::new("cmd-s", Save, Some("HybridCanvasRoot")),
            KeyBinding::new("cmd-k", OpenCommandPalette, None),
            KeyBinding::new("escape", CancelInlineEdit, Some("BomInlineEdit")),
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
            let view = cx.new(|cx| HybridCanvasApp::new(doc, window, cx));
            let focus = view.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            view
        });
    });
}
