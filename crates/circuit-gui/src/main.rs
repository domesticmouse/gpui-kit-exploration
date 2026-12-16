mod ipc_server;

use circuit_core::{DocumentSession, ErcSeverity, ReviewStatus, resolve_socket_path};
use gpui_kit::base::{Disableable, StyledExt};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::*;
use ipc_server::{CircuitDocument, start_ipc_server};
use std::path::PathBuf;

gpui_kit::actions!(circuit_proto, [Undo, Redo, Save]);

const DEFAULT_FIXTURE: &str =
    "fixtures/envelope-follower-u1/envelope_follower_u1.circuit.yaml";

struct BaseShellView {
    doc: Entity<CircuitDocument>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl BaseShellView {
    fn new(doc: Entity<CircuitDocument>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&doc, |_this, _doc, cx| {
            cx.notify();
        });
        Self {
            doc,
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![sub],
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
}

impl Focusable for BaseShellView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for BaseShellView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let last_event = session
            .last_event
            .clone()
            .unwrap_or_else(|| "Ready".to_string());
        let ipc_label = if doc_ref.ipc_active {
            format!("IPC Live: {}", doc_ref.ipc_socket_path.display())
        } else {
            "IPC Inactive (secondary instance)".to_string()
        };

        div()
            .key_context("CircuitBaseShell")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_save))
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xl()
                                    .font_semibold()
                                    .child(circuit.name.clone()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(format!(
                                        "proto/base scaffold • rev {} • {}",
                                        circuit.revision,
                                        session.circuit_path.display()
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Badge::new().child(if dirty { "Dirty" } else { "Clean" }))
                            .child(
                                Button::new("undo-btn")
                                    .label("Undo")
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
            .child(
                div()
                    .grid()
                    .grid_cols(3)
                    .gap_3()
                    .child(stat_card("Blocks", circuit.blocks.len().to_string(), theme))
                    .child(stat_card(
                        "Components",
                        circuit.components.len().to_string(),
                        theme,
                    ))
                    .child(stat_card("Units", circuit.total_units().to_string(), theme))
                    .child(stat_card("Nets", circuit.nets.len().to_string(), theme))
                    .child(stat_card(
                        "ERC",
                        format!("{erc_errors} err / {erc_warnings} warn"),
                        theme,
                    ))
                    .child(stat_card(
                        "Review Pins",
                        format!("{} ({open_rpins} open)", circuit.review_pins.len()),
                        theme,
                    )),
            )
            .child(
                div()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child(ipc_label),
                    )
                    .child(div().text_sm().child(format!("Last event: {last_event}"))),
            )
    }
}

fn stat_card(label: &str, value: String, theme: &gpui_kit::component::theme::Theme) -> Div {
    div()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(label.to_string()),
        )
        .child(div().text_lg().font_semibold().child(value))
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
        cx.bind_keys([
            KeyBinding::new("cmd-z", Undo, Some("CircuitBaseShell")),
            KeyBinding::new("cmd-shift-z", Redo, Some("CircuitBaseShell")),
            KeyBinding::new("cmd-s", Save, Some("CircuitBaseShell")),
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
                size(px(880.0), px(520.0)),
                cx,
            ))),
            ..Default::default()
        };

        let _ = gpui_kit::open_window(window_options, cx, |window, cx| {
            let view = cx.new(|cx| BaseShellView::new(doc, cx));
            let focus = view.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            view
        });
    });
}
