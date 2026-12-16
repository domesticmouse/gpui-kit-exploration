use crate::ipc_server::CircuitDocument;
use crate::state::{
    FocusTargetPanel, Selection, WorkbenchState, format_review_target, unit_display_label,
};
use circuit_core::{AssemblyBucket, MutationOp, PinState, ReviewOwner, ReviewStatus};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::form::{field, v_form};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

pub struct InspectorPanel {
    doc: Entity<CircuitDocument>,
    wb: Entity<WorkbenchState>,
    synced_comp_id: Option<Uuid>,
    synced_rev: u64,
    value_input: Entity<InputState>,
    lcsc_input: Entity<InputState>,
    mpn_input: Entity<InputState>,
    notes_input: Entity<InputState>,
    editing_pin: Option<(Uuid, String)>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for InspectorPanel {}

impl InspectorPanel {
    pub fn new(
        doc: Entity<CircuitDocument>,
        wb: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let value_input = cx.new(|cx| InputState::new(window, cx).placeholder("Component value"));
        let lcsc_input = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. C17414"));
        let mpn_input = cx.new(|cx| InputState::new(window, cx).placeholder("Manufacturer P/N"));
        let notes_input = cx.new(|cx| InputState::new(window, cx).placeholder("Design notes"));

        let mut subs = Vec::new();

        // Subscribe to Enter & Blur on all 4 inspector inputs so focus exit commits cleanly to UndoHistory
        for (idx, input_entity) in [
            (0usize, value_input.clone()),
            (1usize, lcsc_input.clone()),
            (2usize, mpn_input.clone()),
            (3usize, notes_input.clone()),
        ] {
            let sub = cx.subscribe_in(&input_entity, window, move |this, _inp, event, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => {
                        this.commit_field(idx, true, window, cx);
                    }
                    InputEvent::Blur => {
                        this.commit_field(idx, false, window, cx);
                    }
                    _ => {}
                }
            });
            subs.push(sub);
        }

        let doc_sub = cx.observe(&doc, |this, _doc, cx| {
            this.synced_rev = 0; // force resync on next render
            cx.notify();
        });
        let wb_sub = cx.observe(&wb, |this, wb, cx| {
            if let Selection::Pin {
                unit_id,
                pin_number,
                ..
            } = &wb.read(cx).selection
            {
                this.editing_pin = Some((*unit_id, pin_number.clone()));
            }
            cx.notify();
        });
        subs.push(doc_sub);
        subs.push(wb_sub);

