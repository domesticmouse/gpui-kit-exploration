use crate::kicad_sym::{FillKind, KiGraphic, KiUnitGraphics};
use crate::scene::{Camera, KiSymbolCache, SceneCache, UnitGeom, ki_to_world_offset};
use circuit_core::{AssemblyBucket, ErcSeverity, PinState, ReviewOwner, ReviewStatus};
use gpui_kit::*;
use uuid::Uuid;

pub struct CanvasPaintState<'a> {
    pub scene: &'a SceneCache,
    pub ki_syms: &'a KiSymbolCache,
    pub camera: Camera,
    pub is_dark: bool,
    pub selected_unit: Option<Uuid>,
    pub hovered_unit: Option<Uuid>,
    pub highlighted_net: Option<Uuid>,
    pub hovered_net: Option<Uuid>,
    pub focused_erc_key: Option<&'a str>,
}

pub fn paint_rts_canvas(
    bounds: Bounds<Pixels>,
    st: &CanvasPaintState<'_>,
    window: &mut Window,
    cx: &mut App,
) {
    let cam = st.camera;
    let dark = st.is_dark;
    let active_net = st.highlighted_net;
    let dimming = active_net.is_some();

    // 1. Background fill
    let bg_color: Hsla = if dark {
        rgb(0x0B0F17).into()
    } else {
        rgb(0xF6F8FC).into()
    };
    window.paint_quad(fill(bounds, bg_color));

    // 2. Subtle tactical grid using paint_quad (zero path tessellation)
    paint_grid(bounds, cam, dark, window);

    // 3. Block tactical zone frames
    paint_blocks(bounds, st, window, cx);

    // 4. Routed signal wires (dimmed first, then illuminated net on top with glow)
    paint_routed_nets(bounds, st, false, window, cx);
    if active_net.is_some() || st.hovered_net.is_some() {
        paint_routed_nets(bounds, st, true, window, cx);
    }

    // 5. Power rail flags (+12V, -12V, GND)
    paint_power_flags(bounds, st, window, cx);

    // 6. Units & authentic KiCad symbols (or fallback schematic boxes)
    for unit in &st.scene.units {
        let on_net = active_net.is_some_and(|nid| unit.connected_net_ids.contains(&nid));
        if dimming && on_net {
            continue; // paint illuminated units in second pass so they sit above dimmed items
        }
        paint_unit(bounds, st, unit, dimming, false, window, cx);
    }
    if dimming {
        for unit in &st.scene.units {
            let on_net = active_net.is_some_and(|nid| unit.connected_net_ids.contains(&nid));
            if on_net {
                paint_unit(bounds, st, unit, false, true, window, cx);
            }
        }
    }

    // 7. ERC diagnostic beacons
    paint_erc_markers(bounds, st, window, cx);

    // 8. Review Pin beacons
    paint_review_markers(bounds, st, window, cx);
}

fn paint_grid(bounds: Bounds<Pixels>, cam: Camera, dark: bool, window: &mut Window) {
    let step_world = if cam.zoom < 0.45 {
        100.0
    } else if cam.zoom < 0.9 {
        50.0
    } else {
        25.0
    };
    let (vx0, vy0, vx1, vy1) = cam.visible_world_rect(bounds);
    let sx = (vx0 / step_world).floor() as i32;
    let ex = (vx1 / step_world).ceil() as i32;
    let sy = (vy0 / step_world).floor() as i32;
    let ey = (vy1 / step_world).ceil() as i32;

    let minor_color: Hsla = if dark {
        rgba(0x1E293B55).into()
    } else {
        rgba(0xCBD5E166).into()
    };
    let major_color: Hsla = if dark {
        rgba(0x33415577).into()
    } else {
        rgba(0x94A3B866).into()
    };

    for gx in sx..=ex {
        let wx = gx as f32 * step_world;
        let pt = cam.world_to_screen(bounds, wx, vy0);
        if pt.x >= bounds.origin.x && pt.x <= bounds.origin.x + bounds.size.width {
            let is_major = gx % 4 == 0;
            window.paint_quad(fill(
                Bounds::new(point(pt.x, bounds.origin.y), size(px(1.0), bounds.size.height)),
                if is_major { major_color } else { minor_color },
            ));
        }
    }
    for gy in sy..=ey {
        let wy = gy as f32 * step_world;
        let pt = cam.world_to_screen(bounds, vx0, wy);
        if pt.y >= bounds.origin.y && pt.y <= bounds.origin.y + bounds.size.height {
            let is_major = gy % 4 == 0;
            window.paint_quad(fill(
                Bounds::new(point(bounds.origin.x, pt.y), size(bounds.size.width, px(1.0))),
                if is_major { major_color } else { minor_color },
            ));
        }
    }
}

