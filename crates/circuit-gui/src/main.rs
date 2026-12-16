mod ipc_server;
mod lsp;
mod side_pane;
mod yaml_index;

use circuit_core::{Circuit, DocumentSession, ErcSeverity, ReviewStatus, resolve_socket_path};
use gpui_kit::base::Disableable;
use gpui_kit::base::input::{InputEvent, Position, ShowCompletions, ShowHover};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, InputState};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::theme::{ActiveTheme, Theme, ThemeMode};
use gpui_kit::component::{Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ipc_server::{CircuitDocument, start_ipc_server};
use lsp::{CircuitLspProvider, YamlParseError, build_editor_diagnostics, diagnostic_line};
use std::path::PathBuf;
use std::rc::Rc;
use uuid::Uuid;
use yaml_index::{CursorContext, YamlHighlighter, YamlLineIndex};

gpui_kit::actions!(
    circuit_dual_pane_ide,
    [DocUndo, DocRedo, DocSave, TriggerHover, TriggerComplete]
);

const DEFAULT_FIXTURE: &str =
    "fixtures/envelope-follower-u1/envelope_follower_u1.circuit.yaml";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideTab {
    Outline,
    Topology,
    Erc,
    ReviewPins,
}

pub struct DualPaneIdeApp {
    pub doc: Entity<CircuitDocument>,
    pub editor: Entity<EditorState>,
    pub filter_input: Entity<InputState>,
    pub value_input: Entity<InputState>,
    pub rpin_title_input: Entity<InputState>,
    pub rpin_body_input: Entity<InputState>,
    pub active_tab: SideTab,
    pub selected_component: Option<Uuid>,
    pub selected_unit: Option<(Uuid, Uuid)>,
    pub selected_net: Option<Uuid>,
    pub rewiring_pin: Option<(String, String)>,
    pub yaml_index: YamlLineIndex,
    pub parse_error: Option<YamlParseError>,
    pub cursor_line: usize,
    pub cursor_col: usize,
    pub cursor_context: CursorContext,
    seen_external_gen: u64,
    syncing_from_doc: bool,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl DualPaneIdeApp {
    fn new(doc: Entity<CircuitDocument>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_circuit = doc.read(cx).session.circuit.clone();
        let initial_yaml = serde_yaml_ng::to_string(&initial_circuit)
            .unwrap_or_else(|err| format!("# Failed to serialize circuit: {err}\n"));
        let initial_gen = doc.read(cx).external_sync_gen;
        let yaml_index = YamlLineIndex::build(&initial_yaml);

        let lsp_provider = Rc::new(CircuitLspProvider::new(doc.clone()));
        let editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .default_value(initial_yaml.clone())
                .line_number(true)
                .searchable(true)
                .soft_wrap(false)
                .cursor_surrounding_lines(Some(6));
            state.set_highlighter_factory(
                Rc::new(|_lang| Some(Box::new(YamlHighlighter::new()))),
                cx,
            );
            state.set_highlighter("yaml", cx);
            {
                let lsp = state.lsp_mut();
                lsp.completion_provider = Some(lsp_provider.clone());
                lsp.hover_provider = Some(lsp_provider.clone());
                lsp.inlay_hint_provider = Some(lsp_provider.clone());
                lsp.completion_menu.max_width = px(440.);
            }
            state.refresh(cx);
            state
        });

        let filter_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter blocks, units, values, nets...")
        });
        let value_input = cx.new(|cx| InputState::new(window, cx).placeholder("Component value"));
        let rpin_title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Review pin title..."));
        let rpin_body_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Comment / rationale..."));

        let mut subscriptions = Vec::new();

        // Observe external document changes (IPC batch, side-pane edits, undo/redo, save)
        subscriptions.push(cx.observe_in(&doc, window, |this, doc, window, cx| {
            let ext_gen = doc.read(cx).external_sync_gen;
            if ext_gen != this.seen_external_gen {
                this.seen_external_gen = ext_gen;
                this.sync_editor_from_doc(window, cx);
            } else {
                this.refresh_diagnostics(cx);
            }
            cx.notify();
        }));

        // Subscribe to YAML editor text changes -> live parse + sync to CircuitDocument + Diagnostics
        subscriptions.push(cx.subscribe_in(
            &editor,
            window,
            |this, _editor, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) && !this.syncing_from_doc {
                    this.on_editor_text_changed(cx);
                }
                this.refresh_cursor_context(cx);
                cx.notify();
            },
        ));

        // Observe editor cursor movements so cursor context & line/col stay live
        subscriptions.push(cx.observe(&editor, |this, _editor, cx| {
            this.refresh_cursor_context(cx);
            cx.notify();
        }));

        // Observe filter input to re-render filtered outline live
        subscriptions.push(cx.observe(&filter_input, |_this, _input, cx| {
            cx.notify();
        }));

        let mut app = Self {
            doc,
            editor,
            filter_input,
            value_input,
            rpin_title_input,
            rpin_body_input,
            active_tab: SideTab::Outline,
            selected_component: None,
            selected_unit: None,
            selected_net: None,
            rewiring_pin: None,
            yaml_index,
            parse_error: None,
            cursor_line: 0,
            cursor_col: 0,
            cursor_context: CursorContext::Header,
            seen_external_gen: initial_gen,
            syncing_from_doc: false,
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        };

        // Pre-select U1A so the Quick Inspector is immediately useful on startup
        if let Some(u1) = initial_circuit.find_component("U1") {
            if let Some(u1a) = u1.units.first() {
                app.selected_component = Some(u1.id);
                app.selected_unit = Some((u1.id, u1a.id));
                let val = u1.value.clone();
                app.value_input
                    .update(cx, |s, cx| s.set_value(val, window, cx));
            }
        }

        app.refresh_diagnostics(cx);
        app
    }

    pub fn select_unit(
        &mut self,
        comp_id: Uuid,
        unit_id: Uuid,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_component = Some(comp_id);
        self.selected_unit = Some((comp_id, unit_id));
        self.rewiring_pin = None;
        self.value_input
            .update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
        cx.notify();
    }

    pub fn jump_to_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let clamped_line = line.min(self.yaml_index.line_lengths.len().saturating_sub(1));
        self.editor.update(cx, |ed, cx| {
            ed.set_cursor_position(Position::new(clamped_line as u32, 0), window, cx);
        });
        self.cursor_line = clamped_line;
        self.cursor_col = 0;
        self.cursor_context = self.yaml_index.context_for_line(clamped_line);
        cx.notify();
    }

    fn refresh_cursor_context(&mut self, cx: &mut Context<Self>) {
        let pos = self.editor.read(cx).cursor_position();
        self.cursor_line = pos.line as usize;
        self.cursor_col = pos.character as usize;
        self.cursor_context = self.yaml_index.context_for_line(self.cursor_line);
    }

    fn on_editor_text_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value().to_string();
        self.yaml_index = YamlLineIndex::build(&text);

        match serde_yaml_ng::from_str::<Circuit>(&text) {
            Ok(parsed) => {
                self.parse_error = None;
                self.doc.update(cx, |d, cx| {
                    d.apply_yaml_edit(parsed, cx);
                });
            }
            Err(err) => {
                let (line, col) = err
                    .location()
                    .map(|loc| (loc.line().saturating_sub(1), loc.column().saturating_sub(1)))
                    .unwrap_or((0, 0));
                self.parse_error = Some(YamlParseError {
                    line,
                    col,
                    message: err.to_string(),
                });
            }
        }

        self.refresh_diagnostics(cx);
    }

    fn sync_editor_from_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let circuit = self.doc.read(cx).session.circuit.clone();
        let Ok(yaml) = serde_yaml_ng::to_string(&circuit) else {
            return;
        };

        let prev_pos = self.editor.read(cx).cursor_position();
        let editor_was_focused = self.editor.read(cx).focus_handle(cx).is_focused(window);

        self.parse_error = None;
        self.yaml_index = YamlLineIndex::build(&yaml);
        self.syncing_from_doc = true;
        self.editor.update(cx, |ed, cx| {
            ed.set_value(yaml, window, cx);
            let max_line = self.yaml_index.line_lengths.len().saturating_sub(1) as u32;
            let clamped_line = prev_pos.line.min(max_line);
            let max_col = self.yaml_index.line_len(clamped_line as usize) as u32;
            let clamped_col = prev_pos.character.min(max_col);
            if editor_was_focused {
                ed.set_cursor_position(Position::new(clamped_line, clamped_col), window, cx);
            }
            ed.refresh(cx);
        });
        self.syncing_from_doc = false;

        // Keep selected component's value input in sync if it was modified externally
        if let Some(cid) = self.selected_component {
            if let Some(comp) = circuit.components.iter().find(|c| c.id == cid) {
                let val = comp.value.clone();
                if self.value_input.read(cx).value().as_ref() != val.as_str() {
                    self.value_input
                        .update(cx, |s, cx| s.set_value(val, window, cx));
                }
            }
        }

        self.refresh_diagnostics(cx);
        self.refresh_cursor_context(cx);
    }

    fn refresh_diagnostics(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value().to_string();
        let doc_ref = self.doc.read(cx);
        let circuit = doc_ref.session.circuit.clone();
        let erc = doc_ref.session.erc();
        let diags = build_editor_diagnostics(
            &text,
            &self.yaml_index,
            &circuit,
            &erc,
            self.parse_error.as_ref(),
        );

        self.editor.update(cx, |ed, cx| {
            let rope = ed.text().clone();
            if let Some(set) = ed.diagnostics_mut() {
                set.reset(&rope);
                set.extend(diags);
            }
            cx.notify();
        });
    }

    fn on_doc_undo(&mut self, _: &DocUndo, window: &mut Window, cx: &mut Context<Self>) {
        if self.parse_error.is_some() {
            // Let EditorState undo the in-progress YAML syntax typo locally.
            self.editor.read(cx).focus_handle(cx).focus(window, cx);
            window.dispatch_action(Box::new(gpui_kit::component::input::Undo), cx);
            return;
        }
        self.doc.update(cx, |doc, cx| {
            doc.undo(cx);
        });
    }

    fn on_doc_redo(&mut self, _: &DocRedo, window: &mut Window, cx: &mut Context<Self>) {
        if self.parse_error.is_some() {
            self.editor.read(cx).focus_handle(cx).focus(window, cx);
            window.dispatch_action(Box::new(gpui_kit::component::input::Redo), cx);
            return;
        }
        self.doc.update(cx, |doc, cx| {
            doc.redo(cx);
        });
    }

    fn on_doc_save(&mut self, _: &DocSave, _window: &mut Window, cx: &mut Context<Self>) {
        if self.parse_error.is_some() {
            return;
        }
        self.doc.update(cx, |doc, cx| {
            if let Err(err) = doc.save(cx) {
                eprintln!("circuit-gui: save failed: {err:#}");
            }
        });
    }

    fn on_trigger_hover(&mut self, _: &TriggerHover, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |ed, cx| {
            ed.show_hover(window, cx);
        });
    }

    fn on_trigger_complete(
        &mut self,
        _: &TriggerComplete,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.read(cx).focus_handle(cx).focus(window, cx);
        window.dispatch_action(Box::new(ShowCompletions), cx);
    }
}

