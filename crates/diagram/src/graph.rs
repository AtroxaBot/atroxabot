//! Lays out a graph in layers, as flowcharts are drawn: every node in a row (or a column) after
//! the nodes that lead to it, rows ordered so that few lines cross, nodes moved under what they
//! are joined to so that lines run straight, and each line led around the nodes between its
//! ends. Nodes may be gathered in groups, and groups in groups: a group is laid out by itself and
//! then stands in its parent as one box.
//!
//! Whoever asks only says how large each node is and what joins what; what a node looks like is
//! theirs to draw into the box they get back.

use std::collections::HashSet;

use crate::scene::{Point, Rect, Scene};

/// Which way a graph flows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    /// From the top down.
    #[default]
    Down,
    /// From the bottom up.
    Up,
    /// From left to right.
    Right,
    /// From right to left.
    Left,
}

impl Direction {
    /// The direction a word names (`TB` or `TD`, `BT`, `LR`, `RL`).
    #[must_use]
    pub fn named(word: &str) -> Option<Self> {
        Some(match word.trim().trim_end_matches(';') {
            "TB" | "TD" => Self::Down,
            "BT" => Self::Up,
            "LR" => Self::Right,
            "RL" => Self::Left,
            _ => return None,
        })
    }

    /// Whether its layers stand side by side (it flows sideways).
    fn sideways(self) -> bool {
        matches!(self, Self::Right | Self::Left)
    }

    /// Whether it flows against the reading direction of its axis.
    fn backwards(self) -> bool {
        matches!(self, Self::Up | Self::Left)
    }
}

/// A node: how much room it needs, and the group it is in.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Node {
    /// Width and height.
    pub size: (f32, f32),
    /// The group it is in, by its place in [`Graph::groups`].
    pub group: Option<usize>,
    /// Its sides come to a point (a diamond, a circle): every line meets it in the middle of
    /// its side. The lines that meet a side of any other node stand beside each other on it.
    pub pointed: bool,
}

/// A group of nodes and of other groups.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Group {
    /// The group it is in.
    pub parent: Option<usize>,
    /// Room for its caption over what it holds: width and height, or zeros for none.
    pub label: (f32, f32),
    /// The way it flows inside, where that is not the graph's.
    pub direction: Option<Direction>,
}

/// What a line ends at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// A node, by its place in [`Graph::nodes`].
    Node(usize),
    /// A group as a whole, by its place in [`Graph::groups`].
    Group(usize),
}

/// A line from one node or group to another.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    /// Where it leaves.
    pub from: End,
    /// Where it arrives.
    pub to: End,
    /// Room for the words on it: width and height, or zeros for none.
    pub label: (f32, f32),
    /// How many layers it spans at least: 1, or more for a line drawn longer.
    pub span: u32,
}

/// A graph to lay out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Graph {
    /// The way it flows.
    pub direction: Direction,
    /// Its nodes.
    pub nodes: Vec<Node>,
    /// Its groups.
    pub groups: Vec<Group>,
    /// Its lines.
    pub edges: Vec<Edge>,
}

/// Where a line runs.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Route {
    /// The points it runs through, from the edge of what it leaves to the edge of what it
    /// arrives at; its bends are already cut into short stretches.
    pub points: Vec<Point>,
    /// The middle of the words on it.
    pub label: Point,
}

/// A graph laid out: everything has a place, from the top left of a box of `width` by `height`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Placed {
    /// How wide all of it is.
    pub width: f32,
    /// How tall all of it is.
    pub height: f32,
    /// Each node's box, as [`Graph::nodes`] has them.
    pub nodes: Vec<Rect>,
    /// Each group's box, caption included, as [`Graph::groups`] has them.
    pub groups: Vec<Rect>,
    /// Each line's way, as [`Graph::edges`] has them.
    pub edges: Vec<Route>,
}

/// Between two nodes of a layer.
const NODE_GAP: f32 = 30.0;
/// Between a line that passes through a layer and what is beside it.
const THREAD_GAP: f32 = 16.0;
/// Between two layers.
const LAYER_GAP: f32 = 44.0;
/// Around what a group holds.
pub const GROUP_PAD: f32 = 20.0;
/// How far inside a group's edge a line runs that goes around what the group holds.
const LANE: f32 = 6.0;
/// How far a line runs straight from the node it leaves or arrives at, before it bends: an
/// arrowhead stands on a straight stretch.
const STUB: f32 = 8.0;
/// Room between two layers for the links to bend in, where they have far to go across: at
/// least so much, more by this share of the farthest way, and never more than the last.
const BEND: (f32, f32, f32) = (14.0, 0.25, 64.0);
/// Between a group's caption and what it holds.
const CAPTION_GAP: f32 = 12.0;
/// How far a line from a node to itself swings out.
const LOOP: f32 = 26.0;
/// Between two lines that meet the same side of a node.
const PORT_GAP: f32 = 12.0;
/// Lines that would stand closer together than this on a side all meet in its middle instead:
/// a fan reads better than a bundle.
const PORT_LEAST: f32 = 5.0;
/// How far from a node's corners lines stay.
const PORT_INSET: f32 = 10.0;
/// With more cells than this, neighbours in a layer are no longer tried the other way around.
const SWAPPED: usize = 2000;
/// How often the layers are put in order again, each time by the layer before or after.
const SWEEPS: usize = 24;
/// More layers than this are never spanned by one line, whatever it asks.
const LONGEST: u32 = 8;
/// How many layers the links of one container are led through between their ends, all told: what
/// is set out stays quick however long the lines of a diagram are. A link past that runs straight.
const PASSED: usize = 3000;

/// A node or a group, as something to place in its container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Node(usize),
    Group(usize),
}

/// Something to lay out in layers. Sizes are across the flow, then along it.
struct Thing {
    size: (f32, f32),
    /// How much of its side the lines that meet it may spread over: nothing where they all meet
    /// in its middle.
    side: f32,
}

/// A link between two things of one container, for the layering.
struct Link {
    from: usize,
    to: usize,
    span: u32,
    /// Room for its words: across the flow, then along it.
    label: (f32, f32),
}

/// What the layering made of one container. Sizes and places are across the flow, then along it.
struct Layered {
    /// The middle of each thing.
    centers: Vec<(f32, f32)>,
    /// For each link, the points it passes between its ends, from its `from` to its `to`.
    paths: Vec<Vec<(f32, f32)>>,
    /// For each link, the middle of its words, if it has room for some.
    labels: Vec<Option<(f32, f32)>>,
    /// For each link, whether it runs against the flow (it closed a cycle).
    against: Vec<bool>,
    /// For each link, how far across the flow from the middle of its `from` it leaves, and from
    /// the middle of its `to` it arrives.
    ports: Vec<(f32, f32)>,
    /// How much room all of it takes.
    extent: (f32, f32),
}

/// A place in a layer: a thing of the container, or where a link passes through.
struct Cell {
    layer: usize,
    size: (f32, f32),
    /// A thing of the container (not a link passing through).
    real: bool,
    /// The cells it is joined to in the layer before.
    before: Vec<usize>,
    /// The cells it is joined to in the layer after.
    after: Vec<usize>,
    /// Its place in its layer, counted from 0.
    index: usize,
    /// Its middle, across the flow.
    at: f32,
}