fn paint_blocks(
    bounds: Bounds<Pixels>,
    st: &CanvasPaintState<'_>,
    window: &mut Window,
    cx: &mut App,
) {
    let cam = st.camera;
    let dark = st.is_dark;
    let dimming = st.highlighted_net.is_some();

    let palette: &[(u32, u32)] = &[
        (0x0EA5E9, 0x38BDF8), // cyan
        (0x8B5CF6, 0xA78BFA), // violet
        (0x10B981, 0x34D399), // emerald
        (0xF59E0B, 0xFBBF24), // amber
        (0xEC4899, 0xF472B6), // pink
        (0x6366F1, 0x818CF8), // indigo
    ];

    for blk in &st.scene.blocks {
        let p0 = cam.world_to_screen(bounds, blk.x0, blk.y0);
        let p1 = cam.world_to_screen(bounds, blk.x1, blk.y1);
        let rect = Bounds::new(p0, size(p1.x - p0.x, p1.y - p0.y));
        if rect.size.width <= px(2.0) || rect.size.height <= px(2.0) {
            continue;
        }
        let (base_hex, label_hex) = palette[blk.color_idx % palette.len()];
        let base_hsla: Hsla = rgb(base_hex).into();
        let fill_alpha = if dimming {
            if dark { 0.025 } else { 0.02 }
        } else if dark {
            0.06
        } else {
            0.05
        };
        let border_alpha = if dimming { 0.14 } else if dark { 0.35 } else { 0.40 };

        window.paint_quad(PaintQuad {
            bounds: rect,
            corner_radii: Corners::all(px(6.0)),
            background: base_hsla.alpha(fill_alpha).into(),
            border_widths: Edges::all(px(1.0)),
            border_color: base_hsla.alpha(border_alpha),
            border_style: BorderStyle::Solid,
        });

        // Block header label
        if cam.zoom >= 0.35 {
            let font_size = px((11.0 * cam.zoom).clamp(9.0, 14.0));
            let label_color: Hsla = if dark {
                rgb(label_hex).into()
            } else {
                rgb(base_hex).into()
            };
            let label_color = if dimming {
                label_color.alpha(0.30)
            } else {
                label_color.alpha(0.90)
            };
            paint_text(
                &blk.name.to_uppercase(),
                point(p0.x + px(8.0), p0.y + px(5.0)),
                font_size,
                label_color,
                FontWeight::SEMIBOLD,
                window,
                cx,
            );
        }
    }
}