impl Focusable for DualPaneIdeApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DualPaneIdeApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let doc_ref = self.doc.read(cx);
        let session = &doc_ref.session;
        let circuit = session.circuit.clone();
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

        let first_erc_line = if let Some(err) = &self.parse_error {
            Some(err.line)
        } else {
            erc.iter()
                .find(|d| !d.waived)
                .map(|d| diagnostic_line(d, &self.yaml_index, &circuit))
        };

        let dirty = session.dirty;
        let can_undo = session.can_undo() || self.parse_error.is_some();
        let can_redo = session.can_redo() || self.parse_error.is_some();
        let last_event = session
            .last_event
            .clone()
            .unwrap_or_else(|| "Ready".to_string());
        let ipc_label = if doc_ref.ipc_active {
            format!("IPC Live: {}", doc_ref.ipc_socket_path.display())
        } else {
            "IPC Inactive".to_string()
        };
        let yaml_ok = self.parse_error.is_none();
        let file_name = session
            .circuit_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("board.circuit.yaml")
            .to_string();
        let cursor_ctx_label = self.cursor_context.display_label();
        let is_dark = theme.mode.is_dark();

        let side_pane = self.render_side_pane(cx);

        v_flex()
            .key_context("DualPaneIde")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_doc_undo))
            .on_action(cx.listener(Self::on_doc_redo))
            .on_action(cx.listener(Self::on_doc_save))
            .on_action(cx.listener(Self::on_trigger_hover))
            .on_action(cx.listener(Self::on_trigger_complete))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            // Top Toolbar
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().text_sm().font_semibold().child(circuit.name.clone()))
                            .child(Badge::new().child("Prototype B • Dual-Pane IDE"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!(
                                        "rev {} • {} comps • {} nets • {} open pins",
                                        circuit.revision,
                                        circuit.components.len(),
                                        circuit.nets.len(),
                                        open_rpins
                                    )),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(Badge::new().child(if yaml_ok {
                                "YAML Valid"
                            } else {
                                "YAML Error"
                            }))
                            .child(Badge::new().child(if dirty { "Dirty" } else { "Clean" }))
                            .child(
                                Button::new("undo-btn")
                                    .label("Undo")
                                    .xsmall()
                                    .ghost()
                                    .disabled(!can_undo)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.on_doc_undo(&DocUndo, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("redo-btn")
                                    .label("Redo")
                                    .xsmall()
                                    .ghost()
                                    .disabled(!can_redo)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.on_doc_redo(&DocRedo, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("save-btn")
                                    .label("Save")
                                    .xsmall()
                                    .primary()
                                    .disabled(!dirty || !yaml_ok)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.on_doc_save(&DocSave, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("theme-btn")
                                    .label(if is_dark { "Light" } else { "Dark" })
                                    .xsmall()
                                    .ghost()
                                    .on_click(move |_, window, cx| {
                                        let next = if is_dark {
                                            ThemeMode::Light
                                        } else {
                                            ThemeMode::Dark
                                        };
                                        Theme::change(next, Some(window), cx);
                                    }),
                            ),
                    ),
            )
            // Main Split Workspace: Left YAML Editor + Right Live Side Pane
            .child(
                div().flex_1().min_h_0().w_full().child(
                    h_resizable("dual-pane-ide-split")
                        .child(
                            resizable_panel().size(px(760.)).child(
                                v_flex()
                                    .size_full()
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .px_3()
                                            .py_1()
                                            .border_b_1()
                                            .border_color(theme.border)
                                            .bg(theme.secondary)
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                h_flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_semibold()
                                                            .child(file_name),
                                                    )
                                                    .child(Badge::new().child(cursor_ctx_label)),
                                            )
                                            .child(
                                                h_flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .when_some(first_erc_line, |h, line| {
                                                        h.child(
                                                            Button::new("jump-erc-btn")
                                                                .label(format!(
                                                                    "Next ERC ({erc_errors}E/{erc_warnings}W)"
                                                                ))
                                                                .xsmall()
                                                                .ghost()
                                                                .on_click(cx.listener(
                                                                    move |this, _, window, cx| {
                                                                        this.active_tab =
                                                                            SideTab::Erc;
                                                                        this.jump_to_line(
                                                                            line, window, cx,
                                                                        );
                                                                    },
                                                                )),
                                                        )
                                                    })
                                                    .child(
                                                        Button::new("hover-btn")
                                                            .label("Hover (Cmd+K)")
                                                            .xsmall()
                                                            .ghost()
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.on_trigger_hover(
                                                                        &TriggerHover,
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("complete-btn")
                                                            .label("Complete (Ctrl+Space)")
                                                            .xsmall()
                                                            .ghost()
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.on_trigger_complete(
                                                                        &TriggerComplete,
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div().flex_1().min_h_0().w_full().child(
                                            Editor::new(&self.editor)
                                                .bordered(false)
                                                .h_full()
                                                .w_full(),
                                        ),
                                    ),
                            ),
                        )
                        .child(resizable_panel().child(side_pane)),
                ),
            )
            // Bottom Status Bar
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_1()
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "Ln {}, Col {}  •  {ipc_label}",
                        self.cursor_line + 1,
                        self.cursor_col + 1
                    ))
                    .child(format!("Last event: {last_event}")),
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
        cx.on_window_closed(|cx, _window_id| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        // Bind unified document Undo/Redo/Save across both the outer shell and the YAML editor.
        cx.bind_keys([
            KeyBinding::new("cmd-z", DocUndo, Some("DualPaneIde")),
            KeyBinding::new("cmd-shift-z", DocRedo, Some("DualPaneIde")),
            KeyBinding::new("cmd-s", DocSave, Some("DualPaneIde")),
            KeyBinding::new("cmd-z", DocUndo, Some("Input && mode == editor")),
            KeyBinding::new("cmd-shift-z", DocRedo, Some("Input && mode == editor")),
            KeyBinding::new("cmd-s", DocSave, Some("Input && mode == editor")),
            KeyBinding::new("cmd-k", TriggerHover, Some("DualPaneIde")),
            KeyBinding::new("ctrl-space", TriggerComplete, Some("DualPaneIde")),
            KeyBinding::new("cmd-k", ShowHover, Some("Input && mode == editor")),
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
                size(px(1360.0), px(860.0)),
                cx,
            ))),
            ..Default::default()
        };

        let _ = gpui_kit::open_window(window_options, cx, |window, cx| {
            let view = cx.new(|cx| DualPaneIdeApp::new(doc, window, cx));
            let focus = view.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            view
        });
    });
}
