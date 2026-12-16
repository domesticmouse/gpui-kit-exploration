use crate::ipc_server::CircuitDocument;
use crate::state::{WorkbenchState, format_review_target};
use circuit_core::{ErcSeverity, MutationOp, ReviewOwner, ReviewStatus};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// ---------------------------------------------------------------------------
// ERC Diagnostics Panel
// ---------------------------------------------------------------------------

pub struct ErcPanel {
    doc: Entity<CircuitDocument>,
    wb: Entity<WorkbenchState>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for ErcPanel {}

impl ErcPanel {
    pub fn new(
        doc: Entity<CircuitDocument>,
        wb: Entity<WorkbenchState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let doc_sub = cx.observe(&doc, |_this, _doc, cx| cx.notify());
        Self {
            doc,
            wb,
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![doc_sub],
        }
    }
}

impl Focusable for ErcPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for ErcPanel {
    fn panel_name(&self) -> &'static str {
        "ErcPanel"
    }

    fn closable(&self, _cx: &App) -> bool {
        false
    }
}

impl Panel for ErcPanel {
    fn title(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let erc = self.doc.read(cx).session.erc();
        let active = erc.iter().filter(|d| !d.waived).count();
        format!("ERC Diagnostics ({active})")
    }
}

impl Render for ErcPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let doc_ref = self.doc.read(cx);
        let circuit = doc_ref.session.circuit.clone();
        let diagnostics = doc_ref.session.erc();

        v_flex()
            .id("erc-panel")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(theme.background)
            .child(
                div()
                    .flex_1()
                    .overflow_y_scrollbar()
                    .p_2()
                    .child(
                        v_flex()
                            .gap_1p5()
                            .when(diagnostics.is_empty(), |this| {
                                this.child(
                                    div()
                                        .p_3()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("0 ERC diagnostics — circuit is clean."),
                                )
                            })
                            .children(diagnostics.into_iter().enumerate().map(|(ix, diag)| {
                                let sev_bg = match diag.severity {
                                    ErcSeverity::Error => theme.danger,
                                    ErcSeverity::Warning => theme.warning,
                                    ErcSeverity::Info => theme.info,
                                };
                                let sev_fg = match diag.severity {
                                    ErcSeverity::Error => theme.danger_foreground,
                                    ErcSeverity::Warning => theme.warning_foreground,
                                    ErcSeverity::Info => theme.info_foreground,
                                };
                                let sev_label = match diag.severity {
                                    ErcSeverity::Error => "ERR",
                                    ErcSeverity::Warning => "WARN",
                                    ErcSeverity::Info => "INFO",
                                };
                                let diag_for_jump = diag.clone();
                                let circuit_for_jump = circuit.clone();
                                let diag_key = diag.key.clone();
                                let is_waived = diag.waived;

                                h_flex()
                                    .id(("erc-row", ix))
                                    .px_2()
                                    .py_1p5()
                                    .gap_2()
                                    .items_center()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(theme.border)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.wb.update(cx, |w, cx| {
                                            w.jump_to_diagnostic(
                                                &circuit_for_jump,
                                                &diag_for_jump,
                                                cx,
                                            );
                                        });
                                    }))
                                    .child(
                                        div()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(sev_bg)
                                            .text_color(sev_fg)
                                            .text_xs()
                                            .font_semibold()
                                            .child(sev_label),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .child(diag.code.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_xs()
                                            .text_color(if is_waived {
                                                theme.muted_foreground
                                            } else {
                                                theme.foreground
                                            })
                                            .child(if let Some(r) = &diag.waiver_rationale {
                                                format!("{} [WAIVED: {}]", diag.message, r)
                                            } else {
                                                diag.message.clone()
                                            }),
                                    )
                                    .when(!is_waived, |this| {
                                        this.child(
                                            Button::new(SharedString::from(format!(
                                                "waive-erc-{ix}"
                                            )))
                                            .label("Waive")
                                            .xsmall()
                                            .ghost()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                let summary = format!("Waive ERC {diag_key}");
                                                let _ = this.doc.update(cx, |d, cx| {
                                                    d.apply_ops(
                                                        summary,
                                                        vec![MutationOp::AddErcWaiver {
                                                            diagnostic_key: diag_key.clone(),
                                                            rationale: "Waived in workbench review"
                                                                .to_string(),
                                                            author: "human".to_string(),
                                                        }],
                                                        cx,
                                                    )
                                                });
                                            })),
                                        )
                                    })
                            })),
                    ),
            )
    }
}

// ---------------------------------------------------------------------------
// Review Pins Panel
// ---------------------------------------------------------------------------

pub struct ReviewPinsPanel {
    doc: Entity<CircuitDocument>,
    wb: Entity<WorkbenchState>,
    title_input: Entity<InputState>,
    body_input: Entity<InputState>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for ReviewPinsPanel {}

impl ReviewPinsPanel {
    pub fn new(
        doc: Entity<CircuitDocument>,
        wb: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("New human review pin title..."));
        let body_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Comment / rationale..."));
        let doc_sub = cx.observe(&doc, |_this, _doc, cx| cx.notify());
        let wb_sub = cx.observe(&wb, |_this, _wb, cx| cx.notify());

        Self {
            doc,
            wb,
            title_input,
            body_input,
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![doc_sub, wb_sub],
        }
    }