fn paint_routed_nets(
    bounds: Bounds<Pixels>,
    st: &CanvasPaintState<'_>,
    highlight_pass: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let cam = st.camera;
    let dark = st.is_dark;
    let active_net = st.highlighted_net;
    let hovered_net = st.hovered_net;

    for rn in &st.scene.routed_nets {
        let is_highlighted = active_net == Some(rn.net_id);
        let is_hovered = hovered_net == Some(rn.net_id);
        let is_special = is_highlighted || is_hovered;
        if highlight_pass != is_special {
            continue;
        }

        let wire_color: Hsla = if is_highlighted {
            if dark {
                rgb(0x22D3EE).into() // electric cyan RTS illumination
            } else {
                rgb(0x0284C7).into()
            }
        } else if is_hovered {
            if dark {
                rgb(0x67E8F9).into()
            } else {
                rgb(0x0EA5E9).into()
            }
        } else if active_net.is_some() {
            if dark {
                rgba(0x34D3992E).into() // dimmed wire
            } else {
                rgba(0x05966926).into()
            }
        } else if dark {
            rgb(0x34D399).into() // crisp emerald schematic wire
        } else {
            rgb(0x059669).into()
        };

        let thickness = if is_highlighted {
            (2.8 * cam.zoom).clamp(2.2, 5.5)
        } else if is_hovered {
            (2.2 * cam.zoom).clamp(1.8, 4.2)
        } else {
            (1.45 * cam.zoom).clamp(1.0, 2.8)
        };

        // Optional glow halo underneath illuminated wire
        if is_highlighted {
            let halo_w = thickness + 5.0;
            let halo_color = wire_color.alpha(0.24);
            for &((x0, y0), (x1, y1)) in &rn.segments {
                paint_ortho_segment(bounds, cam, x0, y0, x1, y1, halo_w, halo_color, window);
            }
        }

        for &((x0, y0), (x1, y1)) in &rn.segments {
            paint_ortho_segment(bounds, cam, x0, y0, x1, y1, thickness, wire_color, window);
        }

        // Junction dots
        let jr = if is_highlighted {
            (3.8 * cam.zoom).clamp(3.0, 7.0)
        } else {
            (2.6 * cam.zoom).clamp(2.0, 4.8)
        };
        for &(jx, jy) in &rn.junctions {
            let pt = cam.world_to_screen(bounds, jx, jy);
            window.paint_quad(PaintQuad {
                bounds: Bounds::new(
                    point(pt.x - px(jr), pt.y - px(jr)),
                    size(px(jr * 2.0), px(jr * 2.0)),
                ),
                corner_radii: Corners::all(px(jr)),
                background: wire_color.into(),
                border_widths: Edges::default(),
                border_color: transparent_black(),
                border_style: BorderStyle::Solid,
            });
        }

        // Local net-label flags (e.g. TestPoint breakouts)
        if cam.zoom >= 0.45 {
            let fs = px((9.5 * cam.zoom).clamp(8.0, 12.0));
            for &(lx, ly, dx, dy) in &rn.local_labels {
                let p0 = cam.world_to_screen(bounds, lx, ly);
                let p1 = cam.world_to_screen(bounds, lx + dx * 14.0, ly + dy * 14.0);
                paint_ortho_segment(bounds, cam, lx, ly, lx + dx * 14.0, ly + dy * 14.0, thickness, wire_color, window);
                let tx = if dx < -0.2 {
                    p1.x - px((rn.net_name.len() as f32) * 5.8 + 8.0)
                } else {
                    p1.x + px(4.0)
                };
                let ty = p1.y - px(6.5);
                let pill_w = px((rn.net_name.len() as f32) * 6.0 + 10.0);
                let pill_bg: Hsla = if is_highlighted {
                    rgb(0x083344).into()
                } else if dark {
                    rgba(0x0F172AE0).into()
                } else {
                    rgba(0xFFFFFFE8).into()
                };
                let _ = p0;
                window.paint_quad(PaintQuad {
                    bounds: Bounds::new(point(tx - px(3.0), ty - px(1.0)), size(pill_w, px(15.0))),
                    corner_radii: Corners::all(px(3.0)),
                    background: pill_bg.into(),
                    border_widths: Edges::all(px(1.0)),
                    border_color: wire_color.alpha(if active_net.is_some() && !is_highlighted { 0.25 } else { 0.8 }),
                    border_style: BorderStyle::Solid,
                });
                paint_text(&rn.net_name, point(tx + px(2.0), ty), fs, wire_color, FontWeight::MEDIUM, window, cx);
            }
        }

        // Floating net name pill on illuminated or hovered net
        if (is_highlighted || is_hovered) && cam.zoom >= 0.35 {
            if let Some((ax, ay)) = rn.label_anchor {
                let pt = cam.world_to_screen(bounds, ax, ay);
                let pill_w = px((rn.net_name.len() as f32) * 7.2 + 16.0);
                let pill_rect = Bounds::new(
                    point(pt.x - pill_w * 0.5, pt.y - px(24.0)),
                    size(pill_w, px(19.0)),
                );
                let pill_bg: Hsla = if dark {
                    rgb(0x083344).into()
                } else {
                    rgb(0x0284C7).into()
                };
                let text_col: Hsla = if dark {
                    rgb(0x67E8F9).into()
                } else {
                    rgb(0xFFFFFF).into()
                };
                window.paint_quad(PaintQuad {
                    bounds: pill_rect,
                    corner_radii: Corners::all(px(4.0)),
                    background: pill_bg.into(),
                    border_widths: Edges::all(px(1.5)),
                    border_color: wire_color,
                    border_style: BorderStyle::Solid,
                });
                paint_text(
                    &rn.net_name,
                    point(pill_rect.origin.x + px(7.0), pill_rect.origin.y + px(2.0)),
                    px(11.0),
                    text_col,
                    FontWeight::BOLD,
                    window,
                    cx,
                );
            }
        }
    }
}

