use crate::ipc_server::CircuitDocument;
use crate::state::{Selection, WorkbenchState};
use circuit_core::{AssemblyBucket, Circuit, ErcSeverity, MutationOp, ReviewPinTarget, ReviewStatus};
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
use std::collections::HashSet;
use uuid::Uuid;

const COL_REFDES: usize = 0;
const COL_VALUE: usize = 1;
const COL_BUCKET: usize = 2;
const COL_BLOCKS: usize = 3;
const COL_FOOTPRINT: usize = 4;
const COL_LCSC: usize = 5;
const COL_UNITS: usize = 6;
const COL_STATUS: usize = 7;

gpui_kit::actions!(bom_table, [CancelInlineEdit]);

#[derive(Clone)]
struct BomRow {
    id: Uuid,
    refdes: String,
    value: String,
    bucket: AssemblyBucket,
    blocks: String,
    block_ids: Vec<Uuid>,
    footprint: String,
    lcsc: String,
    units_summary: String,
    erc_errors: usize,
    erc_warnings: usize,
    open_rpins: usize,
}

enum ActiveCellEdit {
    Value {
        component_id: Uuid,
        original: String,
        input: Entity<InputState>,
        _sub: Subscription,
    },
    Bucket {
        component_id: Uuid,
    },
}

struct BomTableDelegate {
    doc: Entity<CircuitDocument>,
    wb: Entity<WorkbenchState>,
    all_rows: Vec<BomRow>,
    visible_rows: Vec<BomRow>,
    search_query: String,
    bucket_filter: Option<AssemblyBucket>,
    block_filter: Option<Uuid>,
    sort_col: Option<(usize, ColumnSort)>,
    editing: Option<ActiveCellEdit>,
}

impl BomTableDelegate {
    fn new(doc: Entity<CircuitDocument>, wb: Entity<WorkbenchState>, cx: &App) -> Self {
        let mut delegate = Self {
            doc: doc.clone(),
            wb: wb.clone(),
            all_rows: Vec::new(),
            visible_rows: Vec::new(),
            search_query: String::new(),
            bucket_filter: None,
            block_filter: wb.read(cx).block_filter,
            sort_col: Some((COL_REFDES, ColumnSort::Ascending)),
            editing: None,
        };
        delegate.reload_from_doc(cx);
        delegate
    }

    fn reload_from_doc(&mut self, cx: &App) {
        let doc_ref = self.doc.read(cx);
        let circuit = &doc_ref.session.circuit;
        let erc = doc_ref.session.erc();
        self.all_rows = build_bom_rows(circuit, &erc);
        self.rebuild_visible();
    }