/// Lays `things` out in layers joined by `links`.
fn layered(things: &[Thing], links: &[Link]) -> Layered {
    let count = things.len();
    let against = cycles(count, links);
    let ends = |link: usize| {
        let Link { from, to, .. } = links[link];
        if against[link] { (to, from) } else { (from, to) }
    };
    // With words on a link there is a layer between any two for them to stand in.
    let unit = if links.iter().any(|link| link.label.0 > 0.0) { 2 } else { 1 };
    let length = |link: usize| (links[link].span.clamp(1, LONGEST) * unit) as usize;
    let layer_of = layers_of(count, links.len(), &ends, &length);

    let cell = |layer: usize, size: (f32, f32), real: bool| Cell {
        layer,
        size,
        real,
        before: Vec::new(),
        after: Vec::new(),
        index: 0,
        at: 0.0,
    };
    let mut cells: Vec<Cell> = (0..count).map(|thing| cell(layer_of[thing], things[thing].size, true)).collect();
    // A link that spans more than one layer passes through each between as a cell of its own.
    let mut chains: Vec<Vec<usize>> = Vec::with_capacity(links.len());
    let mut worded: Vec<Option<usize>> = vec![None; links.len()];
    let led = led(links.len(), |link| {
        let (from, to) = ends(link);
        layer_of[to].saturating_sub(layer_of[from] + 1)
    });
    for (link, wanted) in links.iter().enumerate() {
        let (from, to) = ends(link);
        let (first, last) = (layer_of[from], layer_of[to]);
        if !led[link] {
            chains.push(vec![from, to]);
            continue;
        }
        // Its words stand right after where it starts: a way out of a choice is read there.
        let words_in = if against[link] { last.saturating_sub(1) } else { first + 1 };
        let mut chain = vec![from];
        for layer in first + 1..last {
            let words = layer == words_in && wanted.label.0 > 0.0;
            cells.push(cell(layer, if words { wanted.label } else { (0.0, 0.0) }, false));
            if words {
                worded[link] = Some(cells.len() - 1);
            }
            chain.push(cells.len() - 1);
        }
        chain.push(to);
        for pair in chain.windows(2) {
            cells[pair[0]].after.push(pair[1]);
            cells[pair[1]].before.push(pair[0]);
        }
        chains.push(chain);
    }

    let depth = cells.iter().map(|cell| cell.layer + 1).max().unwrap_or(0);
    let mut rows: Vec<Vec<usize>> = vec![Vec::new(); depth];
    for (id, cell) in cells.iter().enumerate() {
        rows[cell.layer].push(id);
    }
    order(&mut rows, &mut cells);
    spread(&rows, &mut cells);

    // Along the flow: each layer as deep as its deepest cell, and after it room for the links to
    // bend in, more where one has far to go across.
    let mut tops = Vec::with_capacity(depth);
    let (mut along, mut gap) = (0.0, 0.0);
    for row in &rows {
        let deep = row.iter().map(|&id| cells[id].size.1).fold(0.0, f32::max);
        let reach = row.iter().flat_map(|&id| cells[id].after.iter().map(move |&next| (id, next)));
        let farthest = reach.map(|(id, next)| (cells[next].at - cells[id].at).abs()).fold(0.0, f32::max);
        tops.push((along, deep));
        gap = (LAYER_GAP / unit as f32).max((BEND.0 + BEND.1 * farthest).min(BEND.2)).round();
        along += deep + gap;
    }
    let low = cells.iter().map(|cell| cell.at - cell.size.0 * 0.5).fold(f32::MAX, f32::min);
    let high = cells.iter().map(|cell| cell.at + cell.size.0 * 0.5).fold(f32::MIN, f32::max);
    let low = if cells.is_empty() { 0.0 } else { low };
    let middle = |id: usize| {
        let (top, deep) = tops[cells[id].layer];
        (cells[id].at - low, top + deep * 0.5)
    };
    // A link bends between the layers only: through a layer that holds things it runs straight,
    // from one side of the layer to the other, so that it never cuts a corner of what is beside it.
    let solid: Vec<bool> = rows.iter().map(|row| row.iter().any(|&id| cells[id].real)).collect();
    let passage = |id: usize| {
        let (across, mid) = middle(id);
        let deep = if solid[cells[id].layer] { tops[cells[id].layer].1 } else { cells[id].size.1 };
        let ends = if deep > 0.0 { vec![mid - deep * 0.5, mid + deep * 0.5] } else { vec![mid] };
        ends.into_iter().map(move |along| (across, along))
    };
    let paths = chains
        .iter()
        .enumerate()
        .map(|(link, chain)| {
            let mut inner: Vec<(f32, f32)> = chain[1..chain.len() - 1].iter().flat_map(|&id| passage(id)).collect();
            if against[link] {
                inner.reverse();
            }
            inner
        })
        .collect();
    let ports = ports(&chains, &cells, things);
    Layered {
        centers: (0..count).map(middle).collect(),
        paths,
        labels: worded.iter().map(|cell| cell.map(middle)).collect(),
        ports: ports
            .iter()
            .zip(&against)
            .map(|(&(first, last), &against)| if against { (last, first) } else { (first, last) })
            .collect(),
        against,
        extent: (if cells.is_empty() { 0.0 } else { high - low }, (along - gap).max(0.0)),
    }
}

/// Which of `count` links are led through the layers between their ends, each passing as many as
/// `passes` says: the shortest first, for as long as all of them pass [`PASSED`] at most.
fn led(count: usize, passes: impl Fn(usize) -> usize) -> Vec<bool> {
    let mut shortest: Vec<usize> = (0..count).collect();
    shortest.sort_by_key(|&link| passes(link));
    let mut led = vec![false; count];
    let mut total = 0;
    for link in shortest {
        total += passes(link);
        if total > PASSED {
            break;
        }
        led[link] = true;
    }
    led
}

/// For each chain of cells a link runs through, how far from the middle of the first's side it
/// leaves and of the last's side it arrives: the links that meet a side stand beside each other
/// on it, in the order of where they come from, so that none crosses another there and two
/// between the same things run side by side.
fn ports(chains: &[Vec<usize>], cells: &[Cell], things: &[Thing]) -> Vec<(f32, f32)> {
    let mut found = vec![(0.0, 0.0); chains.len()];
    // For each thing, the links on the side it is left by and on the side it is arrived at: where
    // each comes from (its place, then its number in its layer), and which it is.
    let mut sides: Vec<[Vec<(f32, usize, usize)>; 2]> = things.iter().map(|_| [Vec::new(), Vec::new()]).collect();
    for (link, chain) in chains.iter().enumerate() {
        let [first, next, ..] = chain[..] else { continue };
        let [.., prior, last] = chain[..] else { continue };
        sides[first][0].push((cells[next].at, cells[next].index, link));
        sides[last][1].push((cells[prior].at, cells[prior].index, link));
    }
    for (thing, both) in sides.iter_mut().enumerate() {
        let side = things[thing].side.max(0.0);
        for (arriving, joined) in both.iter_mut().enumerate() {
            if joined.len() < 2 {
                continue;
            }
            joined.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
            let last = (joined.len() - 1) as f32;
            let gap = Some(PORT_GAP.min(side / last)).filter(|gap| *gap >= PORT_LEAST).unwrap_or(0.0);
            // A link that runs straight keeps doing so: the others stand beside it.
            let straight = |entry: &(f32, usize, usize)| (entry.0 - cells[thing].at).abs() < 0.5;
            let middle = match (joined.iter().position(straight), joined.iter().rposition(straight)) {
                (Some(first), Some(last)) => (first + last) as f32 * 0.5,
                _ => last * 0.5,
            };
            // All of them on the side: moved over as far as that takes.
            let (low, high) = (-middle * gap, (last - middle) * gap);
            let shift = (side * 0.5 - high).min(0.0) + (-side * 0.5 - low).max(0.0);
            for (place, &(_, _, link)) in joined.iter().enumerate() {
                let offset = ((place as f32 - middle) * gap + shift).round();
                if arriving == 0 {
                    found[link].0 = offset;
                } else {
                    found[link].1 = offset;
                }
            }
        }
    }
    found
}

/// Which links run against the flow: those that would close a cycle, found by walking the
/// links from each thing in turn.
fn cycles(count: usize, links: &[Link]) -> Vec<bool> {
    let mut leaving: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (link, Link { from, .. }) in links.iter().enumerate() {
        leaving[*from].push(link);
    }
    let mut against = vec![false; links.len()];
    // 0: not seen, 1: being walked, 2: done.
    let mut state = vec![0_u8; count];
    for start in 0..count {
        if state[start] != 0 {
            continue;
        }
        state[start] = 1;
        let mut walk = vec![(start, 0_usize)];
        while let Some((thing, next)) = walk.last_mut() {
            let Some(&link) = leaving[*thing].get(*next) else {
                state[*thing] = 2;
                walk.pop();
                continue;
            };
            *next += 1;
            let to = links[link].to;
            match state[to] {
                0 => {
                    state[to] = 1;
                    walk.push((to, 0));
                }
                1 => against[link] = true,
                _ => {}
            }
        }
    }
    against
}