fn paint_power_flags(
    bounds: Bounds<Pixels>,
    st: &CanvasPaintState<'_>,
    window: &mut Window,
    cx: &mut App,
) {
    let cam = st.camera;
    let dark = st.is_dark;
    let active_net = st.highlighted_net;
    let hovered_net = st.hovered_net;

    for pf in &st.scene.power_flags {
        let is_highlighted = active_net == Some(pf.net_id);
        let is_hovered = hovered_net == Some(pf.net_id);
        let dimmed = active_net.is_some() && !is_highlighted;

        let base_col: Hsla = if is_highlighted {
            if dark { rgb(0x22D3EE).into() } else { rgb(0x0284C7).into() }
        } else if pf.net_name.contains("+12") || pf.net_name.contains("VCC") {
            rgb(0xF87171).into()
        } else if pf.net_name.contains("-12") || pf.net_name.contains("VEE") {
            rgb(0xFB923C).into()
        } else {
            if dark { rgb(0x94A3B8).into() } else { rgb(0x475569).into() }
        };
        let col = if dimmed {
            base_col.alpha(0.20)
        } else if is_hovered {
            rgb(0x67E8F9).into()
        } else {
            base_col
        };

        let stub_len = 14.0;
        let ex = pf.wx + pf.dir_x * stub_len;
        let ey = pf.wy + pf.dir_y * stub_len;
        let thick = if is_highlighted { (2.5 * cam.zoom).clamp(2.0, 4.5) } else { (1.4 * cam.zoom).clamp(1.0, 2.5) };
        paint_ortho_segment(bounds, cam, pf.wx, pf.wy, ex, ey, thick, col, window);

        let ep = cam.world_to_screen(bounds, ex, ey);
        if is_highlighted {
            // Glow beacon behind power symbol
            let gr = (12.0 * cam.zoom).clamp(8.0, 18.0);
            window.paint_quad(PaintQuad {
                bounds: Bounds::new(point(ep.x - px(gr), ep.y - px(gr)), size(px(gr * 2.0), px(gr * 2.0))),
                corner_radii: Corners::all(px(gr)),
                background: col.alpha(0.22).into(),
                border_widths: Edges::all(px(1.5)),
                border_color: col.alpha(0.85),
                border_style: BorderStyle::Solid,
            });
        }

        if pf.net_name.eq_ignore_ascii_case("GND") {
            // Classic 3-bar GND symbol
            let w1 = (7.0 * cam.zoom).clamp(4.0, 14.0);
            let w2 = w1 * 0.62;
            let w3 = w1 * 0.28;
            let dy = (3.0 * cam.zoom).clamp(2.0, 5.0);
            for (i, w) in [(0.0, w1), (dy, w2), (dy * 2.0, w3)] {
                window.paint_quad(fill(
                    Bounds::new(point(ep.x - px(w), ep.y + px(i)), size(px(w * 2.0), px(1.5))),
                    col,
                ));
            }
        } else {
            // Rail T-bar + label
            let w = (6.0 * cam.zoom).clamp(4.0, 12.0);
            window.paint_quad(fill(
                Bounds::new(point(ep.x - px(w), ep.y - px(1.0)), size(px(w * 2.0), px(2.0))),
                col,
            ));
        }

        if cam.zoom >= 0.48 || is_highlighted {
            let fs = px((9.0 * cam.zoom).clamp(8.0, 11.5));
            let label_y = if pf.dir_y > 0.2 {
                ep.y + px(8.0)
            } else {
                ep.y - px(14.0)
            };
            paint_text(
                &pf.net_name,
                point(ep.x - px(11.0), label_y),
                fs,
                col,
                if is_highlighted { FontWeight::BOLD } else { FontWeight::MEDIUM },
                window,
                cx,
            );
        }
    }
}