    fn rebuild_visible(&mut self) {
        let q = self.search_query.trim().to_ascii_lowercase();
        let mut rows: Vec<BomRow> = self
            .all_rows
            .iter()
            .filter(|row| {
                if let Some(bucket) = self.bucket_filter
                    && row.bucket != bucket
                {
                    return false;
                }
                if let Some(blk) = self.block_filter
                    && !row.block_ids.contains(&blk)
                {
                    return false;
                }
                if !q.is_empty() {
                    let hay = format!(
                        "{} {} {} {} {} {}",
                        row.refdes,
                        row.value,
                        row.bucket.label(),
                        row.blocks,
                        row.footprint,
                        row.lcsc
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

        if let Some((col, sort)) = self.sort_col {
            if sort != ColumnSort::Default {
                rows.sort_by(|a, b| {
                    let ord = match col {
                        COL_REFDES => natural_refdes_cmp(&a.refdes, &b.refdes),
                        COL_VALUE => a.value.to_ascii_lowercase().cmp(&b.value.to_ascii_lowercase()),
                        COL_BUCKET => a.bucket.label().cmp(b.bucket.label()),
                        COL_BLOCKS => a.blocks.cmp(&b.blocks),
                        COL_FOOTPRINT => a.footprint.cmp(&b.footprint),
                        COL_LCSC => a.lcsc.cmp(&b.lcsc),
                        _ => natural_refdes_cmp(&a.refdes, &b.refdes),
                    };
                    if sort == ColumnSort::Descending {
                        ord.reverse()
                    } else {
                        ord
                    }
                });
            }
        }

        // Preserve active inline edit only if its component UUID is still visible
        if let Some(edit) = &self.editing {
            let edit_id = match edit {
                ActiveCellEdit::Value { component_id, .. }
                | ActiveCellEdit::Bucket { component_id } => *component_id,
            };
            if !rows.iter().any(|r| r.id == edit_id) {
                self.editing = None;
            }
        }

        self.visible_rows = rows;
    }

    fn begin_cell_edit(
        table: &mut TableState<Self>,
        row_ix: usize,
        col_ix: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Some(row) = table.delegate().visible_rows.get(row_ix).cloned() else {
            return;
        };

        match col_ix {
            COL_VALUE => {
                let comp_id = row.id;
                let refdes = row.refdes.clone();
                let original = row.value.clone();
                let input =
                    cx.new(|cx| InputState::new(window, cx).default_value(original.clone()));
                let orig_for_sub = original.clone();
                let sub = cx.subscribe_in(
                    &input,
                    window,
                    move |table, input, event, window, cx| match event {
                        InputEvent::PressEnter { .. } => {
                            let new_val = input.read(cx).value().to_string();
                            Self::commit_value_edit(
                                table,
                                comp_id,
                                &refdes,
                                &orig_for_sub,
                                new_val,
                                true,
                                window,
                                cx,
                            );
                        }
                        InputEvent::Blur => {
                            let new_val = input.read(cx).value().to_string();
                            Self::commit_value_edit(
                                table,
                                comp_id,
                                &refdes,
                                &orig_for_sub,
                                new_val,
                                false,
                                window,
                                cx,
                            );
                        }
                        _ => {}
                    },
                );

                table.delegate_mut().editing = Some(ActiveCellEdit::Value {
                    component_id: comp_id,
                    original,
                    input: input.clone(),
                    _sub: sub,
                });
                input.update(cx, |inp, cx| {
                    inp.focus(window, cx);
                    inp.select_all(window, cx);
                });
                cx.notify();
            }
            COL_BUCKET => {
                table.delegate_mut().editing = Some(ActiveCellEdit::Bucket {
                    component_id: row.id,
                });
                cx.notify();
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_value_edit(
        table: &mut TableState<Self>,
        component_id: Uuid,
        refdes: &str,
        original: &str,
        new_value: String,
        refocus_table: bool,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        // Avoid double-commit if already cleared (e.g. Enter followed by Blur)
        let still_active = matches!(
            table.delegate().editing,
            Some(ActiveCellEdit::Value {
                component_id: id,
                ..
            }) if id == component_id
        );
        if !still_active {
            return;
        }
        table.delegate_mut().editing = None;

        let trimmed = new_value.trim().to_string();
        if !trimmed.is_empty() && trimmed != original {
            let doc = table.delegate().doc.clone();
            let wb = table.delegate().wb.clone();
            let summary = format!("Edit {refdes} value -> {trimmed}");
            let res = doc.update(cx, |d, cx| {
                d.apply_ops(
                    summary.clone(),
                    vec![MutationOp::UpdateComponent {
                        component: component_id.to_string(),
                        value: Some(trimmed),
                        assembly_bucket: None,
                        lcsc: None,
                        mpn: None,
                        notes: None,
                    }],
                    cx,
                )
            });
            if let Err(err) = res {
                wb.update(cx, |w, cx| w.set_status(format!("Edit error: {err}"), cx));
            }
        }

        if refocus_table {
            table.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn commit_bucket_edit(
        table: &mut TableState<Self>,
        component_id: Uuid,
        refdes: String,
        bucket: AssemblyBucket,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        table.delegate_mut().editing = None;
        let doc = table.delegate().doc.clone();
        let summary = format!("Set {refdes} bucket -> {}", bucket.label());
        let _ = doc.update(cx, |d, cx| {
            d.apply_ops(
                summary,
                vec![MutationOp::UpdateComponent {
                    component: component_id.to_string(),
                    value: None,
                    assembly_bucket: Some(bucket),
                    lcsc: None,
                    mpn: None,
                    notes: None,
                }],
                cx,
            )
        });
        table.focus_handle(cx).focus(window, cx);
        cx.notify();
    }
}

impl TableDelegate for BomTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        8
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
            COL_REFDES => Column::new("refdes", "RefDes")
                .width(px(82.))
                .sortable()
                .sort(sort_for(COL_REFDES)),
            COL_VALUE => Column::new("value", "Value (dbl-click)")
                .width(px(150.))
                .sortable()
                .sort(sort_for(COL_VALUE)),
            COL_BUCKET => Column::new("bucket", "Bucket (dbl-click)")
                .width(px(175.))
                .sortable()
                .sort(sort_for(COL_BUCKET)),
            COL_BLOCKS => Column::new("blocks", "Block(s)")
                .width(px(165.))
                .sortable()
                .sort(sort_for(COL_BLOCKS)),
            COL_FOOTPRINT => Column::new("footprint", "Footprint")
                .width(px(170.))
                .sortable()
                .sort(sort_for(COL_FOOTPRINT)),
            COL_LCSC => Column::new("lcsc", "LCSC")
                .width(px(95.))
                .sortable()
                .sort(sort_for(COL_LCSC)),
            COL_UNITS => Column::new("units", "Units").width(px(105.)),
            _ => Column::new("status", "ERC / Pins").width(px(120.)),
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
        let Some(row) = self.visible_rows.get(row_ix).cloned() else {
            return div().into_any_element();
        };

        match col_ix {
            COL_REFDES => div()
                .font_semibold()
                .text_xs()
                .child(row.refdes)
                .into_any_element(),
            COL_VALUE => {
                if let Some(ActiveCellEdit::Value {
                    component_id,
                    input,
                    ..
                }) = &self.editing
                    && *component_id == row.id
                {
                    return div()
                        .w_full()
                        .key_context("BomInlineEdit")
                        .on_action(cx.listener(|table, _: &CancelInlineEdit, window, cx| {
                            table.delegate_mut().editing = None;
                            table.focus_handle(cx).focus(window, cx);
                            cx.notify();
                        }))
                        .child(Input::new(input).xsmall())
                        .into_any_element();
                }
                div().text_xs().truncate().child(row.value).into_any_element()
            }
            COL_BUCKET => {
                if let Some(ActiveCellEdit::Bucket { component_id }) = &self.editing
                    && *component_id == row.id
                {
                    let comp_id = row.id;
                    let refdes = row.refdes.clone();
                    let cur = row.bucket;
                    let buckets = [
                        (AssemblyBucket::BasicSmd, "Basic"),
                        (AssemblyBucket::ExtendedSmd, "Ext"),
                        (AssemblyBucket::ManualTht, "THT"),
                        (AssemblyBucket::Dnp, "DNP"),
                    ];
                    return h_flex()
                        .gap_0p5()
                        .items_center()
                        .children(buckets.into_iter().map(|(b, short)| {
                            let is_cur = b == cur;
                            let rd = refdes.clone();
                            div()
                                .id((
                                    SharedString::from(format!("bkt-{comp_id}-{short}")),
                                    row_ix,
                                ))
                                .px_1()
                                .py_0p5()
                                .rounded_sm()
                                .text_xs()
                                .cursor_pointer()
                                .bg(if is_cur {
                                    theme.primary
                                } else {
                                    theme.secondary
                                })
                                .text_color(if is_cur {
                                    theme.primary_foreground
                                } else {
                                    theme.secondary_foreground
                                })
                                .child(short)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |table, _, window, cx| {
                                        cx.stop_propagation();
                                        Self::commit_bucket_edit(
                                            table,
                                            comp_id,
                                            rd.clone(),
                                            b,
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                        }))
                        .into_any_element();
                }
                div()
                    .text_xs()
                    .child(Badge::new().child(row.bucket.label()))
                    .into_any_element()
            }
            COL_BLOCKS => div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .truncate()
                .child(row.blocks)
                .into_any_element(),
            COL_FOOTPRINT => div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .truncate()
                .child(row.footprint)
                .into_any_element(),
            COL_LCSC => div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(row.lcsc)
                .into_any_element(),
            COL_UNITS => div()
                .text_xs()
                .child(row.units_summary)
                .into_any_element(),
            _ => h_flex()
                .gap_1()
                .items_center()
                .when(row.erc_errors > 0, |this| {
                    this.child(
                        div()
                            .px_1p5()
                            .rounded_sm()
                            .bg(theme.danger)
                            .text_color(theme.danger_foreground)
                            .text_xs()
                            .child(format!("{}E", row.erc_errors)),
                    )
                })
                .when(row.erc_warnings > 0, |this| {
                    this.child(
                        div()
                            .px_1p5()
                            .rounded_sm()
                            .bg(theme.warning)
                            .text_color(theme.warning_foreground)
                            .text_xs()
                            .child(format!("{}W", row.erc_warnings)),
                    )
                })
                .when(row.open_rpins > 0, |this| {
                    this.child(
                        div()
                            .px_1p5()
                            .rounded_sm()
                            .bg(theme.info)
                            .text_color(theme.info_foreground)
                            .text_xs()
                            .child(format!("{}P", row.open_rpins)),
                    )
                })
                .into_any_element(),
        }
    }
}

pub struct BomPanel {
    doc: Entity<CircuitDocument>,
    wb: Entity<WorkbenchState>,
    table: Entity<TableState<BomTableDelegate>>,
    search_input: Entity<InputState>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for BomPanel {}

impl BomPanel {
    pub fn new(
        doc: Entity<CircuitDocument>,
        wb: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let delegate = BomTableDelegate::new(doc.clone(), wb.clone(), cx);
        let table = cx.new(|cx| {
            TableState::new(delegate, window, cx)
                .cell_selectable(true)
                .row_selectable(true)
        });
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter BOM (refdes, value, footprint, LCSC)..."));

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

        let table_sub = cx.subscribe_in(&table, window, |this, table, event, window, cx| {
            match event {
                TableEvent::SelectRow(row_ix) | TableEvent::SelectCell(row_ix, _) => {
                    if let Some(row) = table.read(cx).delegate().visible_rows.get(*row_ix) {
                        let comp_id = row.id;
                        this.wb.update(cx, |wb, cx| {
                            wb.select(Selection::Component(comp_id), cx);
                        });
                    }
                }
                TableEvent::DoubleClickedCell(row_ix, col_ix) => {
                    let row = *row_ix;
                    let col = *col_ix;
                    table.update(cx, |t, cx| {
                        BomTableDelegate::begin_cell_edit(t, row, col, window, cx);
                    });
                }
                TableEvent::DoubleClickedRow(row_ix) => {
                    let row = *row_ix;
                    table.update(cx, |t, cx| {
                        BomTableDelegate::begin_cell_edit(t, row, COL_VALUE, window, cx);
                    });
                }
                _ => {}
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
            let new_block_filter = wb.read(cx).block_filter;
            this.table.update(cx, |t, cx| {
                if t.delegate().block_filter != new_block_filter {
                    t.delegate_mut().block_filter = new_block_filter;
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

    fn set_bucket_filter(&mut self, bucket: Option<AssemblyBucket>, cx: &mut Context<Self>) {
        self.table.update(cx, |t, cx| {
            t.delegate_mut().bucket_filter = bucket;
            t.delegate_mut().rebuild_visible();
            cx.notify();
        });
    }
}

impl Focusable for BomPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for BomPanel {
    fn panel_name(&self) -> &'static str {
        "BomPanel"
    }

    fn closable(&self, _cx: &App) -> bool {
        false
    }
}

impl Panel for BomPanel {
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        "BOM / Components"
    }
}

impl Render for BomPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let active_bucket = self.table.read(cx).delegate().bucket_filter;
        let visible_count = self.table.read(cx).delegate().visible_rows.len();
        let total_count = self.table.read(cx).delegate().all_rows.len();
        let active_block_name = self.wb.read(cx).block_filter.and_then(|id| {
            self.doc
                .read(cx)
                .session
                .circuit
                .block_name(id)
                .map(str::to_string)
        });

        let bucket_opts: [(Option<AssemblyBucket>, &str); 5] = [
            (None, "All"),
            (Some(AssemblyBucket::BasicSmd), "Basic SMD"),
            (Some(AssemblyBucket::ExtendedSmd), "Extended SMD"),
            (Some(AssemblyBucket::ManualTht), "Manual THT"),
            (Some(AssemblyBucket::Dnp), "DNP"),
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
                    .children(bucket_opts.into_iter().map(|(b, label)| {
                        let is_active = active_bucket == b;
                        let btn = Button::new(SharedString::from(format!("bkt-filter-{label}")))
                            .label(label)
                            .xsmall()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_bucket_filter(b, cx);
                            }));
                        if is_active { btn.primary() } else { btn.ghost() }
                    }))
                    .when_some(active_block_name, |this, blk_name| {
                        this.child(
                            Button::new("clear-blk-chip")
                                .label(format!("Block: {blk_name} ×"))
                                .xsmall()
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.wb.update(cx, |w, cx| w.set_block_filter(None, cx));
                                })),
                        )
                    })
                    .child(
                        div()
                            .ml_auto()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{visible_count}/{total_count} parts • Double-click Value or Bucket to edit inline"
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

fn build_bom_rows(circuit: &Circuit, erc: &[circuit_core::ErcDiagnostic]) -> Vec<BomRow> {
    circuit
        .components
        .iter()
        .map(|comp| {
            let mut blk_ids = Vec::new();
            let mut blk_names = Vec::new();
            let mut seen = HashSet::new();
            for u in &comp.units {
                if let Some(bid) = u.block_id
                    && seen.insert(bid)
                {
                    blk_ids.push(bid);
                    if let Some(name) = circuit.block_name(bid) {
                        blk_names.push(name.to_string());
                    }
                }
            }
            let unit_ids: HashSet<Uuid> = comp.units.iter().map(|u| u.id).collect();
            let mut erc_errors = 0;
            let mut erc_warnings = 0;
            for d in erc.iter().filter(|d| !d.waived) {
                let matches = d
                    .target_id
                    .is_some_and(|tid| tid == comp.id || unit_ids.contains(&tid));
                if matches {
                    match d.severity {
                        ErcSeverity::Error => erc_errors += 1,
                        ErcSeverity::Warning => erc_warnings += 1,
                        ErcSeverity::Info => {}
                    }
                }
            }
            let open_rpins = circuit
                .review_pins
                .iter()
                .filter(|rp| rp.status == ReviewStatus::Open)
                .filter(|rp| match &rp.target {
                    ReviewPinTarget::Component { component_id }
                    | ReviewPinTarget::Unit { component_id, .. }
                    | ReviewPinTarget::Pin { component_id, .. } => *component_id == comp.id,
                    _ => false,
                })
                .count();

            let units_summary = if comp.units.len() > 1 {
                let first = comp.units.first().map(|u| u.suffix.as_str()).unwrap_or("");
                let last = comp.units.last().map(|u| u.suffix.as_str()).unwrap_or("");
                format!("{} ({}{first}..{last})", comp.units.len(), comp.refdes)
            } else {
                "1".to_string()
            };

            BomRow {
                id: comp.id,
                refdes: comp.refdes.clone(),
                value: comp.value.clone(),
                bucket: comp.assembly_bucket,
                blocks: if blk_names.is_empty() {
                    "—".to_string()
                } else {
                    blk_names.join(", ")
                },
                block_ids: blk_ids,
                footprint: comp.footprint.clone(),
                lcsc: comp.lcsc.clone().unwrap_or_else(|| "—".to_string()),
                units_summary,
                erc_errors,
                erc_warnings,
                open_rpins,
            }
        })
        .collect()
}

fn natural_refdes_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    fn split(s: &str) -> (&str, u64) {
        let idx = s.find(|c: char| c.is_ascii_digit()).unwrap_or(s.len());
        let (prefix, rest) = s.split_at(idx);
        (prefix, rest.parse::<u64>().unwrap_or(0))
    }
    split(a).cmp(&split(b))
}
