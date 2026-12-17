use crate::RtsSchematicView;
use crate::scene::unit_display_label;
use circuit_core::{
    AssemblyBucket, MutationOp, PinState, ReviewOwner, ReviewPinTarget, ReviewStatus,
};
use gpui_kit::base::Selectable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Sizable, StyledExt};
use gpui_kit::*;
use uuid::Uuid;

impl RtsSchematicView {
    pub fn render_part_details_hud(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let comp_id = self.selected_component?;
        let unit_id = self.selected_unit?;

        let (
            refdes,
            unit_label,
            unit_number,
            symbol_id,
            footprint,
            lcsc,
            bucket,
            block_name,
            sibling_units,
            pins,
            all_nets,
            related_reviews,
        ) = {
            let d = self.doc.read(cx);
            let c = &d.session.circuit;
            let comp = c.components.iter().find(|x| x.id == comp_id)?;
            let unit = comp.units.iter().find(|u| u.id == unit_id)?;
            let u_label = unit_display_label(&comp.refdes, &unit.suffix);
            let blk = unit
                .block_id
                .and_then(|bid| c.block_name(bid))
                .unwrap_or("Unassigned")
                .to_string();
            let siblings: Vec<(Uuid, String)> = comp
                .units
                .iter()
                .map(|u| (u.id, unit_display_label(&comp.refdes, &u.suffix)))
                .collect();
            let pin_rows: Vec<(String, String, PinState, Option<(Uuid, String)>)> = unit
                .pins
                .iter()
                .map(|p| {
                    let net_info = match p.state {
                        PinState::Connected { net_id } => {
                            let n = c.net_name(net_id).unwrap_or("?").to_string();
                            Some((net_id, n))
                        }
                        _ => None,
                    };
                    (p.number.clone(), p.name.clone(), p.state.clone(), net_info)
                })
                .collect();
            let mut nets: Vec<(Uuid, String)> = c
                .nets
                .iter()
                .map(|n| (n.id, n.name.clone()))
                .collect();
            nets.sort_by(|a, b| a.1.cmp(&b.1));

            let rel_reviews: Vec<(Uuid, String, ReviewOwner, ReviewStatus)> = c
                .review_pins
                .iter()
                .filter(|rp| match &rp.target {
                    ReviewPinTarget::Component { component_id } => *component_id == comp_id,
                    ReviewPinTarget::Unit { component_id, .. }
                    | ReviewPinTarget::Pin { component_id, .. } => *component_id == comp_id,
                    _ => false,
                })
                .map(|rp| (rp.id, rp.title.clone(), rp.owner, rp.status))
                .collect();

            (
                comp.refdes.clone(),
                u_label,
                unit.unit_number,
                comp.symbol_id.clone(),
                comp.footprint.clone(),
                comp.lcsc.clone().unwrap_or_else(|| "—".to_string()),
                comp.assembly_bucket,
                blk,
                siblings,
                pin_rows,
                nets,
                rel_reviews,
            )
        };

        let dark = self.is_dark;
        let hud_bg: Hsla = if dark {
            rgba(0x0B1120F0).into()
        } else {
            rgba(0xFFFFFFF5).into()
        };
        let hud_border: Hsla = if dark {
            rgba(0xFBBF2488).into() // RTS gold accent border on selected unit card
        } else {
            rgba(0xD97706AA).into()
        };
        let subtle_border: Hsla = if dark {
            rgba(0x334155BB).into()
        } else {
            rgba(0xCBD5E1EE).into()
        };
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let highlighted_net = self.highlighted_net;
        let rewiring_pin = self.rewiring_pin.clone();
        let show_review_form = self.show_new_review_form;

        // Sibling unit switcher pills (e.g. U1A..U1E)
        let mut sibling_bar = div().flex().items_center().gap_1();
        if sibling_units.len() > 1 {
            for (sidx, (sid, slabel)) in sibling_units.into_iter().enumerate() {
                let is_cur = sid == unit_id;
                sibling_bar = sibling_bar.child(
                    Button::new(("hud-sib-unit", sidx))
                        .label(slabel)
                        .xsmall()
                        .ghost()
                        .selected(is_cur)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_unit(comp_id, sid, cx);
                            if let Some(&idx) = this.scene.unit_by_id.get(&sid) {
                                let u = &this.scene.units[idx];
                                this.jump_to_world(u.wx, u.wy, Some(1.0), cx);
                            }
                            this.focus_handle.focus(window, cx);
                        })),
                );
            }
        }

        // Assembly bucket selector buttons
        let mut bucket_row = div().flex().items_center().gap_1();
        let buckets = [
            AssemblyBucket::BasicSmd,
            AssemblyBucket::ExtendedSmd,
            AssemblyBucket::ManualTht,
            AssemblyBucket::Dnp,
        ];
        for (bidx, b_opt) in buckets.into_iter().enumerate() {
            let is_cur = bucket == b_opt;
            let refdes_clone = refdes.clone();
            bucket_row = bucket_row.child(
                Button::new(("hud-bucket", bidx))
                    .label(b_opt.label())
                    .xsmall()
                    .ghost()
                    .selected(is_cur)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let _ = this.doc.update(cx, |doc, cx| {
                            doc.apply_ops(
                                format!("Set {refdes_clone} bucket -> {}", b_opt.label()),
                                vec![MutationOp::UpdateComponent {
                                    component: comp_id.to_string(),
                                    value: None,
                                    assembly_bucket: Some(b_opt),
                                    lcsc: None,
                                    mpn: None,
                                    notes: None,
                                }],
                                cx,
                            )
                        });
                        this.status_toast =
                            Some(format!("Set {refdes_clone} to {}", b_opt.label()));
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    })),
            );
        }

        // Pins list with Net Illumination & Inline Rewire picker
        let mut pins_col = div().flex().flex_col().gap_1();
        for (pidx, (pnum, pname, pstate, net_info)) in pins.into_iter().enumerate() {
            let is_rewiring = rewiring_pin
                .as_ref()
                .is_some_and(|(c, u, p)| *c == comp_id && *u == unit_id && *p == pnum);

            let pnum_for_btn = pnum.clone();
            let pin_label = if pname.is_empty() || pname == "~" {
                format!("Pin {pnum}")
            } else {
                format!("Pin {pnum} ({pname})")
            };

            let net_chip: AnyElement = match net_info {
                Some((nid, nname)) => {
                    let is_lit = highlighted_net == Some(nid);
                    div()
                        .id(("hud-pin-net", pidx))
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .border_1()
                        .border_color(if is_lit {
                            rgb(0x22D3EE).into()
                        } else {
                            subtle_border
                        })
                        .bg(if is_lit {
                            rgba(0x083344DD)
                        } else {
                            rgba(0x10B98122)
                        })
                        .text_xs()
                        .font_semibold()
                        .text_color(if is_lit {
                            rgb(0x67E8F9)
                        } else {
                            rgb(0x34D399)
                        })
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.toggle_highlight_net(nid, cx);
                                this.focus_handle.focus(window, cx);
                            }),
                        )
                        .child(nname)
                        .into_any_element()
                }
                None => {
                    let (lbl, col) = match pstate {
                        PinState::NoConnect => ("NoConnect", rgb(0x94A3B8)),
                        _ => ("Floating", rgb(0xF59E0B)),
                    };
                    div().text_xs().text_color(col).child(lbl).into_any_element()
                }
            };

            let mut pin_item = div()
                .flex()
                .flex_col()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(subtle_border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_xs().font_medium().child(pin_label))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(net_chip)
                                .child(
                                    Button::new(("hud-rewire-toggle", pidx))
                                        .label(if is_rewiring { "Done" } else { "Rewire" })
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if this.rewiring_pin.as_ref().is_some_and(|(c, u, p)| {
                                                *c == comp_id && *u == unit_id && *p == pnum_for_btn
                                            }) {
                                                this.rewiring_pin = None;
                                            } else {
                                                this.rewiring_pin =
                                                    Some((comp_id, unit_id, pnum_for_btn.clone()));
                                            }
                                            this.focus_handle.focus(window, cx);
                                            cx.notify();
                                        })),
                                ),
                        ),
                );

            // Inline Rewire Net Picker
            if is_rewiring {
                let mut net_grid = div().flex().flex_wrap().gap_1().pt_1();
                let pnum_float = pnum.clone();
                let refdes_float = refdes.clone();
                net_grid = net_grid.child(
                    Button::new(("rewire-float", pidx))
                        .label("Float")
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let _ = this.doc.update(cx, |doc, cx| {
                                doc.apply_ops(
                                    format!("Disconnect {refdes_float}.pin{pnum_float}"),
                                    vec![MutationOp::DisconnectPin {
                                        component: comp_id.to_string(),
                                        unit: Some(unit_number),
                                        pin: pnum_float.clone(),
                                    }],
                                    cx,
                                )
                            });
                            this.rewiring_pin = None;
                            this.status_toast =
                                Some(format!("Disconnected {refdes_float} pin {pnum_float}"));
                            this.focus_handle.focus(window, cx);
                            cx.notify();
                        })),
                );

                let pnum_nc = pnum.clone();
                let refdes_nc = refdes.clone();
                net_grid = net_grid.child(
                    Button::new(("rewire-nc", pidx))
                        .label("NoConnect")
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let _ = this.doc.update(cx, |doc, cx| {
                                doc.apply_ops(
                                    format!("Set {refdes_nc}.pin{pnum_nc} NoConnect"),
                                    vec![MutationOp::SetPinNoConnect {
                                        component: comp_id.to_string(),
                                        unit: Some(unit_number),
                                        pin: pnum_nc.clone(),
                                    }],
                                    cx,
                                )
                            });
                            this.rewiring_pin = None;
                            this.status_toast =
                                Some(format!("Marked {refdes_nc} pin {pnum_nc} NoConnect"));
                            this.focus_handle.focus(window, cx);
                            cx.notify();
                        })),
                );

                for (nidx, (nid, nname)) in all_nets.iter().enumerate() {
                    let nid = *nid;
                    let nname_c = nname.clone();
                    let pnum_c = pnum.clone();
                    let refdes_c = refdes.clone();
                    net_grid = net_grid.child(
                        Button::new(("rewire-net", pidx * 100 + nidx))
                            .label(nname.clone())
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let _ = this.doc.update(cx, |doc, cx| {
                                    doc.apply_ops(
                                        format!("Wire {refdes_c}.pin{pnum_c} -> {nname_c}"),
                                        vec![MutationOp::ConnectPin {
                                            component: comp_id.to_string(),
                                            unit: Some(unit_number),
                                            pin: pnum_c.clone(),
                                            net: nid.to_string(),
                                        }],
                                        cx,
                                    )
                                });
                                this.rewiring_pin = None;
                                this.highlighted_net = Some(nid);
                                this.status_toast = Some(format!(
                                    "Wired {refdes_c} pin {pnum_c} to {nname_c}"
                                ));
                                this.focus_handle.focus(window, cx);
                                cx.notify();
                            })),
                    );
                }
                pin_item = pin_item.child(net_grid);
            }

            pins_col = pins_col.child(pin_item);
        }

        // Attached Review Pins section
        let mut rev_section = div()
            .flex()
            .flex_col()
            .gap_1()
            .pt_1()
            .border_t_1()
            .border_color(subtle_border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(muted)
                            .child(format!("REVIEW PINS ({})", related_reviews.len())),
                    )
                    .child(
                        Button::new("hud-add-rev-btn")
                            .label(if show_review_form { "Cancel" } else { "+ Review Pin" })
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.show_new_review_form = !this.show_new_review_form;
                                cx.notify();
                            })),
                    ),
            );

        if show_review_form {
            rev_section = rev_section.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(subtle_border)
                    .child(Input::new(&self.review_title_input).xsmall())
                    .child(Input::new(&self.review_body_input).xsmall())
                    .child(
                        Button::new("hud-submit-rev-btn")
                            .label("Create Human Review Pin")
                            .xsmall()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.create_human_review_pin(window, cx);
                            })),
                    ),
            );
        }

        for (ridx, (rpid, rtitle, rowner, rstatus)) in related_reviews.into_iter().enumerate() {
            let is_open = rstatus == ReviewStatus::Open;
            let badge = match rowner {
                ReviewOwner::Agent => "AGENT",
                ReviewOwner::Human => "HUMAN",
            };
            rev_section = rev_section.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .truncate()
                            .child(format!("[{badge}] {rtitle}")),
                    )
                    .child(
                        Button::new(("hud-rev-resolve", ridx))
                            .label(if is_open { "Resolve" } else { "Reopen" })
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let _ = this.doc.update(cx, |doc, cx| {
                                    doc.apply_ops(
                                        if is_open {
                                            "Resolve review pin"
                                        } else {
                                            "Reopen review pin"
                                        },
                                        vec![MutationOp::ResolveReviewPin {
                                            id: rpid.to_string(),
                                            resolved: is_open,
                                        }],
                                        cx,
                                    )
                                });
                                this.focus_handle.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            );
        }

        Some(
            div()
                .id("rts-part-details-hud")
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_move(|_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .on_pinch(|_, _, cx| cx.stop_propagation())
                .absolute()
                .left_3()
                .bottom_3()
                .w(px(470.0))
                .max_h(px(360.0))
                .rounded_lg()
                .border_1()
                .border_color(hud_border)
                .bg(hud_bg)
                .shadow_lg()
                .text_color(fg)
                .flex()
                .flex_col()
                .overflow_hidden()
                // Header
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(subtle_border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_bold()
                                        .text_color(rgb(0xFBBF24))
                                        .child(unit_label),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(format!("Block: {block_name}")),
                                )
                                .child(sibling_bar),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("hud-rot-btn")
                                        .label("Rotate (R)")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.rotate_selected_unit(cx);
                                            this.focus_handle.focus(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("hud-close-part")
                                        .label("×")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.selected_component = None;
                                            this.selected_unit = None;
                                            this.rewiring_pin = None;
                                            this.focus_handle.focus(window, cx);
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                // Scrollable Body
                .child(
                    div()
                        .id("rts-part-hud-scroll")
                        .flex_1()
                        .overflow_y_scroll()
                        .p_2p5()
                        .flex()
                        .flex_col()
                        .gap_2()
                        // Value + Metadata
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(130.0))
                                        .child(Input::new(&self.value_input).xsmall()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .truncate()
                                        .child(format!("{symbol_id} • LCSC: {lcsc}")),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .truncate()
                                .child(format!("Footprint: {footprint}")),
                        )
                        // Assembly Bucket pills
                        .child(bucket_row)
                        // Pins list
                        .child(pins_col)
                        // Attached Review Pins
                        .child(rev_section),
                ),
        )
    }
}
