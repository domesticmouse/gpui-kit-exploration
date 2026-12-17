use crate::scene::{Camera, SceneCache};
use circuit_core::{ErcSeverity, ReviewOwner, ReviewStatus};
use gpui_kit::*;
use uuid::Uuid;

pub struct MinimapTransform {
    pub origin_x: f32,
    pub origin_y: f32,
    pub scale: f32,
    pub world_x0: f32,
    pub world_y0: f32,
}

impl MinimapTransform {
    pub fn compute(bounds: Bounds<Pixels>, world_bounds: (f32, f32, f32, f32)) -> Self {
        let pad = 10.0;
        let bw: f32 = bounds.size.width.into();
        let bh: f32 = bounds.size.height.into();
        let bx: f32 = bounds.origin.x.into();
        let by: f32 = bounds.origin.y.into();

        let usable_w = (bw - pad * 2.0).max(10.0);
        let usable_h = (bh - pad * 2.0).max(10.0);
        let (wx0, wy0, wx1, wy1) = world_bounds;
        let ww = (wx1 - wx0).max(100.0);
        let wh = (wy1 - wy0).max(100.0);

        let scale = (usable_w / ww).min(usable_h / wh);
        let draw_w = ww * scale;
        let draw_h = wh * scale;
        let origin_x = bx + (bw - draw_w) * 0.5;
        let origin_y = by + (bh - draw_h) * 0.5;

        Self {
            origin_x,
            origin_y,
            scale,
            world_x0: wx0,
            world_y0: wy0,
        }
    }

    pub fn world_to_mini(&self, wx: f32, wy: f32) -> Point<Pixels> {
        point(
            px(self.origin_x + (wx - self.world_x0) * self.scale),
            px(self.origin_y + (wy - self.world_y0) * self.scale),
        )
    }

    pub fn mini_to_world(&self, pos: Point<Pixels>) -> (f32, f32) {
        let sx: f32 = pos.x.into();
        let sy: f32 = pos.y.into();
        (
            self.world_x0 + (sx - self.origin_x) / self.scale.max(0.0001),
            self.world_y0 + (sy - self.origin_y) / self.scale.max(0.0001),
        )
    }
}

pub struct MinimapPaintState<'a> {
    pub scene: &'a SceneCache,
    pub camera: Camera,
    pub main_viewport_bounds: Bounds<Pixels>,
    pub is_dark: bool,
    pub selected_unit: Option<Uuid>,
    pub highlighted_net: Option<Uuid>,
}