        Self {
            doc,
            wb,
            synced_comp_id: None,
            synced_rev: 0,
            value_input,
            lcsc_input,
            mpn_input,
            notes_input,
            editing_pin: None,
            focus_handle: cx.focus_handle(),
            _subscriptions: subs,
        }
    }

    fn selected_component_id(&self, cx: &App) -> Option<Uuid> {
        match &self.wb.read(cx).selection {
            Selection::Component(id)
            | Selection::Unit {
                component_id: id, ..
            }
            | Selection::Pin {
                component_id: id, ..
            } => Some(*id),
            _ => None,
        }
    }

    fn sync_inputs_if_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let comp_id = self.selected_component_id(cx);
        let rev = self.doc.read(cx).session.circuit.revision;
        if comp_id == self.synced_comp_id && rev == self.synced_rev {
            return;
        }
        self.synced_comp_id = comp_id;
        self.synced_rev = rev;

        if let Some(cid) = comp_id {
            let comp = self
                .doc
                .read(cx)
                .session
                .circuit
                .components
                .iter()
                .find(|c| c.id == cid)
                .cloned();
            if let Some(c) = comp {
                let val = c.value.clone();
                let lcsc = c.lcsc.unwrap_or_default();
                let mpn = c.mpn.unwrap_or_default();
                let notes = c.notes.unwrap_or_default();
                self.value_input
                    .update(cx, |inp, cx| inp.set_value(val, window, cx));
                self.lcsc_input
                    .update(cx, |inp, cx| inp.set_value(lcsc, window, cx));
                self.mpn_input
                    .update(cx, |inp, cx| inp.set_value(mpn, window, cx));
                self.notes_input
                    .update(cx, |inp, cx| inp.set_value(notes, window, cx));
            }
        }
    }

    fn commit_field(
        &mut self,
        field_idx: usize,
        refocus_panel: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(comp_id) = self.selected_component_id(cx) else {
            return;
        };
        let comp = self
            .doc
            .read(cx)
            .session
            .circuit
            .components
            .iter()
            .find(|c| c.id == comp_id)
            .cloned();
        let Some(comp) = comp else {
            return;
        };

        let mut op = MutationOp::UpdateComponent {
            component: comp.id.to_string(),
            value: None,
            assembly_bucket: None,
            lcsc: None,
            mpn: None,
            notes: None,
        };
        let mut summary = None;

        match field_idx {
            0 => {
                let new_val = self.value_input.read(cx).value().trim().to_string();
                if !new_val.is_empty() && new_val != comp.value {
                    summary = Some(format!("Inspector: {} value -> {}", comp.refdes, new_val));
                    if let MutationOp::UpdateComponent { value, .. } = &mut op {
                        *value = Some(new_val);
                    }
                }
            }
            1 => {
                let new_lcsc = self.lcsc_input.read(cx).value().trim().to_string();
                let old_lcsc = comp.lcsc.as_deref().unwrap_or("");
                if new_lcsc != old_lcsc {
                    summary = Some(format!("Inspector: {} LCSC -> {}", comp.refdes, new_lcsc));
                    if let MutationOp::UpdateComponent { lcsc, .. } = &mut op {
                        *lcsc = Some(new_lcsc);
                    }
                }
            }
            2 => {
                let new_mpn = self.mpn_input.read(cx).value().trim().to_string();
                let old_mpn = comp.mpn.as_deref().unwrap_or("");
                if new_mpn != old_mpn {
                    summary = Some(format!("Inspector: {} MPN -> {}", comp.refdes, new_mpn));
                    if let MutationOp::UpdateComponent { mpn, .. } = &mut op {
                        *mpn = Some(new_mpn);
                    }
                }
            }
            _ => {
                let new_notes = self.notes_input.read(cx).value().trim().to_string();
                let old_notes = comp.notes.as_deref().unwrap_or("");
                if new_notes != old_notes {
                    summary = Some(format!("Inspector: {} notes updated", comp.refdes));
                    if let MutationOp::UpdateComponent { notes, .. } = &mut op {
                        *notes = Some(new_notes);
                    }
                }
            }
        }

        if let Some(summary) = summary {
            let _ = self.doc.update(cx, |d, cx| d.apply_ops(summary, vec![op], cx));
        }

        if refocus_panel {
            self.focus_handle.focus(window, cx);
        }
    }

    fn render_component_inspector(
        &mut self,
        comp_id: Uuid,
        focused_unit_id: Option<Uuid>,
        focused_pin_num: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let circuit = self.doc.read(cx).session.circuit.clone();
        let Some(comp) = circuit.components.iter().find(|c| c.id == comp_id) else {
            return div()
                .p_4()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Component not found.")
                .into_any_element();
        };

        let refdes = comp.refdes.clone();
        let cur_bucket = comp.assembly_bucket;
        let buckets = [
            (AssemblyBucket::BasicSmd, "Basic SMD"),
            (AssemblyBucket::ExtendedSmd, "Extended"),
            (AssemblyBucket::ManualTht, "Manual THT"),
            (AssemblyBucket::Dnp, "DNP"),
        ];

        let units_to_show: Vec<_> = if let Some(uid) = focused_unit_id {
            comp.units.iter().filter(|u| u.id == uid).cloned().collect()
        } else {
            comp.units.clone()
        };

        let all_nets: Vec<(Uuid, String, bool)> = circuit
            .nets
            .iter()
            .map(|n| (n.id, n.name.clone(), n.is_power_rail))
            .collect();

        let mut unit_cards: Vec<Div> = Vec::new();
        for unit in units_to_show {
            let ulabel = unit_display_label(comp, &unit);
            let bname = unit
                .block_id
                .and_then(|id| circuit.block_name(id))
                .unwrap_or("Unassigned")
                .to_string();
            let unit_id = unit.id;
            let unit_num = unit.unit_number;
            let comp_ref = comp.refdes.clone();

            let mut pin_rows: Vec<Div> = Vec::new();
            for pin in unit.pins {
                let pin_num = pin.number.clone();
                let is_expanded = self
                    .editing_pin
                    .as_ref()
                    .is_some_and(|(u, p)| *u == unit_id && *p == pin_num)
                    || focused_pin_num.as_deref().is_some_and(|p| p == pin_num);
                let state_label = match pin.state {
                    PinState::Floating => "FLOATING".to_string(),
                    PinState::NoConnect => "No-Connect".to_string(),
                    PinState::Connected { net_id } => circuit
                        .net_name(net_id)
                        .unwrap_or("<unknown>")
                        .to_string(),
                };
                let current_net_id = match pin.state {
                    PinState::Connected { net_id } => Some(net_id),
                    _ => None,
                };
                let is_floating = matches!(pin.state, PinState::Floating);
                let pin_num_click = pin_num.clone();

                let bg_row = if is_expanded {
                    cx.theme().secondary
                } else {
                    cx.theme().background
                };
                let pill_bg = if is_floating {
                    cx.theme().danger
                } else {
                    cx.theme().muted
                };
                let pill_fg = if is_floating {
                    cx.theme().danger_foreground
                } else {
                    cx.theme().foreground
                };
                let muted_fg = cx.theme().muted_foreground;

                let mut row_box = v_flex().gap_1().p_1p5().rounded_sm().bg(bg_row).child(
                    h_flex()
                        .id(SharedString::from(format!("pin-row-{unit_id}-{pin_num}")))
                        .justify_between()
                        .items_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let key = (unit_id, pin_num_click.clone());
                            if this.editing_pin.as_ref() == Some(&key) {
                                this.editing_pin = None;
                            } else {
                                this.editing_pin = Some(key);
                            }
                            cx.notify();
                        }))
                        .child(div().text_xs().child(format!(
                            "Pin {} ({}) • {:?}",
                            pin.number,
                            if pin.name.is_empty() { "~" } else { &pin.name },
                            pin.electrical_type
                        )))
                        .child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .text_xs()
                                .bg(pill_bg)
                                .text_color(pill_fg)
                                .child(state_label),
                        ),
                );

                if is_expanded {
                    let pn_disc = pin_num.clone();
                    let pn_nc = pin_num.clone();
                    let cr_disc = comp_ref.clone();
                    let cr_nc = comp_ref.clone();

                    let mut net_buttons: Vec<Button> = Vec::new();
                    for (nid, nname, _is_pwr) in &all_nets {
                        let nid = *nid;
                        let is_cur = current_net_id == Some(nid);
                        let pn_c = pin_num.clone();
                        let cr_c = comp_ref.clone();
                        let nn_c = nname.clone();
                        let btn = Button::new(SharedString::from(format!(
                            "wire-{unit_id}-{pin_num}-{nid}"
                        )))
                        .label(nname.clone())
                        .xsmall()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let summary = format!("Wire {cr_c}.{pn_c} -> {nn_c}");
                            let _ = this.doc.update(cx, |d, cx| {
                                d.apply_ops(
                                    summary,
                                    vec![MutationOp::ConnectPin {
                                        component: comp_id.to_string(),
                                        unit: Some(unit_num),
                                        pin: pn_c.clone(),
                                        net: nid.to_string(),
                                    }],
                                    cx,
                                )
                            });
                        }));
                        net_buttons.push(if is_cur { btn.primary() } else { btn.ghost() });
                    }

                    row_box = row_box.child(
                        v_flex()
                            .gap_1()
                            .pt_1()
                            .child(
                                h_flex()
                                    .gap_1()
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "disc-{unit_id}-{pin_num}"
                                        )))
                                        .label("Disconnect")
                                        .xsmall()
                                        .outline()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let summary = format!("Disconnect {cr_disc}.{pn_disc}");
                                            let _ = this.doc.update(cx, |d, cx| {
                                                d.apply_ops(
                                                    summary,
                                                    vec![MutationOp::DisconnectPin {
                                                        component: comp_id.to_string(),
                                                        unit: Some(unit_num),
                                                        pin: pn_disc.clone(),
                                                    }],
                                                    cx,
                                                )
                                            });
                                        })),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "nc-{unit_id}-{pin_num}"
                                        )))
                                        .label("No-Connect")
                                        .xsmall()
                                        .outline()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let summary =
                                                format!("Mark {cr_nc}.{pn_nc} No-Connect");
                                            let _ = this.doc.update(cx, |d, cx| {
                                                d.apply_ops(
                                                    summary,
                                                    vec![MutationOp::SetPinNoConnect {
                                                        component: comp_id.to_string(),
                                                        unit: Some(unit_num),
                                                        pin: pn_nc.clone(),
                                                    }],
                                                    cx,
                                                )
                                            });
                                        })),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted_fg)
                                    .child("Connect to Net:"),
                            )
                            .child(h_flex().gap_1().flex_wrap().children(net_buttons)),
                    );
                }

                pin_rows.push(row_box);
            }

            let border_col = cx.theme().border;
            let muted_fg = cx.theme().muted_foreground;
            unit_cards.push(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(border_col)
                    .child(
                        h_flex()
                            .justify_between()
                            .child(div().text_xs().font_semibold().child(ulabel))
                            .child(div().text_xs().text_color(muted_fg).child(bname)),
                    )
                    .children(pin_rows),
            );
        }

        let border_col = cx.theme().border;
        let muted_fg = cx.theme().muted_foreground;

        v_flex()
            .gap_3()
            .p_3()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        v_flex()
                            .child(div().text_base().font_semibold().child(comp.refdes.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted_fg)
                                    .child(format!("{} • {}", comp.symbol_id, comp.footprint)),
                            ),
                    )
                    .child(Badge::new().child(comp.assembly_bucket.label())),
            )
            .child(
                v_form()
                    .small()
                    .child(
                        field()
                            .label("Value (Enter or Blur commits)")
                            .child(Input::new(&self.value_input).xsmall()),
                    )
                    .child(
                        field().label("Assembly Bucket").child(
                            h_flex().gap_1().flex_wrap().children(buckets.into_iter().map(
                                |(b, label)| {
                                    let rd = refdes.clone();
                                    let btn = Button::new(SharedString::from(format!(
                                        "insp-bkt-{comp_id}-{label}"
                                    )))
                                    .label(label)
                                    .xsmall()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let summary = format!(
                                            "Inspector: {} bucket -> {}",
                                            rd,
                                            b.label()
                                        );
                                        let _ = this.doc.update(cx, |d, cx| {
                                            d.apply_ops(
                                                summary,
                                                vec![MutationOp::UpdateComponent {
                                                    component: comp_id.to_string(),
                                                    value: None,
                                                    assembly_bucket: Some(b),
                                                    lcsc: None,
                                                    mpn: None,
                                                    notes: None,
                                                }],
                                                cx,
                                            )
                                        });
                                    }));
                                    if b == cur_bucket {
                                        btn.primary()
                                    } else {
                                        btn.outline()
                                    }
                                },
                            )),
                        ),
                    )
                    .child(
                        field()
                            .label("LCSC Part #")
                            .child(Input::new(&self.lcsc_input).xsmall()),
                    )
                    .child(
                        field()
                            .label("MPN")
                            .child(Input::new(&self.mpn_input).xsmall()),
                    )
                    .child(
                        field()
                            .label("Notes")
                            .child(Input::new(&self.notes_input).xsmall()),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(border_col)
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(muted_fg)
                                    .child("PIN WIRING (CLICK PIN TO REWIRE)"),
                            )
                            .when(focused_unit_id.is_some() && comp.units.len() > 1, |this| {
                                this.child(
                                    Button::new("show-all-units-btn")
                                        .label("All Units")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.wb.update(cx, |w, cx| {
                                                w.select(Selection::Component(comp_id), cx);
                                            });
                                        })),
                                )
                            }),
                    )
                    .children(unit_cards),
            )
            .into_any_element()
    }

    fn render_net_inspector(&self, net_id: Uuid, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let circuit = self.doc.read(cx).session.circuit.clone();
        let Some(net) = circuit.nets.iter().find(|n| n.id == net_id) else {
            return div().p_4().text_xs().child("Net not found.").into_any_element();
        };

        let mut attached = Vec::new();
        for comp in &circuit.components {
            for unit in &comp.units {
                for pin in &unit.pins {
                    if matches!(pin.state, PinState::Connected { net_id: nid } if nid == net.id) {
                        attached.push((
                            comp.id,
                            unit.id,
                            unit_display_label(comp, unit),
                            pin.number.clone(),
                            pin.name.clone(),
                            format!("{:?}", pin.electrical_type),
                        ));
                    }
                }
            }
        }

        v_flex()
            .gap_3()
            .p_3()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_base().font_semibold().child(format!("Net: {}", net.name)))
                    .when(net.is_power_rail, |this| {
                        this.child(Badge::new().child("Power Rail"))
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "Externally driven: {} • Class: {} • {} connected pin(s)",
                        if net.externally_driven { "yes" } else { "no" },
                        net.net_class.as_deref().unwrap_or("Default"),
                        attached.len()
                    )),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("CONNECTED PINS (CLICK TO INSPECT/REWIRE)"),
                    )
                    .children(attached.into_iter().map(
                        |(cid, uid, ulabel, pnum, pname, ptype)| {
                            let pnum_c = pnum.clone();
                            div()
                                .id(SharedString::from(format!("net-pin-{uid}-{pnum}")))
                                .px_2()
                                .py_1p5()
                                .rounded_sm()
                                .border_1()
                                .border_color(theme.border)
                                .cursor_pointer()
                                .text_xs()
                                .child(format!(
                                    "{ulabel}.{pnum} ({}) • {ptype}",
                                    if pname.is_empty() { "~" } else { &pname }
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.wb.update(cx, |w, cx| {
                                        w.select_and_focus(
                                            Selection::Pin {
                                                component_id: cid,
                                                unit_id: uid,
                                                pin_number: pnum_c.clone(),
                                            },
                                            FocusTargetPanel::Connectivity,
                                            cx,
                                        );
                                    });
                                }))
                        },
                    )),
            )
            .into_any_element()
    }

    fn render_block_inspector(&self, block_id: Uuid, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let circuit = self.doc.read(cx).session.circuit.clone();
        let Some(block) = circuit.blocks.iter().find(|b| b.id == block_id) else {
            return div().p_4().text_xs().child("Block not found.").into_any_element();
        };

        let mut units = Vec::new();
        for comp in &circuit.components {
            for unit in &comp.units {
                if unit.block_id == Some(block_id) {
                    units.push((
                        comp.id,
                        unit.id,
                        unit_display_label(comp, unit),
                        comp.value.clone(),
                    ));
                }
            }
        }

        v_flex()
            .gap_3()
            .p_3()
            .child(div().text_base().font_semibold().child(block.name.clone()))
            .when_some(block.description.clone(), |this, desc| {
                this.child(div().text_xs().text_color(theme.muted_foreground).child(desc))
            })
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child(format!("UNITS IN BLOCK ({})", units.len())),
                    )
                    .children(units.into_iter().map(|(cid, uid, ulabel, val)| {
                        div()
                            .id(SharedString::from(format!("blk-unit-{uid}")))
                            .px_2()
                            .py_1p5()
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.border)
                            .cursor_pointer()
                            .text_xs()
                            .child(format!("{ulabel}  —  {val}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.wb.update(cx, |w, cx| {
                                    w.select(
                                        Selection::Unit {
                                            component_id: cid,
                                            unit_id: uid,
                                        },
                                        cx,
                                    );
                                });
                            }))
                    })),
            )
            .into_any_element()
    }

    fn render_review_pin_inspector(&self, rpin_id: Uuid, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let circuit = self.doc.read(cx).session.circuit.clone();
        let Some(rpin) = circuit.review_pins.iter().find(|p| p.id == rpin_id) else {
            return div().p_4().text_xs().child("Review Pin not found.").into_any_element();
        };

        let is_resolved = rpin.status == ReviewStatus::Resolved;
        let owner_str = match rpin.owner {
            ReviewOwner::Human => "Human",
            ReviewOwner::Agent => "Agent",
        };
        let target_str = format_review_target(&circuit, &rpin.target);
        let title = rpin.title.clone();

        v_flex()
            .gap_3()
            .p_3()
            .child(div().text_base().font_semibold().child(title.clone()))
            .child(
                h_flex()
                    .gap_1p5()
                    .child(Badge::new().child(owner_str))
                    .child(Badge::new().child(if is_resolved { "Resolved" } else { "Open" }))
                    .child(Badge::new().child(target_str)),
            )
            .child(
                Button::new("insp-resolve-rpin")
                    .label(if is_resolved {
                        "Reopen Review Pin"
                    } else {
                        "Resolve Review Pin"
                    })
                    .xsmall()
                    .primary()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let next_resolved = !is_resolved;
                        let summary = format!(
                            "{} Review Pin '{}'",
                            if next_resolved { "Resolve" } else { "Reopen" },
                            title
                        );
                        let _ = this.doc.update(cx, |d, cx| {
                            d.apply_ops(
                                summary,
                                vec![MutationOp::ResolveReviewPin {
                                    id: rpin_id.to_string(),
                                    resolved: next_resolved,
                                }],
                                cx,
                            )
                        });
                    })),
            )
            .children(rpin.comments.iter().map(|c| {
                v_flex()
                    .gap_0p5()
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .child(format!("{} ({:?})", c.author, c.owner)),
                    )
                    .child(div().text_xs().child(c.body.clone()))
            }))
            .into_any_element()
    }
}

