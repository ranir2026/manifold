//! The split tree of one workspace.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

impl Dir {
    pub fn parse(s: &str) -> Option<Dir> {
        Some(match s.to_ascii_lowercase().as_str() {
            "left" | "l" => Dir::Left,
            "right" | "r" => Dir::Right,
            "up" | "u" => Dir::Up,
            "down" | "d" => Dir::Down,
            _ => return None,
        })
    }
    fn is_row(self) -> bool {
        matches!(self, Dir::Left | Dir::Right)
    }
    fn is_before(self) -> bool {
        matches!(self, Dir::Left | Dir::Up)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Node {
    Pane {
        pane: String,
    },
    Split {
        id: String,
        /// true: children sit side by side. false: stacked.
        row: bool,
        /// Share of the first child, 0..1.
        ratio: f64,
        a: Box<Node>,
        b: Box<Node>,
    },
}

pub const MIN_RATIO: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Node {
    pub fn leaf(pane: &str) -> Node {
        Node::Pane { pane: pane.into() }
    }

    pub fn panes(&self) -> Vec<String> {
        let mut out = vec![];
        self.walk(Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, &mut |p, _| out.push(p.to_string()));
        out
    }

    fn walk(&self, r: Rect, f: &mut impl FnMut(&str, Rect)) {
        match self {
            Node::Pane { pane } => f(pane, r),
            Node::Split { row, ratio, a, b, .. } => {
                let (ra, rb) = if *row {
                    let w = r.w * ratio;
                    (Rect { w, ..r }, Rect { x: r.x + w, w: r.w - w, ..r })
                } else {
                    let h = r.h * ratio;
                    (Rect { h, ..r }, Rect { y: r.y + h, h: r.h - h, ..r })
                };
                a.walk(ra, f);
                b.walk(rb, f);
            }
        }
    }

    pub fn rects(&self) -> Vec<(String, Rect)> {
        let mut out = vec![];
        self.walk(Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, &mut |p, r| {
            out.push((p.to_string(), r))
        });
        out
    }

    /// Put `new` next to `target`. Returns false when `target` is not in this tree.
    pub fn split(&mut self, target: &str, new: &str, dir: Dir, split_id: &str) -> bool {
        match self {
            Node::Pane { pane } if pane == target => {
                let old = Box::new(Node::leaf(target));
                let new = Box::new(Node::leaf(new));
                let (a, b) = if dir.is_before() { (new, old) } else { (old, new) };
                *self =
                    Node::Split { id: split_id.into(), row: dir.is_row(), ratio: 0.5, a, b };
                true
            }
            Node::Pane { .. } => false,
            Node::Split { a, b, .. } => {
                a.split(target, new, dir, split_id) || b.split(target, new, dir, split_id)
            }
        }
    }

    /// The tree without `target`; its sibling takes the space. None when nothing is left.
    pub fn without(self, target: &str) -> Option<Node> {
        match self {
            Node::Pane { ref pane } if pane == target => None,
            Node::Pane { .. } => Some(self),
            Node::Split { id, row, ratio, a, b } => match (a.without(target), b.without(target)) {
                (Some(a), Some(b)) => {
                    Some(Node::Split { id, row, ratio, a: Box::new(a), b: Box::new(b) })
                }
                (one, other) => one.or(other),
            },
        }
    }

    pub fn set_ratio(&mut self, split_id: &str, value: f64) -> bool {
        match self {
            Node::Pane { .. } => false,
            Node::Split { id, ratio, a, b, .. } => {
                if id == split_id {
                    *ratio = value.clamp(MIN_RATIO, 1.0 - MIN_RATIO);
                    return true;
                }
                a.set_ratio(split_id, value) || b.set_ratio(split_id, value)
            }
        }
    }

    fn leaves_along(&self, along_row: bool) -> f64 {
        match self {
            Node::Split { row, a, b, .. } if *row == along_row => {
                a.leaves_along(along_row) + b.leaves_along(along_row)
            }
            _ => 1.0,
        }
    }

    /// Give every pane in a run of same-direction splits the same size.
    pub fn equalize(&mut self) {
        if let Node::Split { row, ratio, a, b, .. } = self {
            let (na, nb) = (a.leaves_along(*row), b.leaves_along(*row));
            *ratio = na / (na + nb);
            a.equalize();
            b.equalize();
        }
    }

    /// Take the sizes of `from`, a copy of this tree with some panes left out.
    pub fn adopt_ratios(&mut self, from: &Node) {
        if let Node::Split { id, ratio, a, b, .. } = from {
            self.set_ratio(id, *ratio);
            self.adopt_ratios(a);
            self.adopt_ratios(b);
        }
    }

    /// Move the edge of `pane` that faces `dir` by `amount` (a share of the workspace).
    pub fn resize(&mut self, pane: &str, dir: Dir, amount: f64) -> bool {
        self.resize_in(pane, dir, amount, 1.0, 1.0)
    }

    fn resize_in(&mut self, pane: &str, dir: Dir, amount: f64, w: f64, h: f64) -> bool {
        let Node::Split { row, ratio, a, b, .. } = self else { return false };
        let (aw, ah, bw, bh) = if *row {
            (w * *ratio, h, w * (1.0 - *ratio), h)
        } else {
            (w, h * *ratio, w, h * (1.0 - *ratio))
        };
        // The innermost split that has an edge on that side wins.
        if a.resize_in(pane, dir, amount, aw, ah) || b.resize_in(pane, dir, amount, bw, bh) {
            return true;
        }
        if *row != dir.is_row() {
            return false;
        }
        let in_a = a.panes().iter().any(|p| p == pane);
        let in_b = !in_a && b.panes().iter().any(|p| p == pane);
        let size = if *row { w } else { h };
        let delta = amount / size.max(0.01);
        let next = match (in_a, in_b, dir.is_before()) {
            (true, _, false) => *ratio + delta,
            (_, true, true) => *ratio - delta,
            _ => return false,
        };
        *ratio = next.clamp(MIN_RATIO, 1.0 - MIN_RATIO);
        true
    }

    pub fn swap(&mut self, x: &str, y: &str) {
        match self {
            Node::Pane { pane } => {
                if pane == x {
                    *pane = y.into();
                } else if pane == y {
                    *pane = x.into();
                }
            }
            Node::Split { a, b, .. } => {
                a.swap(x, y);
                b.swap(x, y);
            }
        }
    }

    /// The closest pane in a direction, preferring the largest shared edge.
    pub fn neighbour(&self, from: &str, dir: Dir) -> Option<String> {
        const E: f64 = 1e-6;
        let rects = self.rects();
        let r = rects.iter().find(|(p, _)| p == from)?.1;
        let mut best: Option<(f64, f64, String)> = None;
        for (p, o) in &rects {
            if p == from {
                continue;
            }
            let (gap, overlap) = match dir {
                Dir::Left => (r.x - (o.x + o.w), span(r.y, r.h, o.y, o.h)),
                Dir::Right => (o.x - (r.x + r.w), span(r.y, r.h, o.y, o.h)),
                Dir::Up => (r.y - (o.y + o.h), span(r.x, r.w, o.x, o.w)),
                Dir::Down => (o.y - (r.y + r.h), span(r.x, r.w, o.x, o.w)),
            };
            if gap < -E || overlap <= E {
                continue;
            }
            let better = best
                .as_ref()
                .is_none_or(|(g, ov, _)| gap < g - E || (gap < g + E && overlap > ov + E));
            if better {
                best = Some((gap, overlap, p.clone()));
            }
        }
        best.map(|b| b.2)
    }
}

fn span(a: f64, al: f64, b: f64, bl: f64) -> f64 {
    (a + al).min(b + bl) - a.max(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Node {
        // a | b
        //   | c
        let mut n = Node::leaf("a");
        assert!(n.split("a", "b", Dir::Right, "s1"));
        assert!(n.split("b", "c", Dir::Down, "s2"));
        n
    }

    #[test]
    fn split_and_remove() {
        let n = grid();
        assert_eq!(n.panes(), ["a", "b", "c"]);
        let n = n.without("b").unwrap();
        assert_eq!(n.panes(), ["a", "c"]);
        let n = n.without("a").unwrap();
        assert_eq!(n, Node::leaf("c"));
        assert!(n.without("c").is_none());
        let mut n = Node::leaf("a");
        n.split("a", "z", Dir::Left, "s");
        assert_eq!(n.panes(), ["z", "a"]);
        assert!(!n.split("nope", "q", Dir::Up, "s"));
    }

    #[test]
    fn neighbours() {
        let n = grid();
        assert_eq!(n.neighbour("b", Dir::Left).as_deref(), Some("a"));
        assert_eq!(n.neighbour("b", Dir::Down).as_deref(), Some("c"));
        assert_eq!(n.neighbour("c", Dir::Up).as_deref(), Some("b"));
        assert_eq!(n.neighbour("a", Dir::Left), None);
        assert!(n.neighbour("a", Dir::Right).is_some());
    }

    #[test]
    fn resize_moves_the_facing_edge() {
        let mut n = grid();
        assert!(n.resize("a", Dir::Right, 0.1));
        assert!((n.rects()[0].1.w - 0.6).abs() < 1e-9);
        assert!(n.resize("c", Dir::Left, 0.1));
        assert!((n.rects()[0].1.w - 0.5).abs() < 1e-9);
        assert!(!n.resize("a", Dir::Left, 0.1));
        assert!(n.resize("a", Dir::Right, 9.0));
        assert!(n.rects()[0].1.w <= 0.95 + 1e-9);
    }

    #[test]
    fn equalize_runs() {
        let mut n = Node::leaf("a");
        n.split("a", "b", Dir::Right, "1");
        n.split("b", "c", Dir::Right, "2");
        n.equalize();
        for (_, r) in n.rects() {
            assert!((r.w - 1.0 / 3.0).abs() < 1e-9);
        }
    }

    #[test]
    fn swap_panes() {
        let mut n = grid();
        n.swap("a", "c");
        assert_eq!(n.panes(), ["c", "b", "a"]);
    }
}