fn paint_unit(
    bounds: Bounds<Pixels>,
    st: &CanvasPaintState<'_>,
    unit: &UnitGeom,
    dimmed: bool,
    illuminated: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let cam = st.camera;
    let dark = st.is_dark;
    let is_selected = st.selected_unit == Some(unit.unit_id);
    let is_hovered = st.hovered_unit == Some(unit.unit_id);

    let p0 = cam.world_to_screen(bounds, unit.bbox.0, unit.bbox.1);
    let p1 = cam.world_to_screen(bounds, unit.bbox.2, unit.bbox.3);
    // Viewport culling
    if p1.x < bounds.origin.x - px(60.0)
        || p0.x > bounds.origin.x + bounds.size.width + px(60.0)
        || p1.y < bounds.origin.y - px(60.0)
        || p0.y > bounds.origin.y + bounds.size.height + px(60.0)
    {
        return;
    }

    let rect = Bounds::new(p0, size(p1.x - p0.x, p1.y - p0.y));

    // Selection / Hover / Net-Illumination tactical reticle
    if is_selected {
        let sel_col: Hsla = rgb(0xFBBF24).into(); // RTS gold selection box
        window.paint_quad(PaintQuad {
            bounds: rect,
            corner_radii: Corners::all(px(5.0)),
            background: sel_col.alpha(0.12).into(),
            border_widths: Edges::all(px(2.0)),
            border_color: sel_col,
            border_style: BorderStyle::Solid,
        });
    } else if illuminated {
        let ill_col: Hsla = if dark { rgb(0x22D3EE).into() } else { rgb(0x0284C7).into() };
        window.paint_quad(PaintQuad {
            bounds: rect,
            corner_radii: Corners::all(px(5.0)),
            background: ill_col.alpha(0.10).into(),
            border_widths: Edges::all(px(1.5)),
            border_color: ill_col.alpha(0.85),
            border_style: BorderStyle::Solid,
        });
    } else if is_hovered {
        let hov_col: Hsla = if dark { rgb(0x60A5FA).into() } else { rgb(0x2563EB).into() };
        window.paint_quad(PaintQuad {
            bounds: rect,
            corner_radii: Corners::all(px(5.0)),
            background: hov_col.alpha(0.08).into(),
            border_widths: Edges::all(px(1.0)),
            border_color: hov_col.alpha(0.70),
            border_style: BorderStyle::Solid,
        });
    }

    let stroke_base: Hsla = if unit.assembly_bucket == AssemblyBucket::Dnp {
        rgb(0x94A3B8).into()
    } else if illuminated {
        if dark { rgb(0x67E8F9).into() } else { rgb(0x0369A1).into() }
    } else if dark {
        rgb(0xE2E8F0).into()
    } else {
        rgb(0x1E293B).into()
    };
    let stroke_col = if dimmed && !is_selected {
        stroke_base.alpha(0.20)
    } else {
        stroke_base
    };

    let fill_base: Hsla = if dark {
        rgb(0x172033).into()
    } else {
        rgb(0xFEF3C7).into()
    };
    let fill_col = if dimmed && !is_selected {
        fill_base.alpha(0.15)
    } else {
        fill_base.alpha(0.82)
    };

    // Paint KiCad vector symbol or fallback schematic box
    if let Some(ku) = st.ki_syms.units.get(&(unit.symbol_id.clone(), unit.unit_number)) {
        paint_ki_unit(bounds, cam, unit, ku, stroke_col, fill_col, window);
    } else {
        // Fallback box
        let b0 = cam.world_to_screen(bounds, unit.bbox.0 + 6.0, unit.bbox.1 + 6.0);
        let b1 = cam.world_to_screen(bounds, unit.bbox.2 - 6.0, unit.bbox.3 - 6.0);
        window.paint_quad(PaintQuad {
            bounds: Bounds::new(b0, size(b1.x - b0.x, b1.y - b0.y)),
            corner_radii: Corners::all(px(3.0)),
            background: fill_col.into(),
            border_widths: Edges::all(px(1.5)),
            border_color: stroke_col,
            border_style: BorderStyle::Solid,
        });
    }

    // Paint pins & pin leads
    let pin_col_default: Hsla = if dark { rgb(0x94A3B8).into() } else { rgb(0x475569).into() };
    for pin in &unit.pins {
        if pin.hide {
            continue;
        }
        let pin_on_active = st.highlighted_net.is_some() && pin.net_id == st.highlighted_net;
        let pcol: Hsla = if pin_on_active {
            if dark { rgb(0x22D3EE).into() } else { rgb(0x0284C7).into() }
        } else if matches!(pin.state, PinState::Floating) {
            rgb(0xF59E0B).into()
        } else if matches!(pin.state, PinState::NoConnect) {
            rgb(0x64748B).into()
        } else if dimmed && !is_selected {
            pin_col_default.alpha(0.20)
        } else {
            pin_col_default
        };

        // Pin lead line
        let lw = if pin_on_active { (2.2 * cam.zoom).clamp(1.6, 3.8) } else { (1.2 * cam.zoom).clamp(0.9, 2.2) };
        paint_line_path(bounds, cam, pin.bx, pin.by, pin.wx, pin.wy, lw, pcol, window);

        // Pin tip dot or NoConnect X
        let tip = cam.world_to_screen(bounds, pin.wx, pin.wy);
        let r = if pin_on_active {
            (3.6 * cam.zoom).clamp(2.8, 6.0)
        } else {
            (2.2 * cam.zoom).clamp(1.5, 3.6)
        };
        if matches!(pin.state, PinState::NoConnect) {
            paint_line_path(bounds, cam, pin.wx - 3.0, pin.wy - 3.0, pin.wx + 3.0, pin.wy + 3.0, 1.3, pcol, window);
            paint_line_path(bounds, cam, pin.wx - 3.0, pin.wy + 3.0, pin.wx + 3.0, pin.wy - 3.0, 1.3, pcol, window);
        } else {
            window.paint_quad(PaintQuad {
                bounds: Bounds::new(point(tip.x - px(r), tip.y - px(r)), size(px(r * 2.0), px(r * 2.0))),
                corner_radii: Corners::all(px(r)),
                background: pcol.into(),
                border_widths: Edges::default(),
                border_color: transparent_black(),
                border_style: BorderStyle::Solid,
            });
        }

        // Pin number at higher zoom
        if cam.zoom >= 0.95 && (!dimmed || pin_on_active || is_selected) {
            let mx = (pin.bx + pin.wx) * 0.5;
            let my = (pin.by + pin.wy) * 0.5;
            let mp = cam.world_to_screen(bounds, mx, my);
            paint_text(
                &pin.pin_number,
                point(mp.x + px(2.0), mp.y - px(10.0)),
                px(8.5),
                pcol.alpha(0.85),
                FontWeight::NORMAL,
                window,
                cx,
            );
        }
    }

    // Refdes + Value labels
    if cam.zoom >= 0.36 || is_selected || illuminated {
        let ref_fs = px((10.5 * cam.zoom).clamp(8.5, 13.0));
        let val_fs = px((9.0 * cam.zoom).clamp(7.5, 11.0));
        let ref_col: Hsla = if is_selected {
            rgb(0xFBBF24).into()
        } else if illuminated {
            if dark { rgb(0x67E8F9).into() } else { rgb(0x0369A1).into() }
        } else if dark {
            rgb(0xF8FAFC).into()
        } else {
            rgb(0x0F172A).into()
        };
        let ref_col = if dimmed && !is_selected { ref_col.alpha(0.22) } else { ref_col };

        let val_col: Hsla = if dark { rgb(0x94A3B8).into() } else { rgb(0x475569).into() };
        let val_col = if dimmed && !is_selected { val_col.alpha(0.18) } else { val_col };

        paint_text(
            &unit.unit_label,
            point(p0.x + px(2.0), p0.y - px(13.0)),
            ref_fs,
            ref_col,
            FontWeight::SEMIBOLD,
            window,
            cx,
        );
        if cam.zoom >= 0.52 || is_selected || illuminated {
            let val_text = if unit.assembly_bucket == AssemblyBucket::Dnp {
                format!("{} [DNP]", unit.value)
            } else {
                unit.value.clone()
            };
            paint_text(
                &val_text,
                point(p0.x + px(2.0), p1.y + px(2.0)),
                val_fs,
                val_col,
                FontWeight::NORMAL,
                window,
                cx,
            );
        }
    }
}

