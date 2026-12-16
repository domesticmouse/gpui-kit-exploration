use crate::ipc_server::CircuitDocument;
use crate::state::{FocusTargetPanel, Selection, WorkbenchState, unit_display_label};
use circuit_core::Circuit;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::tree::{TreeItem, TreeState, tree};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

pub struct OutlinePanel {
    wb: Entity<WorkbenchState>,
    tree_state: Entity<TreeState>,
    last_selected_id: Option<SharedString>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for OutlinePanel {}

impl OutlinePanel {
    pub fn new(
        doc: Entity<CircuitDocument>,
        wb: Entity<WorkbenchState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let items = build_tree_items(&doc.read(cx).session.circuit);
        let tree_state = cx.new(|cx| TreeState::new(cx).items(items));

        let doc_sub = cx.observe(&doc, |this, doc, cx| {
            let items = build_tree_items(&doc.read(cx).session.circuit);
            this.tree_state.update(cx, |state, cx| {
                state.set_items(items, cx);
            });
            cx.notify();
        });

        let tree_sub = cx.observe(&tree_state, |this, state, cx| {
            let sel_id = state.read(cx).selected_item().map(|item| item.id.clone());
            if sel_id == this.last_selected_id {
                return;
            }
            this.last_selected_id = sel_id.clone();
            if let Some(id) = sel_id {
                this.handle_tree_selection(id.as_ref(), cx);
            }
        });

        let wb_sub = cx.observe(&wb, |_this, _wb, cx| {
            cx.notify();
        });

        Self {
            wb,
            tree_state,
            last_selected_id: None,
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![doc_sub, tree_sub, wb_sub],
        }
    }

    fn handle_tree_selection(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(raw) = id.strip_prefix("block:")
            && let Ok(block_id) = Uuid::parse_str(raw)
        {
            self.wb.update(cx, |wb, cx| {
                wb.block_filter = Some(block_id);
                wb.select_and_focus(Selection::Block(block_id), FocusTargetPanel::Canvas, cx);
            });
            return;
        }
        if let Some(raw) = id.strip_prefix("unit:") {
            let mut parts = raw.split(':');
            if let (Some(c_str), Some(u_str)) = (parts.next(), parts.next())
                && let (Ok(component_id), Ok(unit_id)) =
                    (Uuid::parse_str(c_str), Uuid::parse_str(u_str))
            {
                self.wb.update(cx, |wb, cx| {
                    wb.select_and_focus(
                        Selection::Unit {
                            component_id,
                            unit_id,
                        },
                        FocusTargetPanel::Canvas,
                        cx,
                    );
                });
                return;
            }
        }
        if let Some(raw) = id.strip_prefix("net:")
            && let Ok(net_id) = Uuid::parse_str(raw)
        {
            self.wb.update(cx, |wb, cx| {
                wb.net_filter = Some(net_id);
                wb.select_and_focus(Selection::Net(net_id), FocusTargetPanel::Canvas, cx);
            });
            return;
        }
        if id == "section:blocks" {
            self.wb.update(cx, |wb, cx| {
                wb.set_block_filter(None, cx);
            });
        } else if id == "section:power" || id == "section:signals" {
            self.wb.update(cx, |wb, cx| {
                wb.set_net_filter(None, cx);
            });
        }
    }
}

fn build_tree_items(circuit: &Circuit) -> Vec<TreeItem> {
    let mut block_items = Vec::new();
    for block in &circuit.blocks {
        let mut unit_children = Vec::new();
        for comp in &circuit.components {
            for unit in &comp.units {
                if unit.block_id == Some(block.id) {
                    let label = format!("{}  ({})", unit_display_label(comp, unit), comp.value);
                    unit_children.push(TreeItem::new(
                        format!("unit:{}:{}", comp.id, unit.id),
                        label,
                    ));
                }
            }
        }
        let block_label = format!("{} ({})", block.name, unit_children.len());
        block_items.push(
            TreeItem::new(format!("block:{}", block.id), block_label)
                .expanded(true)
                .children(unit_children),
        );
    }

    // Also include any unassigned units
    let mut unassigned = Vec::new();
    for comp in &circuit.components {
        for unit in &comp.units {
            if unit.block_id.is_none() {
                unassigned.push(TreeItem::new(
                    format!("unit:{}:{}", comp.id, unit.id),
                    format!("{}  ({})", unit_display_label(comp, unit), comp.value),
                ));
            }
        }
    }
    if !unassigned.is_empty() {
        block_items.push(
            TreeItem::new(
                "section:unassigned",
                format!("Unassigned ({})", unassigned.len()),
            )
            .expanded(true)
            .children(unassigned),
        );
    }

    let mut power_items = Vec::new();
    let mut signal_items = Vec::new();
    for net in &circuit.nets {
        let pin_count = circuit
            .components
            .iter()
            .flat_map(|c| c.units.iter())
            .flat_map(|u| u.pins.iter())
            .filter(|p| matches!(p.state, circuit_core::PinState::Connected { net_id } if net_id == net.id))
            .count();
        let item = TreeItem::new(
            format!("net:{}", net.id),
            format!("{} ({} pins)", net.name, pin_count),
        );
        if net.is_power_rail {
            power_items.push(item);
        } else {
            signal_items.push(item);
        }
    }

    vec![
        TreeItem::new(
            "section:blocks",
            format!("Blocks ({})", circuit.blocks.len()),
        )
        .expanded(true)
        .children(block_items),
        TreeItem::new(
            "section:power",
            format!("Power Rails ({})", power_items.len()),
        )
        .expanded(true)
        .children(power_items),
        TreeItem::new(
            "section:signals",
            format!("Signal Nets ({})", signal_items.len()),
        )
        .expanded(false)
        .children(signal_items),
    ]
}

impl Focusable for OutlinePanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for OutlinePanel {
    fn panel_name(&self) -> &'static str {
        "OutlinePanel"
    }

