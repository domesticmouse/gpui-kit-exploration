use crate::lsp::diagnostic_line;
use crate::{DualPaneIdeApp, SideTab};
use circuit_core::{
    AssemblyBucket, Circuit, ErcSeverity, MutationOp, PinState, ReviewOwner, ReviewPinTarget,
    ReviewPinTargetInput, ReviewStatus,
};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

fn unit_label(refdes: &str, unit_count: usize, suffix: &str) -> String {
    if unit_count > 1 && !suffix.is_empty() {
        format!("{refdes}{suffix}")
    } else {
        refdes.to_string()
    }
}

fn target_display(circuit: &Circuit, target: &ReviewPinTarget) -> String {
    match target {
        ReviewPinTarget::Circuit => "Circuit".to_string(),
        ReviewPinTarget::Block { block_id } => format!(
            "Block {}",
            circuit.block_name(*block_id).unwrap_or("orphaned")
        ),
        ReviewPinTarget::Component { component_id } => circuit
            .components
            .iter()
            .find(|c| c.id == *component_id)
            .map(|c| c.refdes.clone())
            .unwrap_or_else(|| "orphaned component".to_string()),
        ReviewPinTarget::Unit {
            component_id,
            unit_id,
        } => circuit
            .components
            .iter()
            .find(|c| c.id == *component_id)
            .and_then(|c| {
                let n = c.units.len();
                c.units
                    .iter()
                    .find(|u| u.id == *unit_id)
                    .map(|u| unit_label(&c.refdes, n, &u.suffix))
            })
            .unwrap_or_else(|| "orphaned unit".to_string()),
        ReviewPinTarget::Pin {
            component_id,
            unit_id,
            pin_number,
        } => circuit
            .components
            .iter()
            .find(|c| c.id == *component_id)
            .and_then(|c| {
                let n = c.units.len();
                c.units
                    .iter()
                    .find(|u| u.id == *unit_id)
                    .map(|u| format!("{}.{pin_number}", unit_label(&c.refdes, n, &u.suffix)))
            })
            .unwrap_or_else(|| format!("orphaned pin {pin_number}")),
        ReviewPinTarget::Net { net_id } => {
            format!("Net {}", circuit.net_name(*net_id).unwrap_or("orphaned"))
        }
    }
}

impl DualPaneIdeApp {
    pub fn render_side_pane(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let doc_ref = self.doc.read(cx);
        let circuit = doc_ref.session.circuit.clone();
        let erc = doc_ref.session.erc();
        let active_erc = erc.iter().filter(|d| !d.waived).count()
            + usize::from(self.parse_error.is_some());
        let open_rpins = circuit
            .review_pins
            .iter()
            .filter(|p| p.status == ReviewStatus::Open)
            .count();

        let selected_tab_ix = match self.active_tab {
            SideTab::Outline => 0,
            SideTab::Topology => 1,
            SideTab::Erc => 2,
            SideTab::ReviewPins => 3,
        };

        let tab_bar = TabBar::new("ide-side-tabs")
            .selected_index(selected_tab_ix)
            .on_click(cx.listener(|this, ix: &usize, _window, cx| {
                this.active_tab = match *ix {
                    0 => SideTab::Outline,
                    1 => SideTab::Topology,
                    2 => SideTab::Erc,
                    _ => SideTab::ReviewPins,
                };
                cx.notify();
            }))
            .child(Tab::new().label("Outline"))
            .child(Tab::new().label("Topology"))
            .child(Tab::new().label(format!("ERC ({active_erc})")))
            .child(Tab::new().label(format!("Review ({open_rpins})")));

        let body = match self.active_tab {
            SideTab::Outline => self.render_outline_tab(&circuit, cx),
            SideTab::Topology => self.render_topology_tab(&circuit, cx),
            SideTab::Erc => self.render_erc_tab(&circuit, &erc, cx),
            SideTab::ReviewPins => self.render_review_pins_tab(&circuit, cx),
        };

        v_flex()
            .size_full()
            .bg(theme.background)
            .child(
                div()
                    .w_full()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(tab_bar),
            )
            .child(div().flex_1().min_h_0().w_full().child(body))
            .into_any_element()
    }