fn paint_ki_unit(
    bounds: Bounds<Pixels>,
    cam: Camera,
    unit: &UnitGeom,
    ku: &KiUnitGraphics,
    stroke_col: Hsla,
    fill_col: Hsla,
    window: &mut Window,
) {
    let to_screen = |kx: f32, ky: f32| -> Point<Pixels> {
        let (dx, dy) = ki_to_world_offset(kx, ky, unit.rotation_deg);
        cam.world_to_screen(bounds, unit.wx + dx, unit.wy + dy)
    };

    let base_stroke = (1.5 * cam.zoom).clamp(1.0, 3.0);

    for g in &ku.graphics {
        match g {
            KiGraphic::Polyline { pts, width, fill } => {
                if pts.len() < 2 {
                    continue;
                }
                let sw = if *width > 0.01 {
                    (*width * 3.2 * cam.zoom).clamp(1.1, 3.5)
                } else {
                    base_stroke
                };
                if !matches!(fill, FillKind::None) && pts.len() >= 3 {
                    let mut fb = PathBuilder::fill();
                    fb.move_to(to_screen(pts[0].0, pts[0].1));
                    for &(kx, ky) in &pts[1..] {
                        fb.line_to(to_screen(kx, ky));
                    }
                    fb.close();
                    if let Ok(path) = fb.build() {
                        let fc = if matches!(fill, FillKind::Outline) {
                            stroke_col
                        } else {
                            fill_col
                        };
                        window.paint_path(path, fc);
                    }
                }
                let mut sb = PathBuilder::stroke(px(sw));
                sb.move_to(to_screen(pts[0].0, pts[0].1));
                for &(kx, ky) in &pts[1..] {
                    sb.line_to(to_screen(kx, ky));
                }
                if let Ok(path) = sb.build() {
                    window.paint_path(path, stroke_col);
                }
            }
            KiGraphic::Rectangle {
                x0,
                y0,
                x1,
                y1,
                width,
                fill,
            } => {
                let corners = [(*x0, *y0), (*x1, *y0), (*x1, *y1), (*x0, *y1)];
                let sw = if *width > 0.01 {
                    (*width * 3.2 * cam.zoom).clamp(1.1, 3.5)
                } else {
                    base_stroke
                };
                if !matches!(fill, FillKind::None) {
                    let mut fb = PathBuilder::fill();
                    fb.move_to(to_screen(corners[0].0, corners[0].1));
                    for &(kx, ky) in &corners[1..] {
                        fb.line_to(to_screen(kx, ky));
                    }
                    fb.close();
                    if let Ok(path) = fb.build() {
                        let fc = if matches!(fill, FillKind::Outline) {
                            stroke_col
                        } else {
                            fill_col
                        };
                        window.paint_path(path, fc);
                    }
                }
                let mut sb = PathBuilder::stroke(px(sw));
                sb.move_to(to_screen(corners[0].0, corners[0].1));
                for &(kx, ky) in &corners[1..] {
                    sb.line_to(to_screen(kx, ky));
                }
                sb.line_to(to_screen(corners[0].0, corners[0].1));
                if let Ok(path) = sb.build() {
                    window.paint_path(path, stroke_col);
                }
            }
            KiGraphic::Circle {
                cx: ccx,
                cy: ccy,
                radius,
                width,
                fill,
            } => {
                let segs = 20usize;
                let pts: Vec<Point<Pixels>> = (0..=segs)
                    .map(|i| {
                        let a = (i as f32 / segs as f32) * std::f32::consts::TAU;
                        to_screen(ccx + radius * a.cos(), ccy + radius * a.sin())
                    })
                    .collect();
                let sw = if *width > 0.01 {
                    (*width * 3.2 * cam.zoom).clamp(1.1, 3.5)
                } else {
                    base_stroke
                };
                if !matches!(fill, FillKind::None) {
                    let mut fb = PathBuilder::fill();
                    fb.move_to(pts[0]);
                    for &p in &pts[1..] {
                        fb.line_to(p);
                    }
                    fb.close();
                    if let Ok(path) = fb.build() {
                        let fc = if matches!(fill, FillKind::Outline) {
                            stroke_col
                        } else {
                            fill_col
                        };
                        window.paint_path(path, fc);
                    }
                }
                let mut sb = PathBuilder::stroke(px(sw));
                sb.move_to(pts[0]);
                for &p in &pts[1..] {
                    sb.line_to(p);
                }
                if let Ok(path) = sb.build() {
                    window.paint_path(path, stroke_col);
                }
            }
            KiGraphic::Arc {
                start,
                mid,
                end,
                width,
                ..
            } => {
                let sw = if *width > 0.01 {
                    (*width * 3.2 * cam.zoom).clamp(1.1, 3.5)
                } else {
                    base_stroke
                };
                let mut sb = PathBuilder::stroke(px(sw));
                sb.move_to(to_screen(start.0, start.1));
                sb.line_to(to_screen(mid.0, mid.1));
                sb.line_to(to_screen(end.0, end.1));
                if let Ok(path) = sb.build() {
                    window.paint_path(path, stroke_col);
                }
            }
        }
    }
}

