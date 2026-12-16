mod ipc_server;
mod panels;
mod state;

use circuit_core::{DocumentSession, ErcSeverity, ReviewStatus, resolve_socket_path};
use gpui_kit::base::Disableable;
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::dock::{
    DockArea, DockLayout, DockPlacement, DockSkin, PanelId, panel_handle,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::theme::{ActiveTheme, Theme, ThemeMode};
use gpui_kit::component::{Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use ipc_server::{CircuitDocument, start_ipc_server};
use panels::bom::{BomPanel, CancelInlineEdit};
use panels::bottom::{ErcPanel, ReviewPinsPanel};
use panels::connectivity::ConnectivityPanel;
use panels::inspector::InspectorPanel;
use panels::outline::OutlinePanel;
use state::{FocusTargetPanel, Selection, WorkbenchState, unit_display_label};
use std::path::PathBuf;
use std::rc::Rc;
use uuid::Uuid;

gpui_kit::actions!(
    circuit_workbench,
    [Undo, Redo, Save, OpenCommandPalette]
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
    ToggleTheme,
    Undo,
    Redo,
    Save,
}

struct WorkbenchApp {
    doc: Entity<CircuitDocument>,
    wb: Entity<WorkbenchState>,
    dock_area: Entity<DockArea>,
    _dock_skin: Rc<DockSkin>,
    bom_panel_id: PanelId,
    conn_panel_id: PanelId,
    erc_panel_id: PanelId,
    rpins_panel_id: PanelId,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl WorkbenchApp {
    fn new(
        doc: Entity<CircuitDocument>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let wb = cx.new(|_| WorkbenchState::new());

        let (dock_area, dock_skin) = DockSkin::dock_area("workbench-dock", Some(1), window, cx);

        let outline = cx.new(|cx| OutlinePanel::new(doc.clone(), wb.clone(), cx));
        let bom = cx.new(|cx| BomPanel::new(doc.clone(), wb.clone(), window, cx));
        let conn = cx.new(|cx| ConnectivityPanel::new(doc.clone(), wb.clone(), window, cx));
        let inspector = cx.new(|cx| InspectorPanel::new(doc.clone(), wb.clone(), window, cx));
        let erc = cx.new(|cx| ErcPanel::new(doc.clone(), wb.clone(), cx));
        let rpins = cx.new(|cx| ReviewPinsPanel::new(doc.clone(), wb.clone(), window, cx));

        let outline_handle = panel_handle(outline);
        let bom_handle = panel_handle(bom);
        let conn_handle = panel_handle(conn);
        let inspector_handle = panel_handle(inspector);
        let erc_handle = panel_handle(erc);
        let rpins_handle = panel_handle(rpins);

        let bom_panel_id = bom_handle.panel_id(cx);
        let conn_panel_id = conn_handle.panel_id(cx);
        let erc_panel_id = erc_handle.panel_id(cx);
        let rpins_panel_id = rpins_handle.panel_id(cx);

        dock_area.update(cx, |area, cx| {
            area.set_center(
                DockLayout::tabs()
                    .panel_view(bom_handle, cx)
                    .panel_view(conn_handle, cx)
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
            area.set_dock_size(DockPlacement::Left, px(265.), window, cx);

            area.set_dock(
                DockPlacement::Right,
                DockLayout::tabs().panel_view(inspector_handle, cx),
                window,
                cx,
            );
            area.set_dock_size(DockPlacement::Right, px(365.), window, cx);

            area.set_dock(
                DockPlacement::Bottom,
                DockLayout::tabs()
                    .panel_view(erc_handle, cx)
                    .panel_view(rpins_handle, cx)
                    .active_index(0),
                window,
                cx,
            );
            area.set_dock_size(DockPlacement::Bottom, px(215.), window, cx);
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
            bom_panel_id,
            conn_panel_id,
            erc_panel_id,
            rpins_panel_id,
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![doc_sub, wb_sub],
        }
    }

    fn flush_pending_panel_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending = self.wb.update(cx, |w, _| w.pending_panel_focus.take());
        if let Some(target) = pending {
            let panel_id = match target {
                FocusTargetPanel::Bom => self.bom_panel_id,
                FocusTargetPanel::Connectivity => self.conn_panel_id,
                FocusTargetPanel::Erc => self.erc_panel_id,
                FocusTargetPanel::ReviewPins => self.rpins_panel_id,
            };
            self.dock_area.update(cx, |area, cx| {
                area.select_panel(panel_id, window, cx);
            });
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

        let circuit = self.doc.read(cx).session.circuit.clone();
        let erc = self.doc.read(cx).session.erc();

        // Build grouped palette entries and parallel action lookup table indexed by IndexPath(section, row)
        let mut action_groups: Vec<Vec<PaletteAction>> = Vec::new();
        let mut groups: Vec<(String, Vec<(String, Vec<String>, IconName)>)> = Vec::new();

        // Group 0: Blocks
        let mut block_items = Vec::new();
        let mut block_actions = Vec::new();
        for b in &circuit.blocks {
            block_items.push((
                format!("Block: {}", b.name),
                vec!["block".to_string(), b.name.clone()],
                IconName::Folder,
            ));
            block_actions.push(PaletteAction::SelectBlock(b.id));
        }
        groups.push(("Blocks".to_string(), block_items));
        action_groups.push(block_actions);

        // Group 1: Components & Units
        let mut comp_items = Vec::new();
        let mut comp_actions = Vec::new();
        for c in &circuit.components {
            comp_items.push((
                format!("{} — {} ({})", c.refdes, c.value, c.assembly_bucket.label()),
                vec![
                    c.refdes.clone(),
                    c.value.clone(),
                    c.footprint.clone(),
                    c.lcsc.clone().unwrap_or_default(),
                ],
                IconName::Cpu,
            ));
            comp_actions.push(PaletteAction::SelectComponent(c.id));
            if c.units.len() > 1 {
                for u in &c.units {
                    let ulabel = unit_display_label(c, u);
                    let bname = u
                        .block_id
                        .and_then(|id| circuit.block_name(id))
                        .unwrap_or("Unassigned");
                    comp_items.push((
                        format!("Unit {ulabel} — {} [{bname}]", c.value),
                        vec![ulabel, c.refdes.clone(), bname.to_string()],
                        IconName::Cpu,
                    ));
                    comp_actions.push(PaletteAction::SelectUnit {
                        component_id: c.id,
                        unit_id: u.id,
                    });
                }
            }
        }
        groups.push(("Components & Units".to_string(), comp_items));
        action_groups.push(comp_actions);

        // Group 2: Nets & Power Rails
        let mut net_items = Vec::new();
        let mut net_actions = Vec::new();
        for n in &circuit.nets {
            let tag = if n.is_power_rail { "Power Rail" } else { "Net" };
            net_items.push((
                format!("{tag}: {}", n.name),
                vec!["net".to_string(), tag.to_string(), n.name.clone()],
                IconName::GitBranch,
            ));
            net_actions.push(PaletteAction::SelectNet(n.id));
        }
        groups.push(("Nets & Power Rails".to_string(), net_items));
        action_groups.push(net_actions);

        // Group 3: ERC Diagnostics
        let mut erc_items = Vec::new();
        let mut erc_actions = Vec::new();
        for (ix, d) in erc.iter().enumerate() {
            erc_items.push((
                format!("[{:?}] {} — {}", d.severity, d.code, d.message),
                vec!["erc".to_string(), d.code.clone(), d.key.clone()],
                IconName::TriangleAlert,
            ));
            erc_actions.push(PaletteAction::JumpErc(ix));
        }
        if !erc_items.is_empty() {
            groups.push(("ERC Diagnostics".to_string(), erc_items));
            action_groups.push(erc_actions);
        }

        // Group 4: Review Pins
        let mut rp_items = Vec::new();
        let mut rp_actions = Vec::new();
        for (ix, rp) in circuit.review_pins.iter().enumerate() {
            rp_items.push((
                format!("Review ({:?}): {}", rp.owner, rp.title),
                vec!["review".to_string(), "pin".to_string(), rp.title.clone()],
                IconName::MessageSquare,
            ));
            rp_actions.push(PaletteAction::JumpReviewPin(ix));
        }
        if !rp_items.is_empty() {
            groups.push(("Review Pins".to_string(), rp_items));
            action_groups.push(rp_actions);
        }

        // Group 5: Actions
        groups.push((
            "Workbench Actions".to_string(),
            vec![
                (
                    "Undo last document edit".to_string(),
                    vec!["undo".to_string()],
                    IconName::Undo2,
                ),
                (
                    "Redo document edit".to_string(),
                    vec!["redo".to_string()],
                    IconName::Redo2,
                ),
                (
                    "Save circuit to disk".to_string(),
                    vec!["save".to_string()],
                    IconName::Save,
                ),
                (
                    "Switch to BOM / Components tab".to_string(),
                    vec!["bom".to_string(), "components".to_string()],
                    IconName::Table,
                ),
                (
                    "Switch to Net / Pin Connectivity tab".to_string(),
                    vec!["net".to_string(), "connectivity".to_string(), "pins".to_string()],
                    IconName::GitBranch,
                ),
                (
                    "Switch to ERC Diagnostics tab".to_string(),
                    vec!["erc".to_string(), "diagnostics".to_string(), "errors".to_string()],
                    IconName::TriangleAlert,
                ),
                (
                    "Switch to Review Pins tab".to_string(),
                    vec!["review".to_string(), "pins".to_string(), "comments".to_string()],
                    IconName::MessageSquare,
                ),
                (
                    "Toggle Dark / Light theme".to_string(),
                    vec!["theme".to_string(), "dark".to_string(), "light".to_string()],
                    IconName::SunMoon,
                ),
            ],
        ));
        action_groups.push(vec![
            PaletteAction::Undo,
            PaletteAction::Redo,
            PaletteAction::Save,
            PaletteAction::FocusPanel(FocusTargetPanel::Bom),
            PaletteAction::FocusPanel(FocusTargetPanel::Connectivity),
            PaletteAction::FocusPanel(FocusTargetPanel::Erc),
            PaletteAction::FocusPanel(FocusTargetPanel::ReviewPins),
            PaletteAction::ToggleTheme,
        ]);

        let action_groups = Rc::new(action_groups);
        let groups = Rc::new(groups);
        let doc = self.doc.clone();
        let wb = self.wb.clone();
        let root_focus = self.focus_handle.clone();

        window.open_dialog(cx, move |dialog, _window, _cx| {
            let cmd_state = cmd_state.clone();
            let groups = groups.clone();
            let action_groups = action_groups.clone();
            let doc = doc.clone();
            let wb = wb.clone();
            let root_focus = root_focus.clone();

            let mut cmd = Command::new(&cmd_state)
                .placeholder("Jump to Block, Component, Unit (U1A..U1E), Net, ERC, or Action...")
                .highlight_matches(true)
                .max_h(px(380.))
                .bordered(false)
                .on_confirm(move |ix_path, window, cx| {
                    if let Some(action) = action_groups
                        .get(ix_path.section)
                        .and_then(|g| g.get(ix_path.row))
                        .cloned()
                    {
                        match action {
                            PaletteAction::SelectBlock(id) => {
                                wb.update(cx, |w, cx| {
                                    w.block_filter = Some(id);
                                    w.select_and_focus(
                                        Selection::Block(id),
                                        FocusTargetPanel::Bom,
                                        cx,
                                    );
                                });
                            }
                            PaletteAction::SelectComponent(id) => {
                                wb.update(cx, |w, cx| {
                                    w.block_filter = None;
                                    w.select_and_focus(
                                        Selection::Component(id),
                                        FocusTargetPanel::Bom,
                                        cx,
                                    );
                                });
                            }
                            PaletteAction::SelectUnit {
                                component_id,
                                unit_id,
                            } => {
                                wb.update(cx, |w, cx| {
                                    w.select_and_focus(
                                        Selection::Unit {
                                            component_id,
                                            unit_id,
                                        },
                                        FocusTargetPanel::Connectivity,
                                        cx,
                                    );
                                });
                            }
                            PaletteAction::SelectNet(id) => {
                                wb.update(cx, |w, cx| {
                                    w.net_filter = Some(id);
                                    w.select_and_focus(
                                        Selection::Net(id),
                                        FocusTargetPanel::Connectivity,
                                        cx,
                                    );
                                });
                            }
                            PaletteAction::JumpErc(ix) => {
                                let circuit = doc.read(cx).session.circuit.clone();
                                let diags = doc.read(cx).session.erc();
                                if let Some(diag) = diags.get(ix) {
                                    wb.update(cx, |w, cx| {
                                        w.jump_to_diagnostic(&circuit, diag, cx);
                                    });
                                }
                            }
                            PaletteAction::JumpReviewPin(ix) => {
                                let circuit = doc.read(cx).session.circuit.clone();
                                if let Some(rp) = circuit.review_pins.get(ix) {
                                    wb.update(cx, |w, cx| {
                                        w.jump_to_review_pin(&circuit, rp, cx);
                                    });
                                }
                            }
                            PaletteAction::FocusPanel(panel) => {
                                wb.update(cx, |w, cx| {
                                    w.pending_panel_focus = Some(panel);
                                    cx.notify();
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
                                doc.update(cx, |d, cx| {
                                    d.undo(cx);
                                });
                            }
                            PaletteAction::Redo => {
                                doc.update(cx, |d, cx| {
                                    d.redo(cx);
                                });
                            }
                            PaletteAction::Save => {
                                doc.update(cx, |d, cx| {
                                    let _ = d.save(cx);
                                });
                            }
                        }
                    }
                    window.close_dialog(cx);
                    root_focus.focus(window, cx);
                });

            for (label, items) in groups.iter() {
                let mut grp = CommandGroup::new().label(label.clone());
                for (item_label, keywords, icon) in items {
                    grp = grp.item(
                        CommandItem::new()
                            .label(item_label.clone())
                            .keywords(keywords.clone())
                            .icon(icon.clone()),
                    );
                }
                cmd = cmd.group(grp);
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

impl Focusable for WorkbenchApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for WorkbenchApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.flush_pending_panel_focus(window, cx);

        let theme = cx.theme();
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

        let dirty = session.dirty;
        let can_undo = session.can_undo();
        let can_redo = session.can_redo();
        let undo_depth = session.undo_stack.len();
        let last_event = session
            .last_event
            .clone()
            .unwrap_or_else(|| "Ready".to_string());
        let ipc_badge = if doc_ref.ipc_active {
            format!("IPC Live ({})", doc_ref.ipc_socket_path.display())
        } else {
            "IPC Off".to_string()
        };

        let is_dark = theme.mode.is_dark();

        v_flex()
            .key_context("WorkbenchRoot")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_open_command_palette))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            // Top Workbench Toolbar
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_sm().font_semibold().child(circuit.name.clone()))
                            .child(Badge::new().child("proto/workbench"))
                            .child(Badge::new().child(format!("rev {}", circuit.revision)))
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .text_xs()
                                    .font_semibold()
                                    .bg(if dirty { theme.warning } else { theme.secondary })
                                    .text_color(if dirty {
                                        theme.warning_foreground
                                    } else {
                                        theme.secondary_foreground
                                    })
                                    .child(if dirty { "● Dirty" } else { "Clean" }),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .text_xs()
                                    .bg(if doc_ref.ipc_active {
                                        theme.info
                                    } else {
                                        theme.muted
                                    })
                                    .text_color(if doc_ref.ipc_active {
                                        theme.info_foreground
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .child(ipc_badge),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(
                                Button::new("theme-toggle-btn")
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
                                Button::new("cmd-palette-btn")
                                    .label("⌘K Quick Jump")
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_command_palette(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("undo-btn")
                                    .label(format!("Undo ({undo_depth})"))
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
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_3()
                            .child(format!(
                                "{} Blocks • {} Components • {} Units • {} Nets",
                                circuit.blocks.len(),
                                circuit.components.len(),
                                circuit.total_units(),
                                circuit.nets.len()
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
        cx.bind_keys([
            KeyBinding::new("cmd-z", Undo, Some("WorkbenchRoot")),
            KeyBinding::new("cmd-shift-z", Redo, Some("WorkbenchRoot")),
            KeyBinding::new("cmd-s", Save, Some("WorkbenchRoot")),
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
            let view = cx.new(|cx| WorkbenchApp::new(doc, window, cx));
            let focus = view.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            view
        });
    });
}
