use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use uuid::Uuid;

pub const GRID_STEP: f32 = 10.0;

#[derive(Debug, Clone, Copy)]
pub struct ObstacleRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

#[derive(Debug, Clone)]
pub struct RoutePin {
    /// Pin tip in world coordinates.
    pub wx: f32,
    pub wy: f32,
    /// Outward unit direction from symbol body toward pin tip.
    pub dir_x: f32,
    pub dir_y: f32,
    /// Whether this pin is a TestPoint (uses a local KiCad net label instead of dragging long wires).
    pub is_test_point: bool,
}

#[derive(Debug, Clone)]
pub struct RoutedNet {
    pub net_id: Uuid,
    pub net_name: String,
    /// Orthogonal segments `((x0, y0), (x1, y1))` in world coordinates.
    pub segments: Vec<((f32, f32), (f32, f32))>,
    /// Junction dot coordinates in world coordinates (degree >= 3).
    pub junctions: Vec<(f32, f32)>,
    /// Local net-label flags attached to pins that broke out instead of routing a long wire.
    pub local_labels: Vec<(f32, f32, f32, f32)>, // (wx, wy, dir_x, dir_y)
    /// Representative anchor for displaying the net name pill when highlighted.
    pub label_anchor: Option<(f32, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GridPt(i32, i32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Dir {
    None,
    Horiz,
    Vert,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
struct OpenNode {
    f: i32,
    g: i32,
    pt: GridPt,
    dir: Dir,
}

impl Ord for OpenNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other.f.cmp(&self.f).then_with(|| other.g.cmp(&self.g))
    }
}

impl PartialOrd for OpenNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn to_grid(x: f32, y: f32) -> GridPt {
    GridPt((x / GRID_STEP).round() as i32, (y / GRID_STEP).round() as i32)
}

fn from_grid(g: GridPt) -> (f32, f32) {
    (g.0 as f32 * GRID_STEP, g.1 as f32 * GRID_STEP)
}

/// Route all signal nets with pin-exit stubs, component-body obstacle avoidance,
/// bend minimization, foreign-net crossing avoidance, and TestPoint net-label breakouts.
pub fn route_signal_nets(
    nets: &[(Uuid, String, Vec<RoutePin>)],
    obstacles: &[ObstacleRect],
) -> Vec<RoutedNet> {
    // 1. Rasterize component-body obstacles onto the routing grid.
    let mut blocked_cells: HashSet<GridPt> = HashSet::new();
    let mut min_gx = i32::MAX;
    let mut max_gx = i32::MIN;
    let mut min_gy = i32::MAX;
    let mut max_gy = i32::MIN;

    for obs in obstacles {
        let gx0 = ((obs.x0 - 4.0) / GRID_STEP).floor() as i32;
        let gx1 = ((obs.x1 + 4.0) / GRID_STEP).ceil() as i32;
        let gy0 = ((obs.y0 - 4.0) / GRID_STEP).floor() as i32;
        let gy1 = ((obs.y1 + 4.0) / GRID_STEP).ceil() as i32;
        min_gx = min_gx.min(gx0);
        max_gx = max_gx.max(gx1);
        min_gy = min_gy.min(gy0);
        max_gy = max_gy.max(gy1);
        for gx in gx0..=gx1 {
            for gy in gy0..=gy1 {
                blocked_cells.insert(GridPt(gx, gy));
            }
        }
    }
    if min_gx == i32::MAX {
        min_gx = -50;
        max_gx = 250;
        min_gy = -50;
        max_gy = 150;
    } else {
        min_gx -= 14;
        max_gx += 14;
        min_gy -= 14;
        max_gy += 14;
    }

    // Track occupied grid edges & per-cell directions across already-routed nets:
    // - Collinear overlap on any foreign edge is HARD-FORBIDDEN (wires can never run on top of each other).
    // - Perpendicular crossings are allowed with a penalty, while same-direction collinear travel or
    //   sharing a corner with a foreign net is forbidden.
    let mut foreign_edges: HashSet<(GridPt, GridPt)> = HashSet::new();
    let mut foreign_horiz_cells: HashSet<GridPt> = HashSet::new();
    let mut foreign_vert_cells: HashSet<GridPt> = HashSet::new();
    let mut results = Vec::with_capacity(nets.len());

    // Route shorter nets first so local feedback loops get the cleanest straightest paths.
    let mut order: Vec<usize> = (0..nets.len()).collect();
    order.sort_by_key(|&idx| {
        let pins = &nets[idx].2;
        if pins.len() < 2 {
            return 0;
        }
        let mut x0 = f32::MAX;
        let mut x1 = f32::MIN;
        let mut y0 = f32::MAX;
        let mut y1 = f32::MIN;
        for p in pins {
            x0 = x0.min(p.wx);
            x1 = x1.max(p.wx);
            y0 = y0.min(p.wy);
            y1 = y1.max(p.wy);
        }
        ((x1 - x0) + (y1 - y0)) as i32
    });

    for idx in order {
        let (net_id, net_name, pins) = &nets[idx];
        let mut routed = RoutedNet {
            net_id: *net_id,
            net_name: net_name.clone(),
            segments: Vec::new(),
            junctions: Vec::new(),
            local_labels: Vec::new(),
            label_anchor: None,
        };

        // Separate TestPoint pins as local KiCad net-label breakouts so they don't drag
        // long spaghetti wires across unrelated blocks.
        let mut active_pins: Vec<&RoutePin> = Vec::new();
        for p in pins {
            if p.is_test_point {
                routed.local_labels.push((p.wx, p.wy, p.dir_x, p.dir_y));
            } else {
                active_pins.push(p);
            }
        }

        if active_pins.len() < 2 {
            if active_pins.len() == 1 && !routed.local_labels.is_empty() {
                let p = active_pins[0];
                routed.local_labels.push((p.wx, p.wy, p.dir_x, p.dir_y));
            }
            results.push(routed);
            continue;
        }

        // Compute outward stub endpoints on the grid for every pin, avoiding cells already
        // claimed by another net's parallel track.
        let stub_len = GRID_STEP * 1.1;
        let pin_stubs: Vec<(GridPt, (f32, f32))> = active_pins
            .iter()
            .map(|p| {
                let sx = p.wx + p.dir_x * stub_len;
                let sy = p.wy + p.dir_y * stub_len;
                let mut gp = to_grid(sx, sy);
                let step_x = p.dir_x.round() as i32;
                let step_y = p.dir_y.round() as i32;
                for _ in 0..4 {
                    let blocked_here = blocked_cells.contains(&gp)
                        || foreign_horiz_cells.contains(&gp)
                        || foreign_vert_cells.contains(&gp);
                    if !blocked_here || (step_x == 0 && step_y == 0) {
                        break;
                    }
                    gp = GridPt(gp.0 + step_x, gp.1 + step_y);
                }
                (gp, from_grid(gp))
            })
            .collect();

        // Prim's MST over pin stubs to choose shortest connection pairs.
        let n = active_pins.len();
        let mut in_tree = vec![false; n];
        in_tree[0] = true;
        let mut mst_edges = Vec::with_capacity(n - 1);
        for _ in 1..n {
            let mut best = (0usize, 0usize, f32::MAX);
            for i in 0..n {
                if !in_tree[i] {
                    continue;
                }
                for j in 0..n {
                    if in_tree[j] {
                        continue;
                    }
                    let d = (active_pins[i].wx - active_pins[j].wx).abs()
                        + (active_pins[i].wy - active_pins[j].wy).abs();
                    if d < best.2 {
                        best = (i, j, d);
                    }
                }
            }
            in_tree[best.1] = true;
            mst_edges.push((best.0, best.1, best.2));
        }

        let mut own_cells: HashSet<GridPt> = HashSet::new();
        let mut grid_edges: HashSet<(GridPt, GridPt)> = HashSet::new();
        let mut routed_pin_flags = vec![false; n];

        for &(a, b, dist) in &mst_edges {
            // Very long cross-sheet jumps (> 620 world units) break out cleanly to KiCad net labels.
            if dist > 620.0 {
                let pa = active_pins[a];
                let pb = active_pins[b];
                routed.local_labels.push((pa.wx, pa.wy, pa.dir_x, pa.dir_y));
                routed.local_labels.push((pb.wx, pb.wy, pb.dir_x, pb.dir_y));
                continue;
            }

            let start = pin_stubs[a].0;
            let goal = pin_stubs[b].0;

            let path = astar_route(
                start,
                goal,
                min_gx,
                max_gx,
                min_gy,
                max_gy,
                &blocked_cells,
                &own_cells,
                &foreign_edges,
                &foreign_horiz_cells,
                &foreign_vert_cells,
            );

            routed_pin_flags[a] = true;
            routed_pin_flags[b] = true;

            for &pt in &path {
                own_cells.insert(pt);
            }
            for win in path.windows(2) {
                let u = win[0];
                let v = win[1];
                if u != v {
                    let key = if (u.0, u.1) < (v.0, v.1) { (u, v) } else { (v, u) };
                    grid_edges.insert(key);
                }
            }
        }

        // Connect each routed pin tip to its snapped stub cleanly via orthogonal L-stub.
        for i in 0..n {
            if !routed_pin_flags[i] {
                continue;
            }
            let p = active_pins[i];
            let (_, (gx, gy)) = pin_stubs[i];
            if p.dir_x.abs() >= p.dir_y.abs() {
                // Horizontal pin exit: go horizontal first, then vertical to grid point.
                if (p.wx - gx).abs() > 0.2 {
                    routed.segments.push(((p.wx, p.wy), (gx, p.wy)));
                }
                if (p.wy - gy).abs() > 0.2 {
                    routed.segments.push(((gx, p.wy), (gx, gy)));
                }
            } else {
                // Vertical pin exit: go vertical first, then horizontal to grid point.
                if (p.wy - gy).abs() > 0.2 {
                    routed.segments.push(((p.wx, p.wy), (p.wx, gy)));
                }
                if (p.wx - gx).abs() > 0.2 {
                    routed.segments.push(((p.wx, gy), (gx, gy)));
                }
            }
        }

        // Convert grid edges into simplified straight segments & detect true T-junctions.
        let mut degree: HashMap<GridPt, usize> = HashMap::new();
        for &(u, v) in &grid_edges {
            *degree.entry(u).or_insert(0) += 1;
            *degree.entry(v).or_insert(0) += 1;
            routed.segments.push((from_grid(u), from_grid(v)));
        }
        // Also count pins landing directly on a grid vertex so pin-on-wire T-junctions get a dot.
        for i in 0..n {
            if routed_pin_flags[i] {
                *degree.entry(pin_stubs[i].0).or_insert(0) += 1;
            }
        }
        for (pt, deg) in degree {
            if deg >= 3 {
                routed.junctions.push(from_grid(pt));
            }
        }

        // Pick a clean anchor for the net label pill (midpoint of first grid segment).
        if let Some(&(u, v)) = grid_edges.iter().next() {
            let (ux, uy) = from_grid(u);
            let (vx, vy) = from_grid(v);
            routed.label_anchor = Some(((ux + vx) * 0.5, (uy + vy) * 0.5));
        }

        for &(u, v) in &grid_edges {
            foreign_edges.insert((u, v));
            if u.1 == v.1 {
                foreign_horiz_cells.insert(u);
                foreign_horiz_cells.insert(v);
            } else {
                foreign_vert_cells.insert(u);
                foreign_vert_cells.insert(v);
            }
        }

        results.push(routed);
    }

    results
}

#[allow(clippy::too_many_arguments)]
fn astar_route(
    start: GridPt,
    goal: GridPt,
    min_gx: i32,
    max_gx: i32,
    min_gy: i32,
    max_gy: i32,
    blocked: &HashSet<GridPt>,
    own_cells: &HashSet<GridPt>,
    foreign_edges: &HashSet<(GridPt, GridPt)>,
    foreign_horiz: &HashSet<GridPt>,
    foreign_vert: &HashSet<GridPt>,
) -> Vec<GridPt> {
    if start == goal {
        return vec![start];
    }

    let mut open = BinaryHeap::new();
    let mut g_score: HashMap<(GridPt, Dir), i32> = HashMap::new();
    let mut came_from: HashMap<(GridPt, Dir), (GridPt, Dir)> = HashMap::new();

    let h0 = ((start.0 - goal.0).abs() + (start.1 - goal.1).abs()) * 10;
    open.push(OpenNode {
        f: h0,
        g: 0,
        pt: start,
        dir: Dir::None,
    });
    g_score.insert((start, Dir::None), 0);

    let neighbors = [
        (1, 0, Dir::Horiz),
        (-1, 0, Dir::Horiz),
        (0, 1, Dir::Vert),
        (0, -1, Dir::Vert),
    ];

    let mut best_goal_state: Option<(GridPt, Dir)> = None;
    let mut expansions = 0usize;

    while let Some(cur) = open.pop() {
        if cur.pt == goal {
            best_goal_state = Some((cur.pt, cur.dir));
            break;
        }
        expansions += 1;
        if expansions > 8000 {
            break;
        }
        if let Some(&known) = g_score.get(&(cur.pt, cur.dir))
            && cur.g > known
        {
            continue;
        }

        for (dx, dy, ndir) in neighbors {
            let next = GridPt(cur.pt.0 + dx, cur.pt.1 + dy);
            if next.0 < min_gx || next.0 > max_gx || next.1 < min_gy || next.1 > max_gy {
                continue;
            }

            // HARD INVARIANT 1: Never run collinearly on top of another net's wire segment.
            let edge_key = if (cur.pt.0, cur.pt.1) < (next.0, next.1) {
                (cur.pt, next)
            } else {
                (next, cur.pt)
            };
            if foreign_edges.contains(&edge_key) {
                continue;
            }

            // HARD INVARIANT 2: Do not turn on a vertex already occupied by a foreign wire
            // (only straight perpendicular crossings are allowed, never shared corners).
            let turning = cur.dir != Dir::None && cur.dir != ndir;
            if turning && (foreign_horiz.contains(&cur.pt) || foreign_vert.contains(&cur.pt)) {
                continue;
            }

            // Base step cost = 10; sharing own net = 2 (encourages clean T-junctions)
            let mut step = if own_cells.contains(&next) { 2 } else { 10 };

            // Bend penalty keeps wires straight and crisp
            if turning {
                step += 16;
            }

            // Strongly avoid cutting through component bodies (allow start/goal endpoints)
            if next != goal && blocked.contains(&next) {
                step += 500;
            }

            // Perpendicular crossing of a foreign wire is allowed, with a penalty to minimize crossings;
            // entering a cell that already has a same-direction foreign wire is heavily penalized.
            let same_dir_foreign = match ndir {
                Dir::Horiz => foreign_horiz.contains(&next),
                Dir::Vert => foreign_vert.contains(&next),
                Dir::None => false,
            };
            let perp_foreign = match ndir {
                Dir::Horiz => foreign_vert.contains(&next),
                Dir::Vert => foreign_horiz.contains(&next),
                Dir::None => false,
            };
            if same_dir_foreign && next != goal {
                step += 250;
            } else if perp_foreign {
                step += 55;
            }

            let ng = cur.g + step;
            let state = (next, ndir);
            if ng < *g_score.get(&state).unwrap_or(&i32::MAX) {
                g_score.insert(state, ng);
                came_from.insert(state, (cur.pt, cur.dir));
                let h = ((next.0 - goal.0).abs() + (next.1 - goal.1).abs()) * 10;
                open.push(OpenNode {
                    f: ng + h,
                    g: ng,
                    pt: next,
                    dir: ndir,
                });
            }
        }
    }

    if let Some(mut state) = best_goal_state {
        let mut rev = vec![state.0];
        while let Some(&prev) = came_from.get(&state) {
            rev.push(prev.0);
            state = prev;
        }
        rev.reverse();
        rev
    } else {
        // Fallback clean L-bend if search budget exceeded
        let mid = GridPt(goal.0, start.1);
        vec![start, mid, goal]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_nets_never_overlap_collinearly() {
        let net_a = Uuid::new_v4();
        let net_b = Uuid::new_v4();
        let nets = vec![
            (
                net_a,
                "U1A_IN_P".to_string(),
                vec![
                    RoutePin { wx: 100.0, wy: 100.0, dir_x: -1.0, dir_y: 0.0, is_test_point: false },
                    RoutePin { wx: 40.0, wy: 180.0, dir_x: 1.0, dir_y: 0.0, is_test_point: false },
                ],
            ),
            (
                net_b,
                "U1A_IN_N".to_string(),
                vec![
                    RoutePin { wx: 100.0, wy: 120.0, dir_x: -1.0, dir_y: 0.0, is_test_point: false },
                    RoutePin { wx: 40.0, wy: 200.0, dir_x: 1.0, dir_y: 0.0, is_test_point: false },
                ],
            ),
        ];
        let routed = route_signal_nets(&nets, &[]);
        assert_eq!(routed.len(), 2);

        // Collect normalized grid edges per net and assert zero shared collinear edges.
        let mut seen: HashSet<((i32, i32), (i32, i32))> = HashSet::new();
        for rnet in &routed {
            let mut net_edges: HashSet<((i32, i32), (i32, i32))> = HashSet::new();
            for &((x0, y0), (x1, y1)) in &rnet.segments {
                let a = (x0.round() as i32, y0.round() as i32);
                let b = (x1.round() as i32, y1.round() as i32);
                let key = if a < b { (a, b) } else { (b, a) };
                net_edges.insert(key);
            }
            for e in net_edges {
                assert!(
                    seen.insert(e),
                    "collinear wire overlap detected on segment {:?}",
                    e
                );
            }
        }
    }
}