    fn render_outline_tab(&mut self, circuit: &Circuit, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let filter = self.filter_input.read(cx).value().to_ascii_lowercase();

        // Assembly bucket counts
        let mut basic_n = 0usize;
        let mut ext_n = 0usize;
        let mut tht_n = 0usize;
        let mut dnp_n = 0usize;
        for c in &circuit.components {
            match c.assembly_bucket {
                AssemblyBucket::BasicSmd => basic_n += 1,
                AssemblyBucket::ExtendedSmd => ext_n += 1,
                AssemblyBucket::ManualTht => tht_n += 1,
                AssemblyBucket::Dnp => dnp_n += 1,
            }
        }

        let mut list = v_flex().gap_3().p_3();

        // Bucket summary pills
        list = list.child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .child(Badge::new().child(format!("Basic SMD: {basic_n}")))
                .child(Badge::new().child(format!("Ext SMD: {ext_n}")))
                .child(Badge::new().child(format!("Manual THT: {tht_n}")))
                .child(Badge::new().child(format!("DNP: {dnp_n}"))),
        );

        // Blocks & Units section
        list = list.child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(theme.muted_foreground)
                .child("BLOCKS & UNITS (click to jump in YAML & inspect)"),
        );

        for blk in &circuit.blocks {
            let blk_id = blk.id;
            let blk_line = self
                .yaml_index
                .block_lines
                .get(&blk_id)
                .copied()
                .unwrap_or(0);

            let mut unit_rows = Vec::new();
            for comp in &circuit.components {
                let ucount = comp.units.len();
                for unit in &comp.units {
                    if unit.block_id != Some(blk_id) {
                        continue;
                    }
                    let ulabel = unit_label(&comp.refdes, ucount, &unit.suffix);
                    if !filter.is_empty()
                        && !ulabel.to_ascii_lowercase().contains(&filter)
                        && !comp.value.to_ascii_lowercase().contains(&filter)
                        && !blk.name.to_ascii_lowercase().contains(&filter)
                        && !comp.assembly_bucket.label().to_ascii_lowercase().contains(&filter)
                    {
                        continue;
                    }
                    let is_selected = self.selected_unit == Some((comp.id, unit.id))
                        || (self.selected_unit.is_none() && self.selected_component == Some(comp.id));
                    let comp_id = comp.id;
                    let unit_id = unit.id;
                    let comp_value = comp.value.clone();
                    let bucket_label = comp.assembly_bucket.label();
                    let pin_count = unit.pins.len();
                    let jump_line = if ucount > 1 {
                        self.yaml_index
                            .unit_lines
                            .get(&unit_id)
                            .or_else(|| self.yaml_index.component_lines.get(&comp_id))
                            .copied()
                            .unwrap_or(0)
                    } else {
                        self.yaml_index
                            .component_lines
                            .get(&comp_id)
                            .or_else(|| self.yaml_index.unit_lines.get(&unit_id))
                            .copied()
                            .unwrap_or(0)
                    };

                    unit_rows.push(
                        div()
                            .id(SharedString::from(format!("unit-{unit_id}")))
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .when(is_selected, |d| d.bg(theme.accent))
                            .hover(|d| d.bg(theme.muted))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_unit(comp_id, unit_id, &comp_value, window, cx);
                                this.jump_to_line(jump_line, window, cx);
                            }))
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .child(ulabel),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(comp.value.clone()),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!("{pin_count}p")),
                                            )
                                            .child(Badge::new().child(bucket_label)),
                                    ),
                            ),
                    );
                }
            }

            if !filter.is_empty() && unit_rows.is_empty() && !blk.name.to_ascii_lowercase().contains(&filter) {
                continue;
            }

            let mut blk_card = v_flex()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .p_2()
                .gap_1()
                .child(
                    div()
                        .id(SharedString::from(format!("blk-{blk_id}")))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.jump_to_line(blk_line, window, cx);
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_semibold()
                                        .child(blk.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(format!("{} units • L{}", unit_rows.len(), blk_line + 1)),
                                ),
                        ),
                );
            for row in unit_rows {
                blk_card = blk_card.child(row);
            }
            list = list.child(blk_card);
        }

        // Power Rails & Nets section
        list = list.child(
            div()
                .pt_2()
                .text_xs()
                .font_semibold()
                .text_color(theme.muted_foreground)
                .child("POWER RAILS & NETS"),
        );

        let mut nets_sorted = circuit.nets.clone();
        nets_sorted.sort_by(|a, b| {
            b.is_power_rail
                .cmp(&a.is_power_rail)
                .then_with(|| a.name.cmp(&b.name))
        });

        let mut net_wrap = h_flex().flex_wrap().gap_1();
        for net in nets_sorted {
            if !filter.is_empty() && !net.name.to_ascii_lowercase().contains(&filter) {
                continue;
            }
            let net_id = net.id;
            let net_line = self
                .yaml_index
                .net_lines
                .get(&net_id)
                .copied()
                .unwrap_or(0);
            let is_sel = self.selected_net == Some(net_id);
            let label = if net.is_power_rail {
                format!("⚡ {}", net.name)
            } else {
                net.name.clone()
            };
            net_wrap = net_wrap.child(
                div()
                    .id(SharedString::from(format!("net-chip-{net_id}")))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(if is_sel { theme.primary } else { theme.border })
                    .bg(if is_sel { theme.accent } else { theme.secondary })
                    .cursor_pointer()
                    .text_xs()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.selected_net = Some(net_id);
                        this.jump_to_line(net_line, window, cx);
                    }))
                    .child(label),
            );
        }
        list = list.child(net_wrap);

        // Quick Inspector pinned at bottom when a component/unit is selected
        let inspector = self.render_quick_inspector(circuit, cx);

        v_flex()
            .size_full()
            .child(
                div()
                    .p_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(Input::new(&self.filter_input).small()),
            )
            .child(
                div()
                    .id("outline-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list),
            )
            .when_some(inspector, |this, panel| {
                this.child(
                    div()
                        .border_t_1()
                        .border_color(theme.border)
                        .max_h(px(280.))
                        .id("quick-inspector-scroll")
                        .overflow_y_scroll()
                        .child(panel),
                )
            })
            .into_any_element()
    }

    fn render_quick_inspector(
        &mut self,
        circuit: &Circuit,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let comp_id = self.selected_component?;
        let comp = circuit.components.iter().find(|c| c.id == comp_id)?;
        let theme = cx.theme().clone();
        let refdes = comp.refdes.clone();
        let ucount = comp.units.len();
        let unit = self
            .selected_unit
            .and_then(|(_, uid)| comp.units.iter().find(|u| u.id == uid))
            .or_else(|| comp.units.first())?;
        let ulabel = unit_label(&comp.refdes, ucount, &unit.suffix);

        let mut panel = v_flex()
            .p_3()
            .gap_2()
            .bg(theme.secondary)
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(format!("Quick Edit: {ulabel} ({})", comp.symbol_id)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(comp.lcsc.clone().unwrap_or_else(|| "no LCSC".to_string())),
                    ),
            );

        // Value editor row
        let refdes_for_val = refdes.clone();
        panel = panel.child(
            h_flex()
                .items_center()
                .gap_2()
                .child(div().text_xs().w(px(46.)).child("Value"))
                .child(div().flex_1().child(Input::new(&self.value_input).small()))
                .child(
                    Button::new("apply-val-btn")
                        .label("Apply")
                        .xsmall()
                        .primary()
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            let new_val = this.value_input.read(cx).value().to_string();
                            let op = MutationOp::UpdateComponent {
                                component: refdes_for_val.clone(),
                                value: Some(new_val.clone()),
                                assembly_bucket: None,
                                lcsc: None,
                                mpn: None,
                                notes: None,
                            };
                            this.doc.update(cx, |d, cx| {
                                let _ = d.apply_ui_batch(
                                    format!("Set {refdes_for_val} value = {new_val}"),
                                    &[op],
                                    cx,
                                );
                            });
                        })),
                ),
        );

        // Assembly bucket switcher
        let mut bucket_row = h_flex().items_center().gap_1().flex_wrap();
        for bucket in [
            AssemblyBucket::BasicSmd,
            AssemblyBucket::ExtendedSmd,
            AssemblyBucket::ManualTht,
            AssemblyBucket::Dnp,
        ] {
            let active = comp.assembly_bucket == bucket;
            let r_clone = refdes.clone();
            let btn = Button::new(SharedString::from(format!("bkt-{:?}", bucket)))
                .label(bucket.label())
                .xsmall();
            let btn = if active { btn.primary() } else { btn.ghost() };
            bucket_row = bucket_row.child(btn.on_click(cx.listener(move |this, _, _window, cx| {
                let op = MutationOp::UpdateComponent {
                    component: r_clone.clone(),
                    value: None,
                    assembly_bucket: Some(bucket),
                    lcsc: None,
                    mpn: None,
                    notes: None,
                };
                this.doc.update(cx, |d, cx| {
                    let _ = d.apply_ui_batch(
                        format!("Set {r_clone} bucket = {}", bucket.label()),
                        &[op],
                        cx,
                    );
                });
            })));
        }
        panel = panel.child(bucket_row);

        // Pins & inline rewire picker
        for pin in &unit.pins {
            let pnum = pin.number.clone();
            let state_text = match pin.state {
                PinState::Connected { net_id } => {
                    circuit.net_name(net_id).unwrap_or("?").to_string()
                }
                PinState::Floating => "FLOATING".to_string(),
                PinState::NoConnect => "NC".to_string(),
            };
            let is_rewiring = self
                .rewiring_pin
                .as_ref()
                .is_some_and(|(r, p)| r == &refdes && p == &pnum);
            let r_toggle = refdes.clone();
            let p_toggle = pnum.clone();
            let pin_line = self
                .yaml_index
                .pin_lines
                .get(&(refdes.to_ascii_uppercase(), pnum.clone()))
                .map(|i| i.state_line)
                .unwrap_or(0);

            panel = panel.child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(theme.background)
                    .child(
                        div()
                            .id(SharedString::from(format!("insp-pin-{refdes}-{pnum}")))
                            .cursor_pointer()
                            .text_xs()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.jump_to_line(pin_line, window, cx);
                            }))
                            .child(format!(
                                "Pin {} ({}) → {}",
                                pin.number, pin.name, state_text
                            )),
                    )
                    .child(
                        Button::new(SharedString::from(format!("rewire-{refdes}-{pnum}")))
                            .label(if is_rewiring { "Close" } else { "Rewire" })
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                if is_rewiring {
                                    this.rewiring_pin = None;
                                } else {
                                    this.rewiring_pin = Some((r_toggle.clone(), p_toggle.clone()));
                                }
                                cx.notify();
                            })),
                    ),
            );

            if is_rewiring {
                let mut picker = h_flex().flex_wrap().gap_1().pl_2().pb_1();
                // Floating / NC options
                let r_fl = refdes.clone();
                let p_fl = pnum.clone();
                let u_num = unit.unit_number;
                picker = picker.child(
                    Button::new(SharedString::from(format!("pick-float-{pnum}")))
                        .label("Floating")
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            let op = MutationOp::DisconnectPin {
                                component: r_fl.clone(),
                                unit: Some(u_num),
                                pin: p_fl.clone(),
                            };
                            this.doc.update(cx, |d, cx| {
                                let _ = d.apply_ui_batch(
                                    format!("Disconnect {r_fl}.{p_fl}"),
                                    &[op],
                                    cx,
                                );
                            });
                            this.rewiring_pin = None;
                            cx.notify();
                        })),
                );
                let r_nc = refdes.clone();
                let p_nc = pnum.clone();
                picker = picker.child(
                    Button::new(SharedString::from(format!("pick-nc-{pnum}")))
                        .label("NoConnect")
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            let op = MutationOp::SetPinNoConnect {
                                component: r_nc.clone(),
                                unit: Some(u_num),
                                pin: p_nc.clone(),
                            };
                            this.doc.update(cx, |d, cx| {
                                let _ = d.apply_ui_batch(
                                    format!("Set {r_nc}.{p_nc} NoConnect"),
                                    &[op],
                                    cx,
                                );
                            });
                            this.rewiring_pin = None;
                            cx.notify();
                        })),
                );
                for net in &circuit.nets {
                    let r_net = refdes.clone();
                    let p_net = pnum.clone();
                    let n_name = net.name.clone();
                    let n_id = net.id;
                    picker = picker.child(
                        Button::new(SharedString::from(format!("pick-net-{pnum}-{n_id}")))
                            .label(n_name.clone())
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                let op = MutationOp::ConnectPin {
                                    component: r_net.clone(),
                                    unit: Some(u_num),
                                    pin: p_net.clone(),
                                    net: n_name.clone(),
                                };
                                this.doc.update(cx, |d, cx| {
                                    let _ = d.apply_ui_batch(
                                        format!("Connect {r_net}.{p_net} -> {n_name}"),
                                        &[op],
                                        cx,
                                    );
                                });
                                this.rewiring_pin = None;
                                cx.notify();
                            })),
                    );
                }
                panel = panel.child(picker);
            }
        }

        Some(panel.into_any_element())
    }

    fn render_topology_tab(&mut self, circuit: &Circuit, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();

        // Compute which nets touch which blocks (excluding power rails for signal-flow clarity)
        let mut net_blocks: BTreeMap<Uuid, BTreeSet<Uuid>> = BTreeMap::new();
        for comp in &circuit.components {
            for unit in &comp.units {
                if let Some(bid) = unit.block_id {
                    for pin in &unit.pins {
                        if let PinState::Connected { net_id } = pin.state {
                            net_blocks.entry(net_id).or_default().insert(bid);
                        }
                    }
                }
            }
        }

        let mut content = v_flex().p_3().gap_3();
        content = content.child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Read-only functional block topology & inter-block signal flow (click any block, unit, or net to jump to YAML)."),
        );

        for blk in &circuit.blocks {
            let blk_id = blk.id;
            let blk_line = self
                .yaml_index
                .block_lines
                .get(&blk_id)
                .copied()
                .unwrap_or(0);

            // Key units in this block (op-amp / active ICs first)
            let mut units_in_blk: Vec<(String, String, Uuid, Uuid, usize)> = Vec::new();
            for comp in &circuit.components {
                let ucount = comp.units.len();
                for unit in &comp.units {
                    if unit.block_id == Some(blk_id) {
                        let line = if ucount > 1 {
                            self.yaml_index
                                .unit_lines
                                .get(&unit.id)
                                .or_else(|| self.yaml_index.component_lines.get(&comp.id))
                                .copied()
                                .unwrap_or(0)
                        } else {
                            self.yaml_index
                                .component_lines
                                .get(&comp.id)
                                .or_else(|| self.yaml_index.unit_lines.get(&unit.id))
                                .copied()
                                .unwrap_or(0)
                        };
                        units_in_blk.push((
                            unit_label(&comp.refdes, ucount, &unit.suffix),
                            comp.value.clone(),
                            comp.id,
                            unit.id,
                            line,
                        ));
                    }
                }
            }

            // Inter-block signal nets touching this block
            let mut inter_nets: Vec<(Uuid, String, Vec<String>, usize)> = Vec::new();
            for net in &circuit.nets {
                if net.is_power_rail {
                    continue;
                }
                if let Some(blocks) = net_blocks.get(&net.id) {
                    if blocks.contains(&blk_id) && blocks.len() > 1 {
                        let peers: Vec<String> = blocks
                            .iter()
                            .filter(|&&b| b != blk_id)
                            .filter_map(|&b| circuit.block_name(b).map(|s| s.to_string()))
                            .collect();
                        let line = self
                            .yaml_index
                            .net_lines
                            .get(&net.id)
                            .copied()
                            .unwrap_or(0);
                        inter_nets.push((net.id, net.name.clone(), peers, line));
                    }
                }
            }

            let mut unit_pills = h_flex().flex_wrap().gap_1();
            for (ulabel, val, cid, uid, line) in &units_in_blk {
                let cid = *cid;
                let uid = *uid;
                let line = *line;
                let val_clone = val.clone();
                let is_ic = ulabel.starts_with('U');
                unit_pills = unit_pills.child(
                    div()
                        .id(SharedString::from(format!("topo-u-{uid}")))
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(if is_ic { theme.primary } else { theme.border })
                        .bg(if is_ic { theme.accent } else { theme.secondary })
                        .cursor_pointer()
                        .text_xs()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_unit(cid, uid, &val_clone, window, cx);
                            this.jump_to_line(line, window, cx);
                        }))
                        .child(format!("{ulabel} ({val})")),
                );
            }

            let mut card = v_flex()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .gap_2()
                .child(
                    div()
                        .id(SharedString::from(format!("topo-blk-{blk_id}")))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.jump_to_line(blk_line, window, cx);
                        }))
                        .child(
                            v_flex()
                                .gap_1()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .justify_between()
                                        .child(div().text_sm().font_semibold().child(blk.name.clone()))
                                        .child(Badge::new().child(format!("{} units", units_in_blk.len()))),
                                )
                                .when_some(blk.description.clone(), |d, desc| {
                                    d.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(desc),
                                    )
                                }),
                        ),
                )
                .child(unit_pills);

            if !inter_nets.is_empty() {
                let mut net_row = v_flex().gap_1().pt_1();
                for (nid, nname, peers, nline) in inter_nets {
                    net_row = net_row.child(
                        div()
                            .id(SharedString::from(format!("topo-net-{blk_id}-{nid}")))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(theme.primary)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.selected_net = Some(nid);
                                this.jump_to_line(nline, window, cx);
                            }))
                            .child(format!("↳ Net {nname} ↔ {}", peers.join(", "))),
                    );
                }
                card = card.child(net_row);
            }

            content = content.child(card);
        }

        div()
            .id("topology-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(content)
            .into_any_element()
    }

    fn render_erc_tab(
        &mut self,
        circuit: &Circuit,
        erc: &[circuit_core::ErcDiagnostic],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let mut content = v_flex().p_3().gap_2();

        if let Some(err) = &self.parse_error {
            let line = err.line;
            let msg = err.message.clone();
            content = content.child(
                div()
                    .id("yaml-parse-err-card")
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.danger)
                    .bg(theme.secondary)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.jump_to_line(line, window, cx);
                    }))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .child(Badge::new().child("YAML SYNTAX ERROR"))
                                    .child(div().text_xs().child(format!("Line {}", line + 1))),
                            )
                            .child(div().text_xs().child(msg)),
                    ),
            );
        }

        if erc.is_empty() && self.parse_error.is_none() {
            content = content.child(
                div()
                    .p_4()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("0 ERC diagnostics — circuit is clean."),
            );
        }

        for (ix, diag) in erc.iter().enumerate() {
            let line = diagnostic_line(diag, &self.yaml_index, circuit);
            let sev_label = match diag.severity {
                ErcSeverity::Error => "ERROR",
                ErcSeverity::Warning => "WARN",
                ErcSeverity::Info => "INFO",
            };
            let diag_key = diag.key.clone();
            let waived = diag.waived;

            content = content.child(
                div()
                    .id(SharedString::from(format!("erc-row-{ix}")))
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(if waived {
                        theme.border
                    } else if diag.severity == ErcSeverity::Error {
                        theme.danger
                    } else {
                        theme.warning
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.jump_to_line(line, window, cx);
                    }))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_1()
                                            .child(Badge::new().child(if waived {
                                                "WAIVED"
                                            } else {
                                                sev_label
                                            }))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_semibold()
                                                    .child(diag.code.clone()),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!("L{}", line + 1)),
                                            )
                                            .when(!waived, |h| {
                                                h.child(
                                                    Button::new(SharedString::from(format!(
                                                        "waive-{ix}"
                                                    )))
                                                    .label("Waive")
                                                    .xsmall()
                                                    .ghost()
                                                    .on_click(cx.listener(
                                                        move |this, _, _window, cx| {
                                                            let op = MutationOp::AddErcWaiver {
                                                                diagnostic_key: diag_key.clone(),
                                                                rationale:
                                                                    "Waived during IDE review"
                                                                        .to_string(),
                                                                author: "human".to_string(),
                                                            };
                                                            this.doc.update(cx, |d, cx| {
                                                                let _ = d.apply_ui_batch(
                                                                    format!("Waive {diag_key}"),
                                                                    &[op],
                                                                    cx,
                                                                );
                                                            });
                                                        },
                                                    )),
                                                )
                                            }),
                                    ),
                            )
                            .child(div().text_xs().child(diag.message.clone()))
                            .when_some(diag.waiver_rationale.clone(), |v, r| {
                                v.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(format!("Waiver: {r}")),
                                )
                            }),
                    ),
            );
        }

        div()
            .id("erc-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(content)
            .into_any_element()
    }

    fn render_review_pins_tab(&mut self, circuit: &Circuit, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();

        // Determine target for new Review Pin based on current selection
        let (target_label, target_input) = if let Some((cid, uid)) = self.selected_unit {
            if let Some(comp) = circuit.components.iter().find(|c| c.id == cid) {
                if let Some(unit) = comp.units.iter().find(|u| u.id == uid) {
                    (
                        unit_label(&comp.refdes, comp.units.len(), &unit.suffix),
                        ReviewPinTargetInput::Unit {
                            component: comp.refdes.clone(),
                            unit: unit.unit_number,
                        },
                    )
                } else {
                    (
                        comp.refdes.clone(),
                        ReviewPinTargetInput::Component {
                            component: comp.refdes.clone(),
                        },
                    )
                }
            } else {
                ("Circuit".to_string(), ReviewPinTargetInput::Circuit)
            }
        } else if let Some(cid) = self.selected_component {
            if let Some(comp) = circuit.components.iter().find(|c| c.id == cid) {
                (
                    comp.refdes.clone(),
                    ReviewPinTargetInput::Component {
                        component: comp.refdes.clone(),
                    },
                )
            } else {
                ("Circuit".to_string(), ReviewPinTargetInput::Circuit)
            }
        } else if let Some(nid) = self.selected_net {
            if let Some(name) = circuit.net_name(nid) {
                (
                    format!("Net {name}"),
                    ReviewPinTargetInput::Net {
                        net: name.to_string(),
                    },
                )
            } else {
                ("Circuit".to_string(), ReviewPinTargetInput::Circuit)
            }
        } else {
            ("Circuit".to_string(), ReviewPinTargetInput::Circuit)
        };

        let mut content = v_flex().p_3().gap_3();

        // New Review Pin form
        content = content.child(
            v_flex()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.secondary)
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .child(format!("New Human Review Pin on {target_label}")),
                )
                .child(Input::new(&self.rpin_title_input).small())
                .child(Input::new(&self.rpin_body_input).small())
                .child(
                    h_flex().justify_end().child(
                        Button::new("add-rpin-btn")
                            .label("Add Review Pin")
                            .xsmall()
                            .primary()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let title = this.rpin_title_input.read(cx).value().trim().to_string();
                                let body = this.rpin_body_input.read(cx).value().trim().to_string();
                                if title.is_empty() {
                                    return;
                                }
                                let op = MutationOp::AddReviewPin {
                                    target: target_input.clone(),
                                    owner: ReviewOwner::Human,
                                    author: "human".to_string(),
                                    title: title.clone(),
                                    body: if body.is_empty() {
                                        "Created from Dual-Pane IDE".to_string()
                                    } else {
                                        body
                                    },
                                };
                                this.doc.update(cx, |d, cx| {
                                    let _ = d.apply_ui_batch(
                                        format!("Add review pin: {title}"),
                                        &[op],
                                        cx,
                                    );
                                });
                                this.rpin_title_input
                                    .update(cx, |s, cx| s.set_value("", window, cx));
                                this.rpin_body_input
                                    .update(cx, |s, cx| s.set_value("", window, cx));
                            })),
                    ),
                ),
        );

        // Existing Review Pins
        for rpin in &circuit.review_pins {
            let rid = rpin.id;
            let rline = self
                .yaml_index
                .review_pin_lines
                .get(&rid)
                .copied()
                .unwrap_or(0);
            let is_open = rpin.status == ReviewStatus::Open;
            let owner_badge = match rpin.owner {
                ReviewOwner::Human => "Human",
                ReviewOwner::Agent => "AGY",
            };
            let tlabel = target_display(circuit, &rpin.target);
            let orphaned = circuit.is_review_pin_orphaned(rpin);

            let mut card = v_flex()
                .id(SharedString::from(format!("rpin-card-{rid}")))
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(if is_open { theme.primary } else { theme.border })
                .gap_1()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.jump_to_line(rline, window, cx);
                }))
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(Badge::new().child(owner_badge))
                                .child(Badge::new().child(if is_open { "Open" } else { "Resolved" }))
                                .when(orphaned, |h| h.child(Badge::new().child("Orphaned"))),
                        )
                        .child(
                            Button::new(SharedString::from(format!("resolve-rpin-{rid}")))
                                .label(if is_open { "Resolve" } else { "Reopen" })
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    let op = MutationOp::ResolveReviewPin {
                                        id: rid.to_string(),
                                        resolved: is_open,
                                    };
                                    this.doc.update(cx, |d, cx| {
                                        let _ = d.apply_ui_batch(
                                            if is_open {
                                                "Resolve review pin"
                                            } else {
                                                "Reopen review pin"
                                            },
                                            &[op],
                                            cx,
                                        );
                                    });
                                })),
                        ),
                )
                .child(div().text_sm().font_semibold().child(rpin.title.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("Target: {tlabel} • L{}", rline + 1)),
                );

            for c in &rpin.comments {
                card = card.child(
                    div()
                        .text_xs()
                        .pt_1()
                        .child(format!("{}: {}", c.author, c.body)),
                );
            }

            content = content.child(card);
        }

        div()
            .id("rpins-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(content)
            .into_any_element()
    }
}