impl Focusable for InspectorPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for InspectorPanel {
    fn panel_name(&self) -> &'static str {
        "InspectorPanel"
    }

    fn closable(&self, _cx: &App) -> bool {
        false
    }
}

impl Panel for InspectorPanel {
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        "Inspector"
    }
}

impl Render for InspectorPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_inputs_if_needed(window, cx);
        let selection = self.wb.read(cx).selection.clone();
        let bg = cx.theme().background;
        let muted_fg = cx.theme().muted_foreground;

        let body = match selection {
            Selection::Component(cid) => self.render_component_inspector(cid, None, None, cx),
            Selection::Unit {
                component_id,
                unit_id,
            } => self.render_component_inspector(component_id, Some(unit_id), None, cx),
            Selection::Pin {
                component_id,
                unit_id,
                pin_number,
            } => self.render_component_inspector(component_id, Some(unit_id), Some(pin_number), cx),
            Selection::Net(nid) => self.render_net_inspector(nid, cx),
            Selection::Block(bid) => self.render_block_inspector(bid, cx),
            Selection::ReviewPin(rpid) => self.render_review_pin_inspector(rpid, cx),
            Selection::None => v_flex()
                .p_4()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .child("Nothing Selected"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted_fg)
                        .child("Select a Block, Unit, Component, Pin, Net, or Review Pin from the Outline, BOM, Connectivity table, or Cmd+K Command Palette to inspect and edit it."),
                )
                .into_any_element(),
        };

        div()
            .id("inspector-scroll")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(bg)
            .overflow_y_scrollbar()
            .child(body)
    }
}