    fn closable(&self, _cx: &App) -> bool {
        false
    }
}

impl Panel for OutlinePanel {
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        "Outline"
    }
}

impl Render for OutlinePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let active_block = self.wb.read(cx).block_filter;

        v_flex()
            .size_full()
            .bg(theme.background)
            .child(
                h_flex()
                    .px_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(theme.border)
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("BLOCKS, UNITS & NETS"),
                    )
                    .when(active_block.is_some(), |this| {
                        this.child(
                            div()
                                .id("clear-block-filter")
                                .text_xs()
                                .text_color(theme.primary)
                                .cursor_pointer()
                                .child("Clear filter")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.wb.update(cx, |wb, cx| wb.set_block_filter(None, cx));
                                })),
                        )
                    }),
            )
            .child(
                div().flex_1().overflow_hidden().child(tree(
                    &self.tree_state,
                    |ix, entry, selected, _window, cx| {
                        let theme = cx.theme();
                        let item = entry.item();
                        let id = item.id.as_ref();
                        let icon = if entry.is_folder() {
                            if entry.is_expanded() {
                                IconName::FolderOpen
                            } else {
                                IconName::Folder
                            }
                        } else if id.starts_with("net:") {
                            IconName::GitBranch
                        } else {
                            IconName::Cpu
                        };
                        let indent = px((entry.depth() as f32) * 14.0 + 8.0);
                        ListItem::new(ix)
                            .pl(indent)
                            .pr_2()
                            .py_1()
                            .selected(selected)
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .items_center()
                                    .child(
                                        Icon::new(icon)
                                            .size_3p5()
                                            .text_color(if selected {
                                                theme.accent_foreground
                                            } else {
                                                theme.muted_foreground
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .truncate()
                                            .child(item.label.clone()),
                                    ),
                            )
                    },
                )),
            )
    }
}
