use crate::ipc_server::CircuitDocument;
use crate::state::{Selection, WorkbenchState, unit_display_label};
use circuit_core::{Circuit, PinState};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::table::{
    Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState,
};
use gpui_kit::component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnPreset {
    All,
    SignalPath,
    PowerRails,
    Floating,
}

#[derive(Clone)]
struct PinRow {
    component_id: Uuid,
    unit_id: Uuid,
    unit_label: String,
    pin_number: String,
    pin_name: String,
    electrical_type: String,
    net_id: Option<Uuid>,
    net_label: String,
    is_power_rail: bool,
    is_floating: bool,
    is_no_connect: bool,
    peers: String,
    block_name: String,
}

struct ConnectivityDelegate {
    doc: Entity<CircuitDocument>,
    all_rows: Vec<PinRow>,
    visible_rows: Vec<PinRow>,
    search_query: String,
    preset: ConnPreset,
    net_filter: Option<Uuid>,
    sort_col: Option<(usize, ColumnSort)>,
}

impl ConnectivityDelegate {
    fn new(doc: Entity<CircuitDocument>, wb: &Entity<WorkbenchState>, cx: &App) -> Self {
        let mut d = Self {
            doc,
            all_rows: Vec::new(),
            visible_rows: Vec::new(),
            search_query: String::new(),
            preset: ConnPreset::All,
            net_filter: wb.read(cx).net_filter,
            sort_col: None,
        };
        d.reload_from_doc(cx);
        d
    }

    fn reload_from_doc(&mut self, cx: &App) {
        let circuit = &self.doc.read(cx).session.circuit;
        self.all_rows = build_pin_rows(circuit);
        self.rebuild_visible();
    }