fn paint_erc_markers(
    bounds: Bounds<Pixels>,
    st: &CanvasPaintState<'_>,
    window: &mut Window,
    cx: &mut App,
) {
    let cam = st.camera;
    for m in &st.scene.erc_markers {
        if m.waived {
            continue;
        }
        let pt = cam.world_to_screen(bounds, m.wx, m.wy);
        let is_focused = st.focused_erc_key == Some(m.key.as_str());
        let col: Hsla = match m.severity {
            ErcSeverity::Error => rgb(0xEF4444).into(),
            ErcSeverity::Warning => rgb(0xF59E0B).into(),
            ErcSeverity::Info => rgb(0x38BDF8).into(),
        };
        let r = if is_focused { 11.0 } else { 8.5 };
        if is_focused {
            window.paint_quad(PaintQuad {
                bounds: Bounds::new(point(pt.x - px(17.0), pt.y - px(17.0)), size(px(34.0), px(34.0))),
                corner_radii: Corners::all(px(17.0)),
                background: col.alpha(0.22).into(),
                border_widths: Edges::all(px(2.0)),
                border_color: col,
                border_style: BorderStyle::Solid,
            });
        }
        window.paint_quad(PaintQuad {
            bounds: Bounds::new(point(pt.x - px(r), pt.y - px(r)), size(px(r * 2.0), px(r * 2.0))),
            corner_radii: Corners::all(px(r)),
            background: col.into(),
            border_widths: Edges::all(px(1.5)),
            border_color: rgb(0x0B0F17).into(),
            border_style: BorderStyle::Solid,
        });
        paint_text(
            "!",
            point(pt.x - px(2.5), pt.y - px(6.5)),
            px(10.5),
            rgb(0xFFFFFF).into(),
            FontWeight::BOLD,
            window,
            cx,
        );
    }
}