    fn add_human_review_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.title_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            return;
        }
        let body = self.body_input.read(cx).value().trim().to_string();
        let body = if body.is_empty() {
            title.clone()
        } else {
            body
        };

        let circuit = self.doc.read(cx).session.circuit.clone();
        let (target, target_label) = self.wb.read(cx).current_review_target_input(&circuit);
        let summary = format!("Add Review Pin on {target_label}: {title}");

        let res = self.doc.update(cx, |d, cx| {
            d.apply_ops(
                summary,
                vec![MutationOp::AddReviewPin {
                    target,
                    owner: ReviewOwner::Human,
                    author: "human".to_string(),
                    title,
                    body,
                }],
                cx,
            )
        });
        if res.is_ok() {
            self.title_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            self.body_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            self.focus_handle.focus(window, cx);
        }
    }
}

impl Focusable for ReviewPinsPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for ReviewPinsPanel {
    fn panel_name(&self) -> &'static str {
        "ReviewPinsPanel"
    }

    fn closable(&self, _cx: &App) -> bool {
        false
    }
}

impl Panel for ReviewPinsPanel {
    fn title(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open_count = self
            .doc
            .read(cx)
            .session
            .circuit
            .review_pins
            .iter()
            .filter(|p| p.status == ReviewStatus::Open)
            .count();
        format!("Review Pins ({open_count} open)")
    }
}

impl Render for ReviewPinsPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let circuit = self.doc.read(cx).session.circuit.clone();
        let (_, target_label) = self.wb.read(cx).current_review_target_input(&circuit);

        v_flex()
            .id("review-pins-panel")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(theme.background)
            .child(
                h_flex()
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .items_center()
                    .child(Badge::new().child(format!("Anchor: {target_label}")))
                    .child(div().w(px(210.)).child(Input::new(&self.title_input).xsmall()))
                    .child(div().flex_1().child(Input::new(&self.body_input).xsmall()))
                    .child(
                        Button::new("add-rpin-btn")
                            .label("+ Add Review Pin")
                            .xsmall()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_human_review_pin(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_y_scrollbar()
                    .p_2()
                    .child(
                        v_flex().gap_1p5().children(
                            circuit
                                .review_pins
                                .iter()
                                .cloned()
                                .enumerate()
                                .map(|(ix, rpin)| {
                                    let is_resolved = rpin.status == ReviewStatus::Resolved;
                                    let is_orphaned = circuit.is_review_pin_orphaned(&rpin);
                                    let target_str = format_review_target(&circuit, &rpin.target);
                                    let owner_label = match rpin.owner {
                                        ReviewOwner::Human => "Human",
                                        ReviewOwner::Agent => "Agent",
                                    };
                                    let latest_comment = rpin
                                        .comments
                                        .last()
                                        .map(|c| c.body.clone())
                                        .unwrap_or_default();
                                    let rpin_for_jump = rpin.clone();
                                    let circuit_for_jump = circuit.clone();
                                    let rpin_id = rpin.id;
                                    let rpin_title = rpin.title.clone();

                                    h_flex()
                                        .id(("rpin-row", ix))
                                        .px_2()
                                        .py_1p5()
                                        .gap_2()
                                        .items_center()
                                        .rounded_sm()
                                        .border_1()
                                        .border_color(theme.border)
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.wb.update(cx, |w, cx| {
                                                w.jump_to_review_pin(
                                                    &circuit_for_jump,
                                                    &rpin_for_jump,
                                                    cx,
                                                );
                                            });
                                        }))
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_sm()
                                                .text_xs()
                                                .font_semibold()
                                                .bg(if rpin.owner == ReviewOwner::Agent {
                                                    theme.info
                                                } else {
                                                    theme.secondary
                                                })
                                                .text_color(if rpin.owner == ReviewOwner::Agent {
                                                    theme.info_foreground
                                                } else {
                                                    theme.secondary_foreground
                                                })
                                                .child(owner_label),
                                        )
                                        .child(Badge::new().child(target_str))
                                        .when(is_orphaned, |this| {
                                            this.child(Badge::new().child("ORPHANED"))
                                        })
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_semibold()
                                                        .text_color(if is_resolved {
                                                            theme.muted_foreground
                                                        } else {
                                                            theme.foreground
                                                        })
                                                        .child(rpin.title.clone()),
                                                )
                                                .when(!latest_comment.is_empty(), |this| {
                                                    this.child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme.muted_foreground)
                                                            .truncate()
                                                            .child(latest_comment),
                                                    )
                                                }),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "toggle-rpin-{ix}"
                                            )))
                                            .label(if is_resolved { "Reopen" } else { "Resolve" })
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                let next = !is_resolved;
                                                let summary = format!(
                                                    "{} Review Pin '{}'",
                                                    if next { "Resolve" } else { "Reopen" },
                                                    rpin_title
                                                );
                                                let _ = this.doc.update(cx, |d, cx| {
                                                    d.apply_ops(
                                                        summary,
                                                        vec![MutationOp::ResolveReviewPin {
                                                            id: rpin_id.to_string(),
                                                            resolved: next,
                                                        }],
                                                        cx,
                                                    )
                                                });
                                            })),
                                        )
                                }),
                        ),
                    ),
            )
    }
}