pub fn paint_minimap(
    bounds: Bounds<Pixels>,
    st: &MinimapPaintState<'_>,
    window: &mut Window,
) {
    let tf = MinimapTransform::compute(bounds, st.scene.world_bounds);
    let dark = st.is_dark;
    let active_net = st.highlighted_net;
    let dimming = active_net.is_some();

    // 1. Tactical radar background
    let bg: Hsla = if dark {
        rgba(0x070B12F0).into()
    } else {
        rgba(0xF1F5F9F2).into()
    };
    window.paint_quad(fill(bounds, bg));

    // 2. Blocks
    for blk in &st.scene.blocks {
        let p0 = tf.world_to_mini(blk.x0, blk.y0);
        let p1 = tf.world_to_mini(blk.x1, blk.y1);
        let col: Hsla = if dark {
            rgb(0x38BDF8).into()
        } else {
            rgb(0x0284C7).into()
        };
        window.paint_quad(PaintQuad {
            bounds: Bounds::new(p0, size((p1.x - p0.x).max(px(2.0)), (p1.y - p0.y).max(px(2.0)))),
            corner_radii: Corners::all(px(2.0)),
            background: col.alpha(if dimming { 0.03 } else { 0.08 }).into(),
            border_widths: Edges::all(px(1.0)),
            border_color: col.alpha(if dimming { 0.12 } else { 0.28 }),
            border_style: BorderStyle::Solid,
        });
    }

    // 3. Routed wires (dimmed first, then illuminated net on top)
    for pass_highlight in [false, true] {
        for rn in &st.scene.routed_nets {
            let is_hl = active_net == Some(rn.net_id);
            if is_hl != pass_highlight {
                continue;
            }
            let col: Hsla = if is_hl {
                if dark { rgb(0x22D3EE).into() } else { rgb(0x0284C7).into() }
            } else if dimming {
                if dark { rgba(0x34D39920).into() } else { rgba(0x0596691A).into() }
            } else if dark {
                rgba(0x34D39970).into()
            } else {
                rgba(0x05966970).into()
            };
            let thick = if is_hl { 2.2 } else { 1.0 };

            for &((x0, y0), (x1, y1)) in &rn.segments {
                let p0 = tf.world_to_mini(x0, y0);
                let p1 = tf.world_to_mini(x1, y1);
                let rx0 = p0.x.min(p1.x) - px(thick * 0.5);
                let ry0 = p0.y.min(p1.y) - px(thick * 0.5);
                let rw = (p1.x - p0.x).abs() + px(thick);
                let rh = (p1.y - p0.y).abs() + px(thick);
                window.paint_quad(fill(Bounds::new(point(rx0, ry0), size(rw, rh)), col));
            }
        }
    }

    // 4. Units (dimmed first, then illuminated/selected units brightly on top)
    for pass_lit in [false, true] {
        for u in &st.scene.units {
            let is_selected = st.selected_unit == Some(u.unit_id);
            let on_net = active_net.is_some_and(|nid| u.connected_net_ids.contains(&nid));
            let lit = is_selected || on_net;
            if lit != pass_lit {
                continue;
            }
            let p0 = tf.world_to_mini(u.bbox.0, u.bbox.1);
            let p1 = tf.world_to_mini(u.bbox.2, u.bbox.3);
            let w = (p1.x - p0.x).max(px(4.0));
            let h = (p1.y - p0.y).max(px(3.5));

            if on_net {
                // High-visibility radar ping halo for illuminated components (works great for GND / +12V fan-out!)
                let cx = (p0.x + p1.x) * 0.5;
                let cy = (p0.y + p1.y) * 0.5;
                let ping_col: Hsla = if dark { rgb(0x22D3EE).into() } else { rgb(0x0284C7).into() };
                window.paint_quad(PaintQuad {
                    bounds: Bounds::new(point(cx - px(5.5), cy - px(5.5)), size(px(11.0), px(11.0))),
                    corner_radii: Corners::all(px(5.5)),
                    background: ping_col.alpha(0.32).into(),
                    border_widths: Edges::all(px(1.2)),
                    border_color: ping_col,
                    border_style: BorderStyle::Solid,
                });
            }

            let fill_col: Hsla = if is_selected {
                rgb(0xFBBF24).into()
            } else if on_net {
                if dark { rgb(0x67E8F9).into() } else { rgb(0x0284C7).into() }
            } else if dimming {
                if dark { rgba(0x94A3B830).into() } else { rgba(0x47556926).into() }
            } else if dark {
                rgb(0xCBD5E1).into()
            } else {
                rgb(0x334155).into()
            };

            window.paint_quad(PaintQuad {
                bounds: Bounds::new(p0, size(w, h)),
                corner_radii: Corners::all(px(1.5)),
                background: fill_col.into(),
                border_widths: Edges::default(),
                border_color: transparent_black(),
                border_style: BorderStyle::Solid,
            });
        }
    }

    // 5. ERC beacons
    for m in &st.scene.erc_markers {
        if m.waived {
            continue;
        }
        let pt = tf.world_to_mini(m.wx, m.wy);
        let col: Hsla = match m.severity {
            ErcSeverity::Error => rgb(0xEF4444).into(),
            ErcSeverity::Warning => rgb(0xF59E0B).into(),
            ErcSeverity::Info => rgb(0x38BDF8).into(),
        };
        window.paint_quad(PaintQuad {
            bounds: Bounds::new(point(pt.x - px(3.0), pt.y - px(3.0)), size(px(6.0), px(6.0))),
            corner_radii: Corners::all(px(3.0)),
            background: col.into(),
            border_widths: Edges::default(),
            border_color: transparent_black(),
            border_style: BorderStyle::Solid,
        });
    }

    // 6. Open Review Pin beacons
    for m in &st.scene.review_markers {
        if m.status != ReviewStatus::Open {
            continue;
        }
        let pt = tf.world_to_mini(m.wx, m.wy);
        let col: Hsla = match m.owner {
            ReviewOwner::Agent => rgb(0xA855F7).into(),
            ReviewOwner::Human => rgb(0x38BDF8).into(),
        };
        window.paint_quad(PaintQuad {
            bounds: Bounds::new(point(pt.x - px(2.5), pt.y - px(2.5)), size(px(5.0), px(5.0))),
            corner_radii: Corners::all(px(1.5)),
            background: col.into(),
            border_widths: Edges::default(),
            border_color: transparent_black(),
            border_style: BorderStyle::Solid,
        });
    }

    // 7. Live Viewport Indicator Rectangle
    let main_w: f32 = st.main_viewport_bounds.size.width.into();
    let main_h: f32 = st.main_viewport_bounds.size.height.into();
    if main_w > 10.0 && main_h > 10.0 {
        let (vx0, vy0, vx1, vy1) = st.camera.visible_world_rect(st.main_viewport_bounds);
        let p0 = tf.world_to_mini(vx0, vy0);
        let p1 = tf.world_to_mini(vx1, vy1);

        let min_x = bounds.origin.x + px(2.0);
        let min_y = bounds.origin.y + px(2.0);
        let max_x = bounds.origin.x + bounds.size.width - px(2.0);
        let max_y = bounds.origin.y + bounds.size.height - px(2.0);

        let cx0 = p0.x.clamp(min_x, max_x - px(8.0));
        let cy0 = p0.y.clamp(min_y, max_y - px(8.0));
        let cx1 = p1.x.clamp(cx0 + px(8.0), max_x);
        let cy1 = p1.y.clamp(cy0 + px(8.0), max_y);

        let vp_col: Hsla = if dark {
            rgb(0xFBBF24).into() // crisp RTS gold viewport reticle
        } else {
            rgb(0xD97706).into()
        };
        window.paint_quad(PaintQuad {
            bounds: Bounds::new(point(cx0, cy0), size(cx1 - cx0, cy1 - cy0)),
            corner_radii: Corners::all(px(2.0)),
            background: vp_col.alpha(0.10).into(),
            border_widths: Edges::all(px(1.5)),
            border_color: vp_col,
            border_style: BorderStyle::Solid,
        });
    }
}