fn paint_review_markers(
    bounds: Bounds<Pixels>,
    st: &CanvasPaintState<'_>,
    window: &mut Window,
    cx: &mut App,
) {
    let cam = st.camera;
    for m in &st.scene.review_markers {
        let pt = cam.world_to_screen(bounds, m.wx, m.wy);
        let is_open = m.status == ReviewStatus::Open;
        let col: Hsla = match (m.owner, is_open) {
            (ReviewOwner::Agent, true) => rgb(0xA855F7).into(),  // violet = Agent open
            (ReviewOwner::Human, true) => rgb(0x38BDF8).into(),  // sky = Human open
            (_, false) => rgb(0x475569).into(),                  // slate = Resolved
        };
        let r = if is_open { 9.0 } else { 7.0 };
        window.paint_quad(PaintQuad {
            bounds: Bounds::new(point(pt.x - px(r), pt.y - px(r)), size(px(r * 2.0), px(r * 2.0))),
            corner_radii: Corners::all(px(4.0)),
            background: col.into(),
            border_widths: Edges::all(px(1.5)),
            border_color: rgb(0x0B0F17).into(),
            border_style: BorderStyle::Solid,
        });
        let glyph = match m.owner {
            ReviewOwner::Agent => "A",
            ReviewOwner::Human => "H",
        };
        paint_text(
            glyph,
            point(pt.x - px(3.5), pt.y - px(6.0)),
            px(9.5),
            rgb(0xFFFFFF).into(),
            FontWeight::BOLD,
            window,
            cx,
        );
    }
}

fn paint_ortho_segment(
    bounds: Bounds<Pixels>,
    cam: Camera,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: Hsla,
    window: &mut Window,
) {
    let p0 = cam.world_to_screen(bounds, x0, y0);
    let p1 = cam.world_to_screen(bounds, x1, y1);
    let dx: f32 = (p1.x - p0.x).into();
    let dy: f32 = (p1.y - p0.y).into();
    let half = thickness * 0.5;
    if dx.abs() < 0.75 || dy.abs() < 0.75 {
        let rx0 = p0.x.min(p1.x) - px(half);
        let ry0 = p0.y.min(p1.y) - px(half);
        let rw = (p1.x - p0.x).abs() + px(thickness);
        let rh = (p1.y - p0.y).abs() + px(thickness);
        window.paint_quad(fill(Bounds::new(point(rx0, ry0), size(rw, rh)), color));
    } else {
        paint_line_path(bounds, cam, x0, y0, x1, y1, thickness, color, window);
    }
}

fn paint_line_path(
    bounds: Bounds<Pixels>,
    cam: Camera,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: Hsla,
    window: &mut Window,
) {
    let p0 = cam.world_to_screen(bounds, x0, y0);
    let p1 = cam.world_to_screen(bounds, x1, y1);
    let mut pb = PathBuilder::stroke(px(thickness));
    pb.move_to(p0);
    pb.line_to(p1);
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn paint_text(
    text: &str,
    origin: Point<Pixels>,
    font_size: Pixels,
    color: Hsla,
    weight: FontWeight,
    window: &mut Window,
    cx: &mut App,
) {
    let run = TextRun {
        len: text.len(),
        font: Font {
            family: ".SystemUIFont".into(),
            weight,
            ..Default::default()
        },
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.to_string().into(), font_size, &[run], None);
    let _ = line.paint(origin, font_size * 1.25, TextAlign::Left, None, window, cx);
}