    fn rebuild_visible(&mut self) {
        let q = self.search_query.trim().to_ascii_lowercase();
        let mut rows: Vec<PinRow> = self
            .all_rows
            .iter()
            .filter(|r| {
                if let Some(nf) = self.net_filter
                    && r.net_id != Some(nf)
                {
                    return false;
                }
                match self.preset {
                    ConnPreset::All => {}
                    ConnPreset::SignalPath => {
                        let is_u1_sig = matches!(
                            r.unit_label.as_str(),
                            "U1A" | "U1B" | "U1C" | "U1D"
                        );
                        if !is_u1_sig {
                            return false;
                        }
                    }
                    ConnPreset::PowerRails => {
                        if !r.is_power_rail && r.unit_label != "U1E" {
                            return false;
                        }
                    }
                    ConnPreset::Floating => {
                        if !r.is_floating {
                            return false;
                        }
                    }
                }
                if !q.is_empty() {
                    let hay = format!(
                        "{} {} {} {} {} {} {}",
                        r.unit_label,
                        r.pin_number,
                        r.pin_name,
                        r.electrical_type,
                        r.net_label,
                        r.peers,
                        r.block_name
                    )
                    .to_ascii_lowercase();
                    if !hay.contains(&q) {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();

        if let Some((col, sort)) = self.sort_col
            && sort != ColumnSort::Default
        {
            rows.sort_by(|a, b| {
                let ord = match col {
                    0 => a.unit_label.cmp(&b.unit_label),
                    1 => a.pin_number.cmp(&b.pin_number),
                    2 => a.pin_name.cmp(&b.pin_name),
                    3 => a.electrical_type.cmp(&b.electrical_type),
                    4 => a.net_label.cmp(&b.net_label),
                    6 => a.block_name.cmp(&b.block_name),
                    _ => a.unit_label.cmp(&b.unit_label),
                };
                if sort == ColumnSort::Descending {
                    ord.reverse()
                } else {
                    ord
                }
            });
        }

        self.visible_rows = rows;
    }
}

impl TableDelegate for ConnectivityDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        7
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.visible_rows.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        let sort_for = |ix: usize| -> ColumnSort {
            match self.sort_col {
                Some((c, s)) if c == ix => s,
                _ => ColumnSort::Default,
            }
        };
        match col_ix {
            0 => Column::new("unit", "Unit")
                .width(px(80.))
                .sortable()
                .sort(sort_for(0)),
            1 => Column::new("pin", "Pin")
                .width(px(55.))
                .sortable()
                .sort(sort_for(1)),
            2 => Column::new("name", "Pin Name")
                .width(px(85.))
                .sortable()
                .sort(sort_for(2)),
            3 => Column::new("type", "Electrical")
                .width(px(90.))
                .sortable()
                .sort(sort_for(3)),
            4 => Column::new("net", "Net / State")
                .width(px(140.))
                .sortable()
                .sort(sort_for(4)),
            5 => Column::new("peers", "Connected Peers on Net").width(px(300.)),
            _ => Column::new("block", "Block")
                .width(px(155.))
                .sortable()
                .sort(sort_for(6)),
        }
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.sort_col = Some((col_ix, sort));
        self.rebuild_visible();
        cx.notify();
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let Some(row) = self.visible_rows.get(row_ix) else {
            return div().into_any_element();
        };

        match col_ix {
            0 => div()
                .text_xs()
                .font_semibold()
                .child(row.unit_label.clone())
                .into_any_element(),
            1 => div().text_xs().child(row.pin_number.clone()).into_any_element(),
            2 => div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(row.pin_name.clone())
                .into_any_element(),
            3 => div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(row.electrical_type.clone())
                .into_any_element(),
            4 => {
                if row.is_floating {
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(theme.danger)
                        .text_color(theme.danger_foreground)
                        .text_xs()
                        .child("FLOATING")
                        .into_any_element()
                } else if row.is_no_connect {
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("No-Connect")
                        .into_any_element()
                } else if row.is_power_rail {
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(theme.warning)
                        .text_color(theme.warning_foreground)
                        .text_xs()
                        .font_semibold()
                        .child(row.net_label.clone())
                        .into_any_element()
                } else {
                    Badge::new()
                        .child(row.net_label.clone())
                        .into_any_element()
                }
            }
            5 => div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .truncate()
                .child(row.peers.clone())
                .into_any_element(),
            _ => div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .truncate()
                .child(row.block_name.clone())
                .into_any_element(),
        }
    }
}

pub struct ConnectivityPanel {
    doc: Entity<CircuitDocument>,
    wb: Entity<WorkbenchState>,
    table: Entity<TableState<ConnectivityDelegate>>,
    search_input: Entity<InputState>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for ConnectivityPanel {}

impl ConnectivityPanel {
    pub fn new(
        doc: Entity<CircuitDocument>,
        wb: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let delegate = ConnectivityDelegate::new(doc.clone(), &wb, cx);
        let table = cx.new(|cx| TableState::new(delegate, window, cx).row_selectable(true));
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter pins, nets, units (e.g. U1A, PRE, +12V)...")
        });

        let search_sub = cx.subscribe_in(&search_input, window, |this, input, event, _w, cx| {
            if matches!(event, InputEvent::Change) {
                let q = input.read(cx).value().to_string();
                this.table.update(cx, |t, cx| {
                    t.delegate_mut().search_query = q;
                    t.delegate_mut().rebuild_visible();
                    cx.notify();
                });
            }
        });

        let table_sub = cx.subscribe_in(&table, window, |this, table, event, _w, cx| {
            if let TableEvent::SelectRow(row_ix) | TableEvent::SelectCell(row_ix, _) = event
                && let Some(row) = table.read(cx).delegate().visible_rows.get(*row_ix).cloned()
            {
                this.wb.update(cx, |wb, cx| {
                    wb.select(
                        Selection::Pin {
                            component_id: row.component_id,
                            unit_id: row.unit_id,
                            pin_number: row.pin_number,
                        },
                        cx,
                    );
                });
            }
        });

        let doc_sub = cx.observe(&doc, |this, _doc, cx| {
            this.table.update(cx, |t, cx| {
                t.delegate_mut().reload_from_doc(cx);
                cx.notify();
            });
            cx.notify();
        });

        let wb_sub = cx.observe(&wb, |this, wb, cx| {
            let new_nf = wb.read(cx).net_filter;
            this.table.update(cx, |t, cx| {
                if t.delegate().net_filter != new_nf {
                    t.delegate_mut().net_filter = new_nf;
                    t.delegate_mut().rebuild_visible();
                    cx.notify();
                }
            });
            cx.notify();
        });

        Self {
            doc,
            wb,
            table,
            search_input,
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![search_sub, table_sub, doc_sub, wb_sub],
        }
    }

    fn set_preset(&mut self, preset: ConnPreset, cx: &mut Context<Self>) {
        self.table.update(cx, |t, cx| {
            t.delegate_mut().preset = preset;
            t.delegate_mut().rebuild_visible();
            cx.notify();
        });
    }
}

impl Focusable for ConnectivityPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for ConnectivityPanel {
    fn panel_name(&self) -> &'static str {
        "ConnectivityPanel"
    }

    fn closable(&self, _cx: &App) -> bool {
        false
    }
}

impl Panel for ConnectivityPanel {
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        "Net / Pin Connectivity"
    }
}