/// The layer of each thing: as far from the start as its longest way there, and a thing that
/// only leads on right before what it leads to.
fn layers_of(
    count: usize,
    links: usize,
    ends: &dyn Fn(usize) -> (usize, usize),
    length: &dyn Fn(usize) -> usize,
) -> Vec<usize> {
    let mut leaving: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut arriving = vec![0_usize; count];
    for link in 0..links {
        let (from, to) = ends(link);
        leaving[from].push(link);
        arriving[to] += 1;
    }
    let mut waiting = arriving.clone();
    let mut ready: Vec<usize> = (0..count).filter(|&thing| waiting[thing] == 0).collect();
    let mut layer = vec![0_usize; count];
    let mut next = 0;
    while let Some(&thing) = ready.get(next) {
        next += 1;
        for &link in &leaving[thing] {
            let to = ends(link).1;
            layer[to] = layer[to].max(layer[thing] + length(link));
            waiting[to] -= 1;
            if waiting[to] == 0 {
                ready.push(to);
            }
        }
    }
    for thing in 0..count {
        if arriving[thing] == 0 && !leaving[thing].is_empty() {
            let nearest = leaving[thing].iter().map(|&link| layer[ends(link).1].saturating_sub(length(link))).min();
            layer[thing] = nearest.unwrap_or(0);
        }
    }
    layer
}

/// Puts each layer in the order that crosses the fewest links: every layer is sorted by where
/// its cells' neighbours stand in the layer before, then in the layer after, again and again,
/// and the best order seen is kept; then neighbours in a layer change places wherever that
/// uncrosses more.
fn order(rows: &mut [Vec<usize>], cells: &mut [Cell]) {
    let number = |rows: &[Vec<usize>], cells: &mut [Cell]| {
        for row in rows {
            for (index, &id) in row.iter().enumerate() {
                cells[id].index = index;
            }
        }
    };
    // To begin with, each layer as a walk from the first layer's things reaches it: what is
    // joined starts near each other.
    let mut seen = vec![false; cells.len()];
    let mut fresh: Vec<Vec<usize>> = vec![Vec::new(); rows.len()];
    for &start in rows.iter().flatten() {
        let mut walk = vec![start];
        while let Some(id) = walk.pop() {
            if std::mem::replace(&mut seen[id], true) {
                continue;
            }
            fresh[cells[id].layer].push(id);
            walk.extend(cells[id].after.iter().rev().copied().filter(|&next| !seen[next]));
        }
    }
    rows.clone_from_slice(&fresh);
    number(rows, cells);
    let mut best = (crossings(rows, cells), rows.to_vec());
    for sweep in 0..SWEEPS {
        if best.0 == 0 {
            break;
        }
        let down = sweep % 2 == 0;
        let walk: Box<dyn Iterator<Item = usize>> =
            if down { Box::new(1..rows.len()) } else { Box::new((0..rows.len().saturating_sub(1)).rev()) };
        for row in walk {
            let mut keyed: Vec<(f32, usize)> = rows[row]
                .iter()
                .map(|&id| {
                    let joined = if down { &cells[id].before } else { &cells[id].after };
                    let sum: f32 = joined.iter().map(|&other| cells[other].index as f32).sum();
                    // What is joined to nothing there stays where it is.
                    let key = if joined.is_empty() { cells[id].index as f32 } else { sum / joined.len() as f32 };
                    (key, id)
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (index, (_, id)) in keyed.iter().enumerate() {
                rows[row][index] = *id;
                cells[*id].index = index;
            }
        }
        let crossed = crossings(rows, cells);
        if crossed < best.0 {
            best = (crossed, rows.to_vec());
        }
    }
    rows.clone_from_slice(&best.1);
    number(rows, cells);
    if best.0 > 0 && cells.len() <= SWAPPED {
        swap(rows, cells);
    }
}

/// Lets two neighbours in a layer change places wherever fewer links cross for it, until none
/// does (or it has been tried often enough).
fn swap(rows: &mut [Vec<usize>], cells: &mut [Cell]) {
    // How often the links of `left` cross those of `right`, standing in that order.
    let crossed = |cells: &[Cell], left: usize, right: usize| {
        let count = |a: &[usize], b: &[usize]| {
            a.iter().map(|&a| b.iter().filter(|&&b| cells[b].index < cells[a].index).count()).sum::<usize>()
        };
        count(&cells[left].before, &cells[right].before) + count(&cells[left].after, &cells[right].after)
    };
    for _ in 0..SWEEPS {
        let mut better = false;
        for row in rows.iter_mut() {
            for place in 1..row.len() {
                let (left, right) = (row[place - 1], row[place]);
                if crossed(cells, right, left) < crossed(cells, left, right) {
                    row.swap(place - 1, place);
                    (cells[left].index, cells[right].index) = (place, place - 1);
                    better = true;
                }
            }
        }
        if !better {
            break;
        }
    }
}

/// How many pairs of links cross between neighbouring layers.
fn crossings(rows: &[Vec<usize>], cells: &[Cell]) -> usize {
    let mut crossed = 0;
    for row in rows {
        // Each link by where it leaves and where it arrives; sorted by the first, every pair
        // out of order in the second crosses.
        let mut ends: Vec<(usize, usize)> = row
            .iter()
            .flat_map(|&id| cells[id].after.iter().map(move |&other| (cells[id].index, cells[other].index)))
            .collect();
        ends.sort_unstable();
        let widest = ends.iter().map(|end| end.1 + 1).max().unwrap_or(0);
        // A tree that counts how many of the links so far arrive at or after a place.
        let mut tree = vec![0_usize; widest + 1];
        for (seen, &(_, arrives)) in ends.iter().enumerate() {
            let mut at = arrives + 1;
            let mut upto = 0;
            while at > 0 {
                upto += tree[at];
                at -= at & at.wrapping_neg();
            }
            crossed += seen - upto;
            let mut at = arrives + 1;
            while at <= widest {
                tree[at] += 1;
                at += at & at.wrapping_neg();
            }
        }
    }
    crossed
}

/// Gives every cell its place across the flow, the way Brandes and Köpf do. Cells are joined
/// into upright runs, each with the middle one of its neighbours a layer on (a link that passes
/// through several layers is one run, so it runs straight); the runs are packed side by side;
/// and that is done four times, from the first layer and from the last, packing to the left
/// and to the right. A cell lands between the places those four give it, which puts it over the
/// middle of what it is joined to.
fn spread(rows: &[Vec<usize>], cells: &mut [Cell]) {
    if cells.is_empty() {
        return;
    }
    let crossed = crossed_runs(rows, cells);
    let mut found: Vec<Vec<f32>> = Vec::with_capacity(4);
    for (forward, leftward) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut walk: Vec<Vec<usize>> = rows.to_vec();
        if !forward {
            walk.reverse();
        }
        if !leftward {
            for row in &mut walk {
                row.reverse();
            }
        }
        let root = runs(&walk, cells, &crossed, forward);
        let mut at = packed(&walk, cells, &root);
        if !leftward {
            for at in &mut at {
                *at = -*at;
            }
        }
        found.push(at);
    }
    // The four are laid over each other at the narrowest of them: those packed to the left by
    // their left edge, the others by their right.
    let edges = |at: &[f32]| {
        let low = cells.iter().zip(at).map(|(cell, at)| at - cell.size.0 * 0.5).fold(f32::MAX, f32::min);
        let high = cells.iter().zip(at).map(|(cell, at)| at + cell.size.0 * 0.5).fold(f32::MIN, f32::max);
        (low, high)
    };
    let spans: Vec<(f32, f32)> = found.iter().map(|at| edges(at)).collect();
    let narrowest = spans.iter().copied().min_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0))).unwrap_or_default();
    for (pass, at) in found.iter_mut().enumerate() {
        let shift = if pass % 2 == 0 { narrowest.0 - spans[pass].0 } else { narrowest.1 - spans[pass].1 };
        for at in at.iter_mut() {
            *at += shift;
        }
    }
    for (id, cell) in cells.iter_mut().enumerate() {
        let mut four = [found[0][id], found[1][id], found[2][id], found[3][id]];
        four.sort_by(f32::total_cmp);
        // On a whole pixel: sizes are even ([`clean`]), so every edge is on one too.
        cell.at = f32::midpoint(four[1], four[2]).round();
    }
}

