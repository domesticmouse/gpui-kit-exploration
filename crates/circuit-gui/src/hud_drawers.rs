use crate::scene::{format_review_target, unit_display_label};
use crate::{ActiveDrawer, RtsSchematicView};
use circuit_core::{ErcSeverity, MutationOp, ReviewOwner, ReviewPinTarget, ReviewStatus};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, Selectable};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::theme::{ActiveTheme, Theme, ThemeMode};
use gpui_kit::component::{Icon, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

impl RtsSchematicView {
    pub fn render_top_tactical_bar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let dark = self.is_dark;
        let hud_bg: Hsla = if dark {
            rgba(0x0B1120E8).into()
        } else {
            rgba(0xFFFFFFEE).into()
        };
        let hud_border: Hsla = if dark {
            rgba(0x334155CC).into()
        } else {
            rgba(0xCBD5E1EE).into()
        };
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;

        let (
            circuit_name,
            revision,
            dirty,
            can_undo,
            can_redo,
            ipc_active,
            erc_errors,
            erc_warnings,
            open_reviews,
            total_reviews,
            active_net_info,
            status_line,
        ) = {
            let d = self.doc.read(cx);
            let s = &d.session;
            let erc = s.erc();
            let errs = erc
                .iter()
                .filter(|e| !e.waived && e.severity == ErcSeverity::Error)
                .count();
            let warns = erc
                .iter()
                .filter(|e| !e.waived && e.severity == ErcSeverity::Warning)
                .count();
            let open_r = s
                .circuit
                .review_pins
                .iter()
                .filter(|p| p.status == ReviewStatus::Open)
                .count();
            let total_r = s.circuit.review_pins.len();
            let net_info = self.highlighted_net.and_then(|nid| {
                let name = s.circuit.net_name(nid)?.to_string();
                let count = self.scene.net_to_units.get(&nid).map(|u| u.len()).unwrap_or(0);
                Some((name, count))
            });
            let toast = self
                .status_toast
                .clone()
                .or_else(|| s.last_event.clone())
                .unwrap_or_else(|| "Click unit to inspect • Click wire/rail to illuminate net".to_string());
            (
                s.circuit.name.clone(),
                s.circuit.revision,
                s.dirty,
                s.can_undo(),
                s.can_redo(),
                d.ipc_active,
                errs,
                warns,
                open_r,
                total_r,
                net_info,
                toast,
            )
        };

        let active_drawer = self.active_drawer;
        let erc_label = format!("ERC {erc_errors}E/{erc_warnings}W");
        let rev_label = format!("Reviews {open_reviews}/{total_reviews}");

        let mut bar = div()
            .id("rts-top-bar")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_pinch(|_, _, cx| cx.stop_propagation())
            .absolute()
            .top_3()
            .left_3()
            .right_3()
            .px_3()
            .py_1p5()
            .rounded_lg()
            .border_1()
            .border_color(hud_border)
            .bg(hud_bg)
            .shadow_md()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .text_color(fg);

        // Left: Title + Dirty + IPC + Toast
        let mut left = div()
            .flex()
            .items_center()
            .gap_2p5()
            .min_w_0()
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child(format!("{circuit_name}")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("rev {revision}")),
            )
            .child(Badge::new().child(if dirty { "Dirty" } else { "Clean" }))
            .child(
                div()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .text_xs()
                    .bg(if ipc_active {
                        rgba(0x10B98128)
                    } else {
                        rgba(0x64748B28)
                    })
                    .text_color(if ipc_active {
                        rgb(0x34D399)
                    } else {
                        rgb(0x94A3B8)
                    })
                    .child(if ipc_active { "IPC Live" } else { "IPC Off" }),
            );

        // Active Net Illumination pill
        if let Some((net_name, unit_count)) = active_net_info {
            left = left.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(0x22D3EE))
                    .bg(rgba(0x083344CC))
                    .text_xs()
                    .text_color(rgb(0x67E8F9))
                    .child(format!("NET: {net_name} ({unit_count} units)"))
                    .child(
                        Button::new("clear-net-pill")
                            .label("×")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.highlighted_net = None;
                                this.focus_handle.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            );
        } else {
            left = left.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .truncate()
                    .max_w(px(360.0))
                    .child(status_line),
            );
        }

        // Right: Command Palette + Drawer toggles + Camera + Undo/Redo/Save + Theme
        let right = div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(
                Button::new("cmd-palette-btn")
                    .label("⌘K")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_command_palette(window, cx);
                    })),
            )
            .child(
                Button::new("drawer-nets-btn")
                    .label("Nets")
                    .xsmall()
                    .ghost()
                    .selected(active_drawer == ActiveDrawer::Nets)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.active_drawer = if this.active_drawer == ActiveDrawer::Nets {
                            ActiveDrawer::None
                        } else {
                            ActiveDrawer::Nets
                        };
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("drawer-erc-btn")
                    .label(erc_label)
                    .xsmall()
                    .ghost()
                    .selected(active_drawer == ActiveDrawer::Erc)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.active_drawer = if this.active_drawer == ActiveDrawer::Erc {
                            ActiveDrawer::None
                        } else {
                            ActiveDrawer::Erc
                        };
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("drawer-rev-btn")
                    .label(rev_label)
                    .xsmall()
                    .ghost()
                    .selected(active_drawer == ActiveDrawer::Reviews)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.active_drawer = if this.active_drawer == ActiveDrawer::Reviews {
                            ActiveDrawer::None
                        } else {
                            ActiveDrawer::Reviews
                        };
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(div().w(px(1.0)).h(px(16.0)).bg(hud_border))
            .child(
                Button::new("zoom-out-btn")
                    .label("-")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| {
                        let b = this.canvas_bounds.get();
                        let center = point(
                            b.origin.x + b.size.width * 0.5,
                            b.origin.y + b.size.height * 0.5,
                        );
                        this.camera.zoom_around(b, center, 1.0 / 1.25);
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("zoom-in-btn")
                    .label("+")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| {
                        let b = this.canvas_bounds.get();
                        let center = point(
                            b.origin.x + b.size.width * 0.5,
                            b.origin.y + b.size.height * 0.5,
                        );
                        this.camera.zoom_around(b, center, 1.25);
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("fit-btn")
                    .label("Fit")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.fit_all(cx);
                        this.focus_handle.focus(window, cx);
                    })),
            )
            .child(
                Button::new("undo-btn")
                    .label("Undo")
                    .xsmall()
                    .ghost()
                    .disabled(!can_undo)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.doc.update(cx, |d, cx| {
                            if let Some(lbl) = d.session.undo() {
                                this.status_toast = Some(format!("Undid: {lbl}"));
                                cx.notify();
                            }
                        });
                        this.synced_component_key = None;
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("redo-btn")
                    .label("Redo")
                    .xsmall()
                    .ghost()
                    .disabled(!can_redo)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.doc.update(cx, |d, cx| {
                            if let Some(lbl) = d.session.redo() {
                                this.status_toast = Some(format!("Redid: {lbl}"));
                                cx.notify();
                            }
                        });
                        this.synced_component_key = None;
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("save-btn")
                    .label("Save")
                    .xsmall()
                    .primary()
                    .disabled(!dirty)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let res = this.doc.update(cx, |d, cx| d.save(cx));
                        match res {
                            Ok(()) => this.status_toast = Some("Saved to disk".to_string()),
                            Err(e) => this.status_toast = Some(format!("Save failed: {e:#}")),
                        }
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("theme-btn")
                    .icon(Icon::new(IconName::SunMoon))
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.is_dark = !this.is_dark;
                        let mode = if this.is_dark {
                            ThemeMode::Dark
                        } else {
                            ThemeMode::Light
                        };
                        Theme::change(mode, Some(window), cx);
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    })),
            );

        bar = bar.child(left).child(right);
        bar
    }

    pub fn render_active_drawer(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if self.active_drawer == ActiveDrawer::None {
            return None;
        }
        let dark = self.is_dark;
        let hud_bg: Hsla = if dark {
            rgba(0x0B1120EC).into()
        } else {
            rgba(0xFFFFFFF2).into()
        };
        let hud_border: Hsla = if dark {
            rgba(0x334155CC).into()
        } else {
            rgba(0xCBD5E1EE).into()
        };
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;

        let title = match self.active_drawer {
            ActiveDrawer::Erc => "ERC DIAGNOSTICS",
            ActiveDrawer::Reviews => "REVIEW PINS",
            ActiveDrawer::Nets => "NET ILLUMINATION",
            ActiveDrawer::None => "",
        };

        let content: Div = match self.active_drawer {
            ActiveDrawer::Erc => self.render_erc_drawer_body(cx, muted, hud_border),
            ActiveDrawer::Reviews => self.render_reviews_drawer_body(cx, muted, hud_border),
            ActiveDrawer::Nets => self.render_nets_drawer_body(cx, muted, hud_border),
            ActiveDrawer::None => div(),
        };

        Some(
            div()
                .id("rts-side-drawer")
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_move(|_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .on_pinch(|_, _, cx| cx.stop_propagation())
                .absolute()
                .top(px(56.0))
                .right_3()
                .w(px(330.0))
                .max_h(px(480.0))
                .rounded_lg()
                .border_1()
                .border_color(hud_border)
                .bg(hud_bg)
                .shadow_lg()
                .text_color(fg)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(hud_border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(muted)
                                .child(title),
                        )
                        .child(
                            Button::new("close-drawer-btn")
                                .label("×")
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.active_drawer = ActiveDrawer::None;
                                    this.focus_handle.focus(window, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .id("rts-drawer-scroll")
                        .flex_1()
                        .overflow_y_scroll()
                        .p_2p5()
                        .child(content),
                ),
        )
    }

    fn render_erc_drawer_body(
        &mut self,
        cx: &mut Context<Self>,
        muted: Hsla,
        border: Hsla,
    ) -> Div {
        let diags = self.doc.read(cx).session.erc();
        let markers = self.scene.erc_markers.clone();
        let focused_key = self.focused_erc_key.clone();

        let mut list = div().flex().flex_col().gap_2();
        if diags.is_empty() {
            return list.child(
                div()
                    .text_xs()
                    .text_color(rgb(0x34D399))
                    .child("0 ERC diagnostics — all clear."),
            );
        }

        for (idx, d) in diags.iter().enumerate() {
            let sev_col: Hsla = match d.severity {
                ErcSeverity::Error => rgb(0xEF4444).into(),
                ErcSeverity::Warning => rgb(0xF59E0B).into(),
                ErcSeverity::Info => rgb(0x38BDF8).into(),
            };
            let is_focused = focused_key.as_deref() == Some(d.key.as_str());
            let marker = markers.iter().find(|m| m.key == d.key).cloned();
            let key_jump = d.key.clone();
            let key_waive = d.key.clone();
            let waived = d.waived;

            let mut row = div()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(if is_focused { sev_col } else { border })
                .bg(if is_focused {
                    sev_col.alpha(0.12)
                } else {
                    rgba(0x00000000).into()
                })
                .flex()
                .flex_col()
                .gap_1();

            let header = div()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .w(px(7.0))
                                .h(px(7.0))
                                .rounded_full()
                                .bg(if waived { rgb(0x64748B).into() } else { sev_col }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .child(if waived {
                                    format!("{} (waived)", d.code)
                                } else {
                                    d.code.clone()
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new(("erc-jump", idx))
                                .label("Focus")
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.focused_erc_key = Some(key_jump.clone());
                                    if let Some(m) = &marker {
                                        if let (Some(cid), Some(uid)) = (m.component_id, m.unit_id) {
                                            this.select_unit(cid, uid, cx);
                                        }
                                        if let Some(nid) = m.net_id {
                                            this.highlighted_net = Some(nid);
                                        }
                                        this.jump_to_world(m.wx, m.wy, Some(1.15), cx);
                                    }
                                    this.focus_handle.focus(window, cx);
                                    cx.notify();
                                })),
                        )
                        .when(!waived, |el| {
                            el.child(
                                Button::new(("erc-waive", idx))
                                    .label("Waive")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let _ = this.doc.update(cx, |doc, cx| {
                                            doc.apply_ops(
                                                format!("Waive ERC {key_waive}"),
                                                vec![MutationOp::AddErcWaiver {
                                                    diagnostic_key: key_waive.clone(),
                                                    rationale: "Reviewed in RTS schematic HUD"
                                                        .to_string(),
                                                    author: "brett".to_string(),
                                                }],
                                                cx,
                                            )
                                        });
                                        this.status_toast = Some("Waived ERC diagnostic".to_string());
                                        this.focus_handle.focus(window, cx);
                                        cx.notify();
                                    })),
                            )
                        }),
                );

            row = row.child(header).child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(d.message.clone()),
            );
            list = list.child(row);
        }
        list
    }

    fn render_reviews_drawer_body(
        &mut self,
        cx: &mut Context<Self>,
        muted: Hsla,
        border: Hsla,
    ) -> Div {
        let (pins, target_labels): (Vec<_>, Vec<String>) = {
            let d = self.doc.read(cx);
            let c = &d.session.circuit;
            let labels = c
                .review_pins
                .iter()
                .map(|p| format_review_target(c, &p.target))
                .collect();
            (c.review_pins.clone(), labels)
        };
        let markers = self.scene.review_markers.clone();
        let show_form = self.show_new_review_form;

        let mut col = div().flex().flex_col().gap_2();

        // Top "+ New Review Pin" bar
        col = col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Click a pin to jump camera"),
                )
                .child(
                    Button::new("toggle-new-rev-drawer")
                        .label(if show_form { "Cancel" } else { "+ New Pin" })
                        .xsmall()
                        .primary()
                        .on_click(cx.listener(|this, _, _window, cx| {
                            this.show_new_review_form = !this.show_new_review_form;
                            cx.notify();
                        })),
                ),
        );

        if show_form {
            col = col.child(
                div()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(Input::new(&self.review_title_input).xsmall())
                    .child(Input::new(&self.review_body_input).xsmall())
                    .child(
                        Button::new("submit-new-rev-drawer")
                            .label("Create Human Review Pin")
                            .xsmall()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.create_human_review_pin(window, cx);
                            })),
                    ),
            );
        }

        for (idx, (pin, target_lbl)) in pins.into_iter().zip(target_labels).enumerate() {
            let is_open = pin.status == ReviewStatus::Open;
            let owner_badge = match pin.owner {
                ReviewOwner::Agent => ("AGENT", rgb(0xA855F7)),
                ReviewOwner::Human => ("HUMAN", rgb(0x38BDF8)),
            };
            let pin_id = pin.id;
            let target_clone = pin.target.clone();
            let marker_pos = markers
                .iter()
                .find(|m| m.pin_id == pin_id)
                .map(|m| (m.wx, m.wy));
            let body_preview = pin
                .comments
                .first()
                .map(|c| c.body.clone())
                .unwrap_or_default();

            let row = div()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(border)
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .px_1()
                                        .py_0p5()
                                        .rounded_sm()
                                        .text_xs()
                                        .bg(Hsla::from(owner_badge.1).alpha(0.20))
                                        .text_color(owner_badge.1)
                                        .child(owner_badge.0),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .child(pin.title.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new(("rev-jump", idx))
                                        .label("Go")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some((wx, wy)) = marker_pos {
                                                this.jump_to_world(wx, wy, Some(1.1), cx);
                                            }
                                            match &target_clone {
                                                ReviewPinTarget::Unit {
                                                    component_id,
                                                    unit_id,
                                                }
                                                | ReviewPinTarget::Pin {
                                                    component_id,
                                                    unit_id,
                                                    ..
                                                } => {
                                                    this.select_unit(*component_id, *unit_id, cx);
                                                }
                                                ReviewPinTarget::Net { net_id } => {
                                                    this.highlighted_net = Some(*net_id);
                                                }
                                                _ => {}
                                            }
                                            this.focus_handle.focus(window, cx);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(("rev-toggle", idx))
                                        .label(if is_open { "Resolve" } else { "Reopen" })
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let next_resolved = is_open;
                                            let _ = this.doc.update(cx, |doc, cx| {
                                                doc.apply_ops(
                                                    if next_resolved {
                                                        "Resolve review pin"
                                                    } else {
                                                        "Reopen review pin"
                                                    },
                                                    vec![MutationOp::ResolveReviewPin {
                                                        id: pin_id.to_string(),
                                                        resolved: next_resolved,
                                                    }],
                                                    cx,
                                                )
                                            });
                                            this.focus_handle.focus(window, cx);
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!(
                            "{target_lbl} • {}",
                            if is_open { "Open" } else { "Resolved" }
                        )),
                )
                .when(!body_preview.is_empty(), |el| {
                    el.child(div().text_xs().text_color(muted).child(body_preview))
                });

            col = col.child(row);
        }

        col
    }

    fn render_nets_drawer_body(
        &mut self,
        cx: &mut Context<Self>,
        muted: Hsla,
        border: Hsla,
    ) -> Div {
        let nets: Vec<(Uuid, String, bool, usize)> = {
            let d = self.doc.read(cx);
            let mut list: Vec<_> = d
                .session
                .circuit
                .nets
                .iter()
                .map(|n| {
                    let cnt = self
                        .scene
                        .net_to_units
                        .get(&n.id)
                        .map(|s| s.len())
                        .unwrap_or(0);
                    (n.id, n.name.clone(), n.is_power_rail, cnt)
                })
                .collect();
            list.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
            list
        };
        let active_net = self.highlighted_net;

        let mut col = div().flex().flex_col().gap_1p5();
        col = col.child(
            div()
                .text_xs()
                .text_color(muted)
                .child("Click any net to illuminate on canvas + minimap:"),
        );

        for (idx, (net_id, name, is_pwr, unit_cnt)) in nets.into_iter().enumerate() {
            let is_active = active_net == Some(net_id);
            let row = div()
                .id(("net-drawer-row", idx))
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if is_active {
                    rgb(0x22D3EE).into()
                } else {
                    border
                })
                .bg(if is_active {
                    rgba(0x083344CC)
                } else {
                    rgba(0x00000000)
                })
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.toggle_highlight_net(net_id, cx);
                        this.focus_handle.focus(window, cx);
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(if is_active {
                                    rgb(0x67E8F9)
                                } else if is_pwr {
                                    rgb(0xF87171)
                                } else {
                                    rgb(0x34D399)
                                })
                                .child(name),
                        )
                        .when(is_pwr, |el| {
                            el.child(div().text_xs().text_color(muted).child("RAIL"))
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("{unit_cnt} units")),
                );
            col = col.child(row);
        }

        // Also suppress unused warning on unit_display_label import if not needed directly
        let _ = unit_display_label;
        col
    }
}
