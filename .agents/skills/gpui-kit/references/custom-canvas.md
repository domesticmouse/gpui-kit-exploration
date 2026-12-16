# Custom 2D Pan/Zoom Canvases & HUD Overlays in GPUI Kit

`gpui-kit` re-exports all of `gpui =0.3.0`, so custom vector canvases compose directly inside `DockArea`, `h_resizable`, or full-bleed windows alongside floating `gpui-kit` HUD panels/popovers.

## Choosing Between `canvas(...)` and Custom `Element`

- **`canvas(prepaint, paint)` inside an interactive `div()`**: fastest for throwaway prototypes. Wrap in `div().id("canvas").size_full().on_mouse_down(...).on_mouse_move(...).on_mouse_up(...).on_scroll_wheel(...)`, record `Bounds<Pixels>` during `prepaint`, and map mouse positions via `event.position - bounds.origin`.
- **Custom `Element` trait (`request_layout`, `prepaint`, `paint`)**: use when you need explicit clipping (`window.with_content_mask`), occlusion-aware hitboxes (`window.insert_hitbox(bounds, HitboxBehavior::Normal)`), or child overlay elements (`overlay.prepaint_as_root(...)` + `overlay.paint(...)`).

## Camera & Rendering Rules (Critical GPUI Constraints)

1. **No general GPU 2D transform stack for `Path`**: Finished `Path`s are pinned to absolute window coordinates (`window.with_transform` does not exist for `paint_path`/`paint_quad`/`ShapedLine`). Own the camera transform explicitly:
   ```rust
   // world -> screen
   let screen_x = bounds.origin.x + (world_x - camera.pan_x) * camera.zoom;
   let screen_y = bounds.origin.y + (world_y - camera.pan_y) * camera.zoom;
   ```
2. **Use `paint_quad` for orthogonal/Manhattan wires and grid lines**: zero CPU path tessellation cost, stays locked at 120 FPS while panning/zooming. Reserve `PathBuilder::stroke(width)` / `PathBuilder::fill()` for curves, arcs, junctions, and symbol outlines, and cull off-screen items against `bounds` before building paths.
3. **Text on canvas (`ShapedLine`)**: shape with `window.text_system().shape_line(text, font_size, &[TextRun { ... }], None)` and paint with `line.paint(origin, line_height, window, cx)`. Note: `ShapedLine` is **horizontal-only** (no rotation matrix); keep schematic labels horizontal or draw rotated glyphs as vector/SVG paths.
4. **Hit-testing & HUD occlusion**:
   - GPUI only provides rectangular `Hitbox`es; run your own world-space bounding-box / segment-distance hit test for wires, pins, and symbols.
   - Check `hitbox.is_hovered(window)` so clicks/hovers on floating HUD overlays (minimaps, `Popover`s, `Dialog`s, selection cards) do not leak through to the canvas underneath.
   - On mouse move/hover, call `cx.notify(view)` (never `window.refresh()`).
5. **Drag-grouped undo**: Use `gpui_kit::component::history::UndoHistory<T>` (`start_grouping()` on mouse-down drag start, `end_grouping()` on mouse-up) or commit a single snapshot on drag release so an entire node drag undoes in one `Cmd+Z`.