/// Two cells, as a pair that says the same whichever comes first.
fn pair(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

/// The links between two things that cross a link passing through both layers: such a link
/// goes first, so these are never made part of a run.
fn crossed_runs(rows: &[Vec<usize>], cells: &[Cell]) -> HashSet<(usize, usize)> {
    let mut found = HashSet::new();
    for two in rows.windows(2) {
        let (prior, row) = (&two[0], &two[1]);
        // Between two passing links, every link must start between them too.
        let (mut low, mut scanned) = (0, 0);
        for (place, &id) in row.iter().enumerate() {
            let passing =
                if cells[id].real { None } else { cells[id].before.iter().copied().find(|&other| !cells[other].real) };
            if passing.is_none() && place + 1 < row.len() {
                continue;
            }
            let high = passing.map_or(prior.len(), |other| cells[other].index);
            for &cell in &row[scanned..=place] {
                for &other in &cells[cell].before {
                    let at = cells[other].index;
                    if (at < low || at > high) && (cells[other].real || cells[cell].real) {
                        found.insert(pair(other, cell));
                    }
                }
            }
            (low, scanned) = (high, place + 1);
        }
    }
    found
}

/// Joins the cells into upright runs: walking the layers of `walk`, each cell joins the run of
/// the middle one of its neighbours in the layer walked before (of the two in the middle, the
/// first that is free), unless that would cross a run already made. Returns, for each cell, the
/// cell its run starts with.
fn runs(walk: &[Vec<usize>], cells: &[Cell], crossed: &HashSet<(usize, usize)>, forward: bool) -> Vec<usize> {
    let mut root: Vec<usize> = (0..cells.len()).collect();
    let mut place = vec![0_usize; cells.len()];
    for row in walk {
        for (index, &id) in row.iter().enumerate() {
            place[id] = index;
        }
    }
    for row in walk {
        // The place of the last neighbour a cell of this layer joined: the next joins one further on.
        let mut last: Option<usize> = None;
        for &cell in row {
            let mut near = if forward { cells[cell].before.clone() } else { cells[cell].after.clone() };
            if near.is_empty() {
                continue;
            }
            near.sort_unstable_by_key(|&other| place[other]);
            near.dedup();
            for pick in [(near.len() - 1) / 2, near.len() / 2] {
                let other = near[pick];
                if root[cell] == cell
                    && last.is_none_or(|last| last < place[other])
                    && !crossed.contains(&pair(cell, other))
                {
                    root[cell] = root[other];
                    last = Some(place[other]);
                }
            }
        }
    }
    root
}

/// Packs the runs side by side, as far towards the start of each layer of `walk` as the room
/// between neighbours allows, and then each as near to the run after it as it may come: no room
/// is left that nothing needs. Returns each cell's place.
fn packed(walk: &[Vec<usize>], cells: &[Cell], root: &[usize]) -> Vec<f32> {
    let count = cells.len();
    // For each run, the runs right before it in some layer and right after it, each with the
    // room there has to be between their middles.
    let mut prior: Vec<Vec<(usize, f32)>> = vec![Vec::new(); count];
    let mut later: Vec<Vec<(usize, f32)>> = vec![Vec::new(); count];
    for row in walk {
        for two in row.windows(2) {
            let gap = if cells[two[0]].real && cells[two[1]].real { NODE_GAP } else { THREAD_GAP };
            let apart = f32::midpoint(cells[two[0]].size.0, cells[two[1]].size.0) + gap;
            prior[root[two[1]]].push((root[two[0]], apart));
            later[root[two[0]]].push((root[two[1]], apart));
        }
    }
    let mut at = vec![0.0_f32; count];
    in_turn(&prior, |run| at[run] = prior[run].iter().map(|&(other, room)| at[other] + room).fold(0.0, f32::max));
    in_turn(&later, |run| {
        let most = later[run].iter().map(|&(other, room)| at[other] - room).fold(f32::INFINITY, f32::min);
        if most.is_finite() {
            at[run] = at[run].max(most);
        }
    });
    (0..count).map(|id| at[root[id]]).collect()
}

/// Calls `settle` for everything, each after all it waits for (`first`).
fn in_turn(first: &[Vec<(usize, f32)>], mut settle: impl FnMut(usize)) {
    // 0: not seen, 1: waiting, 2: settled.
    let mut state = vec![0_u8; first.len()];
    for start in 0..first.len() {
        if state[start] != 0 {
            continue;
        }
        state[start] = 1;
        let mut walk = vec![(start, 0_usize)];
        while let Some(&mut (thing, ref mut next)) = walk.last_mut() {
            if let Some(&(other, _)) = first[thing].get(*next) {
                *next += 1;
                if state[other] == 0 {
                    state[other] = 1;
                    walk.push((other, 0));
                }
            } else {
                settle(thing);
                state[thing] = 2;
                walk.pop();
            }
        }
    }
}

impl Graph {
    /// Lays the graph out. Never fails: what names a node or a group that is not there is
    /// left out, and a group that would hold itself is taken to be in none.
    #[must_use]
    pub fn place(&self) -> Placed {
        let parents = self.parents();
        let group_of = |node: usize| self.nodes[node].group.filter(|group| *group < self.groups.len());
        let depth_of = |mut group: usize| {
            let mut depth = 1;
            while let Some(parent) = parents[group] {
                (group, depth) = (parent, depth + 1);
            }
            depth
        };
        // The containers, the innermost first: `None` is the graph itself.
        let mut containers: Vec<Option<usize>> = (0..self.groups.len()).map(Some).collect();
        containers.sort_by_key(|group| std::cmp::Reverse(group.map_or(0, depth_of)));
        containers.push(None);

        // What a line is led between, and in which container: the innermost that holds both ends.
        let up = |end: End| {
            let mut chain = Vec::new();
            let (mut slot, mut container) = match end {
                End::Node(node) if node < self.nodes.len() => (Slot::Node(node), group_of(node)),
                End::Group(group) if group < self.groups.len() => (Slot::Group(group), parents[group]),
                _ => return chain,
            };
            loop {
                chain.push((container, slot));
                let Some(group) = container else { break };
                (slot, container) = (Slot::Group(group), parents[group]);
            }
            chain
        };
        let led: Vec<Option<(Option<usize>, Slot, Slot)>> = self
            .edges
            .iter()
            .map(|edge| {
                let (from, to) = (up(edge.from), up(edge.to));
                let shared = from.iter().find_map(|&(container, slot)| {
                    to.iter().find(|(other, _)| *other == container).map(|&(_, there)| (container, slot, there))
                });
                shared.filter(|(_, from, to)| from != to)
            })
            .collect();
        // The room for the words of the lines from a node back to itself; `None` where it has no such line.
        let mut loops: Vec<Option<(f32, f32)>> = vec![None; self.nodes.len()];
        for edge in self.edges.iter().filter(|edge| edge.from == edge.to) {
            if let End::Node(node) = edge.from
                && let Some(room) = loops.get_mut(node)
            {
                let (label, known) = (clean(edge.label), room.unwrap_or_default());
                *room = Some((label.0.max(known.0), label.1.max(known.1)));
            }
        }

        let mut outer = vec![(0.0_f32, 0.0_f32); self.groups.len()];
        let mut inner = vec![Point::default(); self.groups.len()];
        // Where each thing stands in its container, and where each line passes in its own.
        let mut local_nodes = vec![Rect::default(); self.nodes.len()];
        let mut local_groups = vec![Rect::default(); self.groups.len()];
        let mut passes: Vec<Pass> = vec![Pass::default(); self.edges.len()];
        let mut whole = (0.0, 0.0);
        for &container in &containers {
            let direction = container.and_then(|group| self.groups[group].direction).unwrap_or(self.direction);
            let turned = |(w, h): (f32, f32)| if direction.sideways() { (h, w) } else { (w, h) };
            let mut slots: Vec<Slot> =
                (0..self.nodes.len()).filter(|&node| group_of(node) == container).map(Slot::Node).collect();
            slots.extend(
                (0..self.groups.len())
                    .filter(|&group| Some(group) != container && parents[group] == container)
                    .map(Slot::Group),
            );
            let things: Vec<Thing> = slots
                .iter()
                .map(|slot| match *slot {
                    Slot::Node(node) => {
                        let (across, along) = turned(clean(self.nodes[node].size));
                        let side = if self.nodes[node].pointed { 0.0 } else { across - 2.0 * PORT_INSET };
                        // Beside it, on either side, there is room for what leads back to it.
                        let label = loops[node].map(turned);
                        let beside = label.map_or(0.0, |label| 2.0 * (LOOP + label.0));
                        Thing { size: (across + beside, along.max(label.unwrap_or_default().1)), side }
                    }
                    Slot::Group(group) => {
                        let size = turned(outer[group]);
                        Thing { size, side: size.0 - 2.0 * GROUP_PAD }
                    }
                })
                .collect();
            let place_of = |slot: Slot| slots.iter().position(|other| *other == slot);
            let mut here = Vec::new();
            let mut links = Vec::new();
            for (edge, led) in led.iter().enumerate() {
                let Some((_, from, to)) = led.filter(|led| led.0 == container) else { continue };
                let (Some(from), Some(to)) = (place_of(from), place_of(to)) else { continue };
                here.push(edge);
                links.push(Link {
                    from,
                    to,
                    span: self.edges[edge].span,
                    label: turned(clean(self.edges[edge].label)),
                });
            }
            let laid = layered(&things, &links);
            // From across and along the flow to left and top.
            let point = |(across, along): (f32, f32)| {
                let along = if direction.backwards() { laid.extent.1 - along } else { along };
                if direction.sideways() { Point::new(along, across) } else { Point::new(across, along) }
            };
            for (slot, center) in slots.iter().zip(&laid.centers) {
                match *slot {
                    Slot::Node(node) => local_nodes[node] = Rect::around(point(*center), clean(self.nodes[node].size)),
                    Slot::Group(group) => local_groups[group] = Rect::around(point(*center), outer[group]),
                }
            }
            for (link, &edge) in here.iter().enumerate() {
                passes[edge] = Pass {
                    path: laid.paths[link].iter().map(|&at| point(at)).collect(),
                    label: laid.labels[link].map(point),
                    against: laid.against[link],
                    ports: laid.ports[link],
                };
            }
            let content = if direction.sideways() { (laid.extent.1, laid.extent.0) } else { laid.extent };
            match container {
                Some(group) => {
                    let label = clean(self.groups[group].label);
                    let caption = if label.1 > 0.0 { label.1 + CAPTION_GAP } else { 0.0 };
                    let (width, height) =
                        clean((content.0.max(label.0) + 2.0 * GROUP_PAD, content.1 + caption + 2.0 * GROUP_PAD));
                    outer[group] = (width, height);
                    inner[group] = Point::new(((width - content.0) * 0.5).floor(), GROUP_PAD + caption);
                }
                None => whole = content,
            }
        }

        // From each container's own corner to the graph's, the outermost first.
        let mut origin = vec![Point::default(); self.groups.len()];
        let mut groups = vec![Rect::default(); self.groups.len()];
        for &container in containers.iter().rev() {
            let Some(group) = container else { continue };
            let base = parents[group].map_or(Point::default(), |parent| origin[parent]);
            groups[group] = local_groups[group].moved(base.x, base.y);
            origin[group] = Point::new(groups[group].x + inner[group].x, groups[group].y + inner[group].y);
        }
        let corner = |container: Option<usize>| container.map_or(Point::default(), |group| origin[group]);
        let nodes: Vec<Rect> = (0..self.nodes.len())
            .map(|node| {
                let base = corner(group_of(node));
                local_nodes[node].moved(base.x, base.y)
            })
            .collect();
        // Whether a node is somewhere in a group, and whether it is inside what a line ends at.
        let within = |node: usize, group: usize| {
            let mut at = group_of(node);
            while let Some(holder) = at {
                if holder == group {
                    return true;
                }
                at = parents[holder];
            }
            false
        };
        let inside = |node: usize, end: End| matches!(end, End::Group(group) if within(node, group));
        let box_of = |end: End| match end {
            End::Node(node) => nodes.get(node).copied(),
            End::Group(group) => groups.get(group).copied(),
        };
        let mut looped: Vec<End> = Vec::new();
        let edges = self
            .edges
            .iter()
            .enumerate()
            .map(|(edge, wanted)| {
                let (Some(from), Some(to)) = (box_of(wanted.from), box_of(wanted.to)) else { return Route::default() };
                if wanted.from == wanted.to {
                    let holder = match wanted.from {
                        End::Node(node) => group_of(node),
                        End::Group(group) => parents[group],
                    };
                    let direction = holder.and_then(|group| self.groups[group].direction).unwrap_or(self.direction);
                    looped.push(wanted.from);
                    let before = looped.iter().filter(|end| **end == wanted.from).count() - 1;
                    return around(from, direction, clean(wanted.label), before % 2 == 1);
                }
                let Some((container, left, reached)) = led[edge] else { return straight(from, to) };
                let direction = container.and_then(|group| self.groups[group].direction).unwrap_or(self.direction);
                let base = corner(container);
                let pass = &passes[edge];
                // From an end outward, the points the line runs through before the layers lead
                // it on. An end inside a group that was placed here as one box is left through
                // that box's edge, past whatever else the group holds.
                let meets = |end: End, rect: Rect, slot: Slot, leaving: bool, offset: f32| match slot {
                    Slot::Group(group) if end != End::Group(group) => {
                        let held = (0..nodes.len())
                            .filter(|&node| within(node, group) && End::Node(node) != end && !inside(node, end));
                        through(
                            rect,
                            groups[group],
                            &held.map(|node| nodes[node]).collect::<Vec<_>>(),
                            direction,
                            leaving,
                        )
                    }
                    _ => {
                        let at = port(rect, direction, leaving, offset);
                        let (dx, dy) = outward(direction, leaving);
                        vec![at, Point::new(at.x + dx * STUB, at.y + dy * STUB)]
                    }
                };
                let head = meets(wanted.from, from, left, !pass.against, pass.ports.0);
                let tail = meets(wanted.to, to, reached, pass.against, pass.ports.1);
                let (Some((&first, head)), Some((&last, tail))) = (head.split_last(), tail.split_last()) else {
                    return Route::default();
                };
                let mut chain = vec![first];
                chain.extend(pass.path.iter().map(|point| Point::new(point.x + base.x, point.y + base.y)));
                chain.push(last);
                let (mut head, mut tail) = (head.to_vec(), tail.to_vec());
                straighten(&mut chain, (&mut head, &mut tail), direction.sideways());
                let mut points = head;
                points.extend(bent(&chain, direction.sideways()));
                points.extend(tail.iter().rev());
                points.dedup();
                let label = pass.label.map_or_else(|| middle(&points), |at| Point::new(at.x + base.x, at.y + base.y));
                Route { points, label }
            })
            .collect();
        Placed { width: whole.0, height: whole.1, nodes, groups, edges }
    }

    /// The group each group is in, with what cannot be left out: a parent that is not there, and
    /// a group that would hold itself.
    fn parents(&self) -> Vec<Option<usize>> {
        let count = self.groups.len();
        let mut parents: Vec<Option<usize>> = self
            .groups
            .iter()
            .enumerate()
            .map(|(group, wanted)| wanted.parent.filter(|parent| *parent < count && *parent != group))
            .collect();
        for group in 0..count {
            let (mut at, mut steps) = (group, 0);
            while let Some(parent) = parents[at] {
                (at, steps) = (parent, steps + 1);
                if steps > count {
                    parents[group] = None;
                    break;
                }
            }
        }
        parents
    }
}

/// A size that can be laid out: no number that is none, nothing below zero or absurdly large,
/// and a whole, even number of pixels, so that a box around a whole middle has whole edges:
/// what is drawn on whole pixels is sharp, and what stands in a line is in it exactly.
fn clean((w, h): (f32, f32)) -> (f32, f32) {
    let one = |size: f32| if size.is_finite() { (size.clamp(0.0, 4000.0) * 0.5).ceil() * 2.0 } else { 0.0 };
    (one(w), one(h))
}

/// Where a line passes in the container it was led in.
#[derive(Debug, Clone, Default)]
struct Pass {
    /// The points between its ends.
    path: Vec<Point>,
    /// The middle of its words.
    label: Option<Point>,
    /// It runs against the flow.
    against: bool,
    /// How far from the middle of the sides it leaves and arrives.
    ports: (f32, f32),
}

/// Where a line meets `rect`: on the side the flow leaves it by (`leaving`) or on the side it
/// arrives at, `offset` from that side's middle.
fn port(rect: Rect, direction: Direction, leaving: bool, offset: f32) -> Point {
    let center = rect.center();
    // Leaving against the flow is arriving, as far as sides go.
    let far = leaving != direction.backwards();
    match (direction.sideways(), far) {
        (false, true) => Point::new(center.x + offset, rect.bottom()),
        (false, false) => Point::new(center.x + offset, rect.y),
        (true, true) => Point::new(rect.right(), center.y + offset),
        (true, false) => Point::new(rect.x, center.y + offset),
    }
}

/// The way the flow leaves `leaving` things by, or the way back from the side it arrives at.
fn outward(direction: Direction, leaving: bool) -> (f32, f32) {
    let far = if leaving == direction.backwards() { -1.0 } else { 1.0 };
    if direction.sideways() { (far, 0.0) } else { (0.0, far) }
}

/// How a line gets from `rect`, inside a group that stands in its layer as the box `frame`, to
/// that box's edge: the points from `rect` outward, the last of them on the edge. Straight out
/// along the flow where nothing of what the group `holds` stands in the way; else out of the
/// side of `rect`, and along the inside of the group's edge.
fn through(rect: Rect, frame: Rect, holds: &[Rect], direction: Direction, leaving: bool) -> Vec<Point> {
    let sideways = direction.sideways();
    // Across the flow, then along it.
    let point = |across: f32, along: f32| if sideways { Point::new(along, across) } else { Point::new(across, along) };
    let turned = |point: Point| if sideways { (point.y, point.x) } else { (point.x, point.y) };
    let clear = |a: Point, b: Point| {
        let lane = Rect::new(a.x.min(b.x), a.y.min(b.y), (a.x - b.x).abs(), (a.y - b.y).abs()).grown(3.0);
        holds.iter().all(|held| !held.overlaps(lane))
    };
    let at = port(rect, direction, leaving, 0.0);
    let (across, _) = turned(at);
    let (_, edge) = turned(port(frame, direction, leaving, 0.0));
    let straight = vec![at, point(across, edge)];
    if clear(straight[0], straight[1]) {
        return straight;
    }
    // Around: out of the side of the box that is nearer to the group's edge, if the way is free.
    let (low, high) = if sideways { (frame.y, frame.bottom()) } else { (frame.x, frame.right()) };
    let (near, far) = if sideways { (rect.y, rect.bottom()) } else { (rect.x, rect.right()) };
    let (_, level) = turned(rect.center());
    let mut sides = [(near, low + LANE), (far, high - LANE)];
    if high - far < near - low {
        sides.reverse();
    }
    for (side, lane) in sides {
        let (start, turn) = (point(side, level), point(lane, level));
        if (side - lane).abs() < STUB || !clear(start, turn) || !clear(turn, point(lane, edge)) {
            continue;
        }
        // A rounded corner from across the flow to along it.
        let round = ((side - lane).abs() - STUB).clamp(2.0, 8.0).min((edge - level).abs() * 0.5);
        let before = point(lane + round * (side - lane).signum(), level);
        let after = point(lane, level + round * (edge - level).signum());
        let mut points = vec![start];
        points.extend(Scene::curve(&[before, turn, turn, after]));
        points.push(point(lane, edge));
        return points;
    }
    straight
}

/// A smooth line through `points`: between any two it leaves and arrives along the flow, so
/// that it passes straight through every layer.
fn bent(points: &[Point], sideways: bool) -> Vec<Point> {
    let mut chain = vec![points[0]];
    for pair in points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let (first, second) = if sideways {
            let half = f32::midpoint(from.x, to.x);
            (Point::new(half, from.y), Point::new(half, to.y))
        } else {
            let half = f32::midpoint(from.y, to.y);
            (Point::new(from.x, half), Point::new(to.x, half))
        };
        chain.extend([first, second, to]);
    }
    Scene::curve(&chain)
}