impl Render for ConnectivityPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let active_preset = self.table.read(cx).delegate().preset;
        let visible_count = self.table.read(cx).delegate().visible_rows.len();
        let total_count = self.table.read(cx).delegate().all_rows.len();
        let active_net_name = self.wb.read(cx).net_filter.and_then(|id| {
            self.doc
                .read(cx)
                .session
                .circuit
                .net_name(id)
                .map(str::to_string)
        });

        let presets = [
            (ConnPreset::All, "All Pins"),
            (ConnPreset::SignalPath, "U1A–U1D Signal"),
            (ConnPreset::PowerRails, "U1E & Power Rails"),
            (ConnPreset::Floating, "Floating"),
        ];

        v_flex()
            .size_full()
            .bg(theme.background)
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .items_center()
                    .flex_wrap()
                    .child(div().w(px(240.)).child(Input::new(&self.search_input).xsmall()))
                    .children(presets.into_iter().map(|(p, label)| {
                        let btn = Button::new(SharedString::from(format!("conn-preset-{label}")))
                            .label(label)
                            .xsmall()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_preset(p, cx);
                            }));
                        if active_preset == p {
                            btn.primary()
                        } else {
                            btn.ghost()
                        }
                    }))
                    .when_some(active_net_name, |this, net_name| {
                        this.child(
                            Button::new("clear-net-chip")
                                .label(format!("Net: {net_name} ×"))
                                .xsmall()
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.wb.update(cx, |w, cx| w.set_net_filter(None, cx));
                                })),
                        )
                    })
                    .child(
                        div()
                            .ml_auto()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{visible_count}/{total_count} pins • Click a pin to rewire in Inspector"
                            )),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .child(DataTable::new(&self.table).stripe(true).bordered(false)),
            )
    }
}

fn build_pin_rows(circuit: &Circuit) -> Vec<PinRow> {
    let mut net_members: HashMap<Uuid, Vec<String>> = HashMap::new();
    for comp in &circuit.components {
        for unit in &comp.units {
            let ulabel = unit_display_label(comp, unit);
            for pin in &unit.pins {
                if let PinState::Connected { net_id } = pin.state {
                    net_members
                        .entry(net_id)
                        .or_default()
                        .push(format!("{ulabel}.{}", pin.number));
                }
            }
        }
    }

    let net_map: HashMap<Uuid, (&str, bool)> = circuit
        .nets
        .iter()
        .map(|n| (n.id, (n.name.as_str(), n.is_power_rail)))
        .collect();

    let mut rows = Vec::new();
    for comp in &circuit.components {
        for unit in &comp.units {
            let ulabel = unit_display_label(comp, unit);
            let bname = unit
                .block_id
                .and_then(|id| circuit.block_name(id))
                .unwrap_or("—")
                .to_string();
            for pin in &unit.pins {
                let self_tag = format!("{ulabel}.{}", pin.number);
                let (net_id, net_label, is_power_rail, is_floating, is_no_connect, peers) =
                    match pin.state {
                        PinState::Floating => {
                            (None, "FLOATING".to_string(), false, true, false, "—".to_string())
                        }
                        PinState::NoConnect => (
                            None,
                            "No-Connect".to_string(),
                            false,
                            false,
                            true,
                            "—".to_string(),
                        ),
                        PinState::Connected { net_id } => {
                            let (nname, is_pwr) =
                                net_map.get(&net_id).copied().unwrap_or(("<unknown>", false));
                            let peer_list = net_members
                                .get(&net_id)
                                .map(|v| {
                                    v.iter()
                                        .filter(|m| m.as_str() != self_tag)
                                        .cloned()
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                })
                                .unwrap_or_default();
                            (
                                Some(net_id),
                                nname.to_string(),
                                is_pwr,
                                false,
                                false,
                                if peer_list.is_empty() {
                                    "(no peers)".to_string()
                                } else {
                                    peer_list
                                },
                            )
                        }
                    };

                rows.push(PinRow {
                    component_id: comp.id,
                    unit_id: unit.id,
                    unit_label: ulabel.clone(),
                    pin_number: pin.number.clone(),
                    pin_name: if pin.name.is_empty() {
                        "~".to_string()
                    } else {
                        pin.name.clone()
                    },
                    electrical_type: format!("{:?}", pin.electrical_type),
                    net_id,
                    net_label,
                    is_power_rail,
                    is_floating,
                    is_no_connect,
                    peers,
                    block_name: bname.clone(),
                });
            }
        }
    }
    rows
}