/// How far apart across the flow two points of a line may be and still be led as one straight
/// stretch: a bend of a pixel or two is a flaw, where a line that meets its box that far from
/// where it was to is not seen.
const NEARLY: f32 = 2.5;

/// Makes straight what is all but straight in `chain`, the points a line is led through between
/// the stubs at its ends (`head` and `tail`, each from its box outward): where two points in a
/// row are within [`NEARLY`] of each other across the flow, the later takes the earlier's place.
/// The last point is the end of the stub at the line's far end: it moves only together with that
/// stub, when the stub is a plain one, so that the line arrives a hair beside where it was to.
fn straighten(chain: &mut [Point], (head, tail): (&mut [Point], &mut [Point]), sideways: bool) {
    /// Where a point is across the flow.
    fn across(point: &mut Point, sideways: bool) -> &mut f32 {
        if sideways { &mut point.y } else { &mut point.x }
    }
    let count = chain.len();
    if count < 2 {
        return;
    }
    let at = |chain: &mut [Point], index: usize| *across(&mut chain[index], sideways);
    for index in 1..count - 1 {
        let before = at(chain, index - 1);
        if (at(chain, index) - before).abs() <= NEARLY {
            *across(&mut chain[index], sideways) = before;
        }
    }
    let (before, last) = (at(chain, count - 2), at(chain, count - 1));
    let off = before - last;
    if off == 0.0 || off.abs() > NEARLY {
        return;
    }
    // A plain stub at the far end moves over. Else the points before it come to it, as far back
    // as they stand in one line; if that is all of them, the plain stub at the near end comes too.
    if tail.len() == 1 {
        *across(&mut chain[count - 1], sideways) = before;
        for point in tail.iter_mut() {
            *across(point, sideways) += off;
        }
        return;
    }
    let mut from = count - 1;
    while from > 0 && (at(chain, from - 1) - before).abs() < 0.001 {
        from -= 1;
    }
    if from == 0 && head.len() != 1 {
        return;
    }
    for point in &mut chain[from..count - 1] {
        *across(point, sideways) = last;
    }
    if from == 0 {
        for point in head.iter_mut() {
            *across(point, sideways) -= off;
        }
    }
}

/// The point half way along a line through `points`.
fn middle(points: &[Point]) -> Point {
    let whole: f32 = points.windows(2).map(|pair| pair[0].distance(pair[1])).sum();
    let mut left = whole * 0.5;
    for pair in points.windows(2) {
        let stretch = pair[0].distance(pair[1]);
        if stretch >= left && stretch > 0.0 {
            return pair[0].toward(pair[1], left / stretch);
        }
        left -= stretch;
    }
    points.first().copied().unwrap_or_default()
}

/// A straight line between two boxes, from edge to edge: for what the layers do not lead (a
/// line between a group and something inside it).
fn straight(from: Rect, to: Rect) -> Route {
    let edge = |rect: Rect, toward: Point| {
        let center = rect.center();
        let (dx, dy) = (toward.x - center.x, toward.y - center.y);
        let reach = [(rect.w * 0.5, dx.abs()), (rect.h * 0.5, dy.abs())]
            .into_iter()
            .filter(|(_, way)| *way > 0.001)
            .map(|(half, way)| half / way)
            .fold(1.0_f32, f32::min);
        Point::new(center.x + dx * reach, center.y + dy * reach)
    };
    let points = vec![edge(from, to.center()), edge(to, from.center())];
    Route { label: middle(&points), points }
}

/// A line from a node back to itself: a bow beside it, or under it where the graph flows sideways; on the
/// `opposite` side for the second of two.
fn around(rect: Rect, direction: Direction, label: (f32, f32), opposite: bool) -> Route {
    let center = rect.center();
    let (mut chain, mut label) = if direction.sideways() {
        let (y, out) = (rect.bottom(), rect.bottom() + LOOP);
        let chain = [
            Point::new(center.x - 10.0, y),
            Point::new(center.x - 22.0, out),
            Point::new(center.x + 22.0, out),
            Point::new(center.x + 10.0, y),
        ];
        (chain, Point::new(center.x, out + label.1 * 0.5))
    } else {
        let (x, out) = (rect.right(), rect.right() + LOOP);
        let chain = [
            Point::new(x, center.y - 8.0),
            Point::new(out, center.y - 20.0),
            Point::new(out, center.y + 20.0),
            Point::new(x, center.y + 8.0),
        ];
        (chain, Point::new(out + label.0 * 0.5, center.y))
    };
    if opposite {
        for point in chain.iter_mut().chain([&mut label]) {
            *point = Point::new(2.0 * center.x - point.x, 2.0 * center.y - point.y);
        }
    }
    Route { points: Scene::curve(&chain), label }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(direction: Direction, nodes: usize, edges: &[(usize, usize)]) -> Graph {
        Graph {
            direction,
            nodes: vec![Node { size: (100.0, 40.0), ..Node::default() }; nodes],
            groups: Vec::new(),
            edges: edges
                .iter()
                .map(|&(from, to)| Edge { from: End::Node(from), to: End::Node(to), label: (0.0, 0.0), span: 1 })
                .collect(),
        }
    }

    /// How far `point` is from the line through `points`.
    fn off(points: &[Point], point: Point) -> f32 {
        let from = |a: Point, b: Point| {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let along = (((point.x - a.x) * dx + (point.y - a.y) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
            point.distance(Point::new(a.x + dx * along, a.y + dy * along))
        };
        points.windows(2).map(|pair| from(pair[0], pair[1])).fold(f32::MAX, f32::min)
    }

    fn apart(boxes: &[Rect]) -> bool {
        boxes.iter().enumerate().all(|(index, one)| boxes[index + 1..].iter().all(|other| !one.overlaps(*other)))
    }

    #[test]
    fn nodes_follow_what_leads_to_them_and_never_overlap() {
        // A diamond with a tail: 0 -> 1, 0 -> 2, 1 -> 3, 2 -> 3, 3 -> 4.
        let edges = [(0, 1), (0, 2), (1, 3), (2, 3), (3, 4)];
        let placed = graph(Direction::Down, 5, &edges).place();
        assert!(apart(&placed.nodes), "{:?}", placed.nodes);
        for (from, to) in edges {
            assert!(placed.nodes[to].y >= placed.nodes[from].bottom() + 20.0, "{from} leads to {to}");
        }
        assert!((placed.nodes[1].y - placed.nodes[2].y).abs() < 0.01, "side by side");
        // The one on top stands over the middle of the two it leads to, and so does the one under them.
        let between = f32::midpoint(placed.nodes[1].center().x, placed.nodes[2].center().x);
        assert!(
            (placed.nodes[0].center().x - between).abs() < 1.0 && (placed.nodes[3].center().x - between).abs() < 1.0
        );
        assert!(
            (placed.nodes[4].center().x - placed.nodes[3].center().x).abs() < 1.0,
            "a line runs straight where it can"
        );
        // All of it lies in the box it says it takes.
        let all = Rect::new(0.0, 0.0, placed.width, placed.height);
        assert!(placed.nodes.iter().all(|node| all.holds(*node, 0.01)), "{all:?} {:?}", placed.nodes);
        // Each line runs from the edge of the one to the edge of the other.
        for (route, (from, to)) in placed.edges.iter().zip(edges) {
            let (first, last) = (route.points[0], route.points[route.points.len() - 1]);
            assert!((first.y - placed.nodes[from].bottom()).abs() < 0.01 && (last.y - placed.nodes[to].y).abs() < 0.01);
        }
    }

    #[test]
    fn every_direction_turns_the_same_layout() {
        let edges = [(0, 1), (1, 2)];
        let right = graph(Direction::Right, 3, &edges).place();
        assert!(right.nodes[1].x >= right.nodes[0].right() + 20.0 && right.nodes[2].x >= right.nodes[1].right() + 20.0);
        assert!((right.nodes[0].center().y - right.nodes[2].center().y).abs() < 0.01);
        let (first, last) = (right.edges[0].points[0], right.edges[0].points[right.edges[0].points.len() - 1]);
        assert!((first.x - right.nodes[0].right()).abs() < 0.01 && (last.x - right.nodes[1].x).abs() < 0.01);
        let up = graph(Direction::Up, 3, &edges).place();
        assert!(up.nodes[1].bottom() <= up.nodes[0].y - 20.0 && up.nodes[0].bottom() <= up.height + 0.01);
        assert!((up.edges[0].points[0].y - up.nodes[0].y).abs() < 0.01, "it leaves upwards");
        let left = graph(Direction::Left, 3, &edges).place();
        assert!(left.nodes[1].right() <= left.nodes[0].x - 20.0 && left.nodes[2].x >= -0.01);
    }

    #[test]
    fn a_cycle_a_long_line_and_a_line_to_itself_are_led_too() {
        // 0 -> 1 -> 2 -> 0 closes a cycle; 0 -> 3 is asked to be long; 3 -> 3 comes back to itself.
        let mut wanted = graph(Direction::Down, 4, &[(0, 1), (1, 2), (2, 0), (0, 3), (3, 3)]);
        wanted.edges[3].span = 3;
        wanted.edges[3].label = (60.0, 18.0);
        let placed = wanted.place();
        assert!(apart(&placed.nodes));
        assert!(placed.nodes[1].y > placed.nodes[0].y && placed.nodes[2].y > placed.nodes[1].y);
        // The line that closes the cycle runs back up, from the top of the last to the bottom of the first.
        let back = &placed.edges[2].points;
        assert!(
            (back[0].y - placed.nodes[2].y).abs() < 0.01
                && (back[back.len() - 1].y - placed.nodes[0].bottom()).abs() < 0.01
        );
        // The long line reaches further down than the short ones, and its words lie on it, clear of the nodes.
        assert!(placed.nodes[3].y > placed.nodes[1].y + 60.0);
        let words = Rect::around(placed.edges[3].label, (60.0, 18.0));
        assert!(placed.nodes.iter().all(|node| !node.overlaps(words)), "{words:?}");
        assert!(
            off(&placed.edges[3].points, placed.edges[3].label) < 0.5,
            "the line runs through the middle of its words"
        );
        // The bow starts and ends on the node's side and swings out past it.
        let bow = &placed.edges[4].points;
        let side = placed.nodes[3].right();
        assert!((bow[0].x - side).abs() < 0.01 && (bow[bow.len() - 1].x - side).abs() < 0.01);
        assert!(
            bow.iter().any(|point| point.x > side + 10.0) && bow.iter().all(|point| point.x <= placed.width + 0.01)
        );
    }

    #[test]
    fn long_lines_are_led_through_only_as_many_layers_as_is_quick() {
        // A chain of 200, and from its start a line to each of the others: led through every layer
        // between they would pass some 20,000, which is what made such a diagram take a second.
        let mut edges: Vec<(usize, usize)> = (0..199).map(|n| (n, n + 1)).collect();
        edges.extend((2..200).map(|n| (0, n)));
        let placed = graph(Direction::Down, 200, &edges).place();
        assert!(apart(&placed.nodes));
        let points: usize = placed.edges.iter().map(|edge| edge.points.len()).sum();
        assert!(points < 6 * PASSED, "{points} points");
        let all = Rect::new(0.0, 0.0, placed.width, placed.height).grown(1.0);
        for (edge, (from, to)) in placed.edges.iter().zip(&edges) {
            let inside = |point: &Point| all.holds(Rect::new(point.x, point.y, 0.0, 0.0), 0.0);
            assert!(edge.points.len() >= 2 && edge.points.iter().all(inside), "{from} to {to}");
        }
        // The shortest are the ones led: which is all of them where they are few.
        assert_eq!(led(4, |link| link * 10), [true; 4]);
        assert_eq!(led(4, |link| [PASSED, 1, PASSED, 2][link]), [false, true, false, true]);
    }

    #[test]
    fn lines_that_need_not_cross_do_not() {
        // 0 and 1 on top, 2 and 3 under them, joined crosswise as written: 0 -> 3, 1 -> 2.
        let placed = graph(Direction::Down, 4, &[(0, 3), (1, 2)]).place();
        let left_first = placed.nodes[0].x < placed.nodes[1].x;
        assert_eq!(placed.nodes[3].x < placed.nodes[2].x, left_first, "{:?}", placed.nodes);
    }

    #[test]
    fn a_group_holds_what_is_in_it_and_stands_as_one_box() {
        let mut wanted = graph(Direction::Down, 5, &[(0, 1), (1, 2), (2, 3), (3, 4)]);
        wanted.groups = vec![
            Group { parent: None, label: (80.0, 16.0), direction: None },
            Group { parent: Some(0), label: (0.0, 0.0), direction: Some(Direction::Right) },
        ];
        wanted.nodes[1].group = Some(0);
        wanted.nodes[2].group = Some(1);
        wanted.nodes[3].group = Some(1);
        // A line to the group as a whole.
        wanted.edges.push(Edge { from: End::Node(0), to: End::Group(1), label: (0.0, 0.0), span: 1 });
        let placed = wanted.place();
        let (outer, inner) = (placed.groups[0], placed.groups[1]);
        assert!(outer.holds(inner, 0.01) && outer.holds(placed.nodes[1], 0.01));
        assert!(inner.holds(placed.nodes[2], 0.01) && inner.holds(placed.nodes[3], 0.01));
        assert!(!outer.overlaps(placed.nodes[0]) && !outer.overlaps(placed.nodes[4]), "what is not in it stands clear");
        assert!(placed.nodes[1].y >= outer.y + 16.0 + GROUP_PAD, "under its caption");
        // Inside, it flows its own way.
        assert!(placed.nodes[3].x >= placed.nodes[2].right() + 20.0);
        assert!((placed.nodes[2].center().y - placed.nodes[3].center().y).abs() < 0.01);
        // A line into a group ends at the node it names, and one to the group at the group's edge.
        let into = &placed.edges[0].points;
        assert!((into[into.len() - 1].y - placed.nodes[1].y).abs() < 0.01);
        // What stands between the group's edge and the inner group is gone around, never through:
        // the line arrives at the inner group's side.
        let whole = &placed.edges[4].points;
        let end = whole[whole.len() - 1];
        assert!((end.x - inner.x).abs() < 0.01 || (end.x - inner.right()).abs() < 0.01, "{end:?} {inner:?}");
        assert!(end.y > inner.y && end.y < inner.bottom());
        let between = placed.nodes[1].grown(-1.0);
        assert!(
            whole.iter().all(|point| !between.holds(Rect::new(point.x, point.y, 0.0, 0.0), 0.0)),
            "{whole:?} {between:?}"
        );
        assert!(Rect::new(0.0, 0.0, placed.width, placed.height).holds(outer, 0.01));
    }

    #[test]
    fn everything_stands_on_whole_pixels_and_what_is_in_a_line_is_in_it_exactly() {
        // Sizes as a font gives them: no whole numbers, no two alike.
        for direction in [Direction::Down, Direction::Right, Direction::Up, Direction::Left] {
            let mut wanted = graph(direction, 7, &[(0, 1), (1, 2), (1, 3), (2, 4), (3, 4), (4, 5), (0, 6), (6, 5)]);
            for (nth, node) in wanted.nodes.iter_mut().enumerate() {
                node.size = (61.3 + 17.77 * nth as f32, 33.7 + 3.1 * nth as f32);
            }
            wanted.nodes[2].group = Some(0);
            wanted.nodes[3].group = Some(0);
            wanted.groups.push(Group { parent: None, label: (57.4, 13.2), direction: None });
            wanted.edges[1].label = (41.5, 19.3);
            let placed = wanted.place();
            let whole = |rect: &Rect| [rect.x, rect.y, rect.w, rect.h].iter().all(|side| side.fract() == 0.0);
            assert!(placed.nodes.iter().chain(&placed.groups).all(whole), "{direction:?}: {placed:?}");
            // A line leaves its box straight out, and no stretch of it is a hair off level or upright.
            for route in &placed.edges {
                for pair in route.points.windows(2) {
                    let (dx, dy) = ((pair[1].x - pair[0].x).abs(), (pair[1].y - pair[0].y).abs());
                    let slanted = |off: f32, long: f32| off > 0.001 && off < 0.6 && long > 7.9;
                    assert!(!slanted(dx, dy) && !slanted(dy, dx), "{direction:?}: {:?} to {:?}", pair[0], pair[1]);
                }
            }
        }
    }

    #[test]
    fn what_is_all_but_straight_is_made_straight() {
        let at = |x: f32, y: f32| Point::new(x, y);
        // Points a pixel or two apart across the flow follow the first; a real bend stays.
        let mut chain = [at(10.0, 0.0), at(11.0, 20.0), at(12.5, 40.0), at(30.0, 60.0), at(31.0, 80.0), at(60.0, 99.0)];
        let (mut head, mut tail) = ([at(10.0, -8.0)], [at(60.0, 107.0)]);
        straighten(&mut chain, (&mut head, &mut tail), false);
        assert_eq!(chain.map(|point| point.x), [10.0, 10.0, 10.0, 30.0, 30.0, 60.0]);
        assert_eq!((head[0].x, tail[0].x), (10.0, 60.0));
        // Its end is a hair beside: the stub there moves over with it, and the line is one line.
        let mut chain = [at(10.0, 0.0), at(10.0, 20.0), at(12.0, 40.0)];
        let (mut head, mut tail) = ([at(10.0, -8.0)], [at(12.0, 48.0)]);
        straighten(&mut chain, (&mut head, &mut tail), false);
        assert_eq!((chain.map(|point| point.x), tail[0].x), ([10.0, 10.0, 10.0], 10.0));
        // That end is led around something: the near stub comes to it instead; where neither
        // can move, the line is left as it is.
        let mut chain = [at(10.0, 0.0), at(10.0, 20.0), at(12.0, 40.0)];
        let mut tail = [at(12.0, 48.0), at(40.0, 48.0)];
        straighten(&mut chain, (&mut head, &mut tail), false);
        assert_eq!((chain.map(|point| point.x), head[0].x, tail[0].x), ([12.0, 12.0, 12.0], 12.0, 12.0));
        let mut chain = [at(10.0, 0.0), at(12.0, 40.0)];
        let (mut head, mut tail) = ([at(0.0, 0.0), at(0.0, -8.0)], [at(12.0, 48.0), at(40.0, 48.0)]);
        straighten(&mut chain, (&mut head, &mut tail), false);
        assert_eq!(chain.map(|point| point.x), [10.0, 12.0]);
        // Sideways it is the other way around, and what is short or empty is left alone.
        let mut chain = [at(0.0, 5.0), at(20.0, 6.0), at(40.0, 6.5)];
        let (mut head, mut tail) = ([at(-8.0, 5.0)], [at(48.0, 6.5)]);
        straighten(&mut chain, (&mut head, &mut tail), true);
        assert_eq!((chain.map(|point| point.y), tail[0].y), ([5.0, 5.0, 5.0], 5.0));
        straighten(&mut [at(1.0, 1.0)], (&mut [], &mut []), false);
        straighten(&mut [], (&mut [], &mut []), true);
    }

    #[test]
    fn what_makes_no_sense_is_laid_out_all_the_same() {
        let mut odd = graph(Direction::Down, 3, &[(0, 9), (7, 1), (0, 1)]);
        odd.nodes[0].size = (f32::NAN, f32::INFINITY);
        odd.nodes[1].group = Some(5);
        odd.groups = vec![Group { parent: Some(1), ..Group::default() }, Group { parent: Some(0), ..Group::default() }];
        odd.nodes[2].group = Some(1);
        odd.edges.push(Edge { from: End::Node(2), to: End::Group(1), label: (f32::NAN, -4.0), span: 0 });
        odd.edges.push(Edge { from: End::Group(3), to: End::Group(0), label: (0.0, 0.0), span: u32::MAX });
        let placed = odd.place();
        let finite = |rect: &Rect| [rect.x, rect.y, rect.w, rect.h].iter().all(|number| number.is_finite());
        assert!(placed.nodes.iter().all(finite) && placed.groups.iter().all(finite));
        assert!(placed.width.is_finite() && placed.height.is_finite());
        assert!(
            placed.edges.iter().flat_map(|route| &route.points).all(|point| point.x.is_finite() && point.y.is_finite())
        );
        assert_eq!(
            (placed.edges[0].points.len(), placed.edges[1].points.len()),
            (0, 0),
            "a line to nothing is no line"
        );
        assert!(placed.edges[2].points.len() >= 2 && placed.edges[3].points.len() == 2);
        // Nothing at all is nothing, and the same graph is laid out the same way twice.
        assert_eq!(Graph::default().place(), Placed::default());
        assert_eq!(odd.place(), placed);
    }

    #[test]
    fn a_large_graph_is_laid_out_in_reasonable_time() {
        // 400 nodes in a mesh: each leads to three further on.
        let edges: Vec<(usize, usize)> =
            (0..400).flat_map(|node| [1, 7, 23].map(|step| (node, (node + step) % 400))).collect();
        let started = std::time::Instant::now();
        let placed = graph(Direction::Down, 400, &edges).place();
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
        assert!(apart(&placed.nodes));
    }
}
