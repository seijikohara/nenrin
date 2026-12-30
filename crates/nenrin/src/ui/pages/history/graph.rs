//! Draws the lines that connect the commits of the list.

use gpui_kit::{
    App, BorderStyle, Bounds, Hsla, IntoElement, PathBuilder, Pixels, Styled as _, Window, bounds,
    canvas, component::ActiveTheme as _, fill, point, px, quad, size,
};
use nenrin_git::{GraphRow, Half};

use crate::theme::lane_color;

/// The distance between two lanes.
const LANE_WIDTH: f32 = 14.;
/// More lanes would take the space of the messages. The commits of all other
/// lanes appear in the last one.
const LANE_LIMIT: u16 = 10;
const LINE_WIDTH: Pixels = px(2.);
/// The diameter of the circle of a commit.
const COMMIT_SIZE: Pixels = px(9.);
/// The diameter of the outer circle of a merge.
const MERGE_SIZE: Pixels = px(12.);
/// The diameter of the inner circle of a merge.
const MERGE_CENTER_SIZE: Pixels = px(5.);

/// The circle of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Node {
    Commit,
    Merge,
    /// The changes that are not in a commit yet.
    Changes,
}

/// Returns the width of a graph with a number of lanes. The width contains only
/// complete lanes, and at least one. It is not larger than `limit` otherwise.
pub fn width(lanes: u16, limit: Pixels) -> Pixels {
    let lane = px(LANE_WIDTH);
    let space = (limit / lane).floor().max(1.);
    lane * f32::from(lanes.clamp(1, LANE_LIMIT)).min(space)
}

/// Returns the number of lanes that a row needs.
pub fn lanes(row: &GraphRow) -> u16 {
    let edges = row.edges.iter().map(|edge| edge.outer.max(edge.inner));
    edges.fold(row.lane, u16::max).saturating_add(1)
}

/// Draws the lines and the circle of a row.
///
/// `changes` is the half that contains a line to the changes that are not in a
/// commit.
pub fn graph(row: &GraphRow, node: Node, changes: Option<Half>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (background, quiet) = (theme.background, theme.muted_foreground);
    let edge = |edge: &nenrin_git::Edge| Line {
        half: edge.half,
        outer: center(edge.outer),
        inner: center(edge.inner),
        color: lane_color(edge.color, cx),
    };
    let mut lines: Vec<Line> = row.edges.iter().map(edge).collect();
    let lane = center(row.lane);
    lines.extend(changes.map(|half| Line {
        half,
        outer: lane,
        inner: lane,
        color: quiet,
    }));
    let color = match node {
        Node::Commit | Node::Merge => lane_color(row.color, cx),
        Node::Changes => quiet,
    };
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            for line in &lines {
                line.paint(bounds, window);
            }
            let middle = point(bounds.left() + lane, bounds.center().y);
            let circle = |diameter: Pixels| Bounds::centered_at(middle, size(diameter, diameter));
            if node == Node::Commit {
                window.paint_quad(fill(circle(COMMIT_SIZE), color).corner_radii(COMMIT_SIZE / 2.));
                return;
            }
            window.paint_quad(quad(
                circle(MERGE_SIZE),
                MERGE_SIZE / 2.,
                background,
                LINE_WIDTH,
                color,
                if node == Node::Changes {
                    BorderStyle::Dashed
                } else {
                    BorderStyle::Solid
                },
            ));
            if node == Node::Merge {
                window.paint_quad(
                    fill(circle(MERGE_CENTER_SIZE), color).corner_radii(MERGE_CENTER_SIZE / 2.),
                );
            }
        },
    )
    .size_full()
}

/// Returns the horizontal position of a lane.
fn center(lane: u16) -> Pixels {
    px(LANE_WIDTH * (f32::from(lane.min(LANE_LIMIT - 1)) + 0.5))
}

/// A line between the border of a row and its middle.
struct Line {
    half: Half,
    outer: Pixels,
    inner: Pixels,
    color: Hsla,
}

impl Line {
    fn paint(&self, row: Bounds<Pixels>, window: &mut Window) {
        let (outer, inner) = (row.left() + self.outer, row.left() + self.inner);
        let middle = row.center().y;
        let border = match self.half {
            Half::Upper => row.top(),
            Half::Lower => row.bottom(),
        };
        if self.outer == self.inner {
            let origin = point(outer - LINE_WIDTH / 2., border.min(middle));
            let line = bounds(origin, size(LINE_WIDTH, (border - middle).abs()));
            window.paint_quad(fill(line, self.color));
            return;
        }
        // The line leaves the border vertically, so it continues the line of the
        // next row, and turns to the commit in a round corner.
        let radius = px(LANE_WIDTH).min(row.size.height / 2.);
        let horizontal = if inner > outer { radius } else { -radius };
        let vertical = if border > middle { radius } else { -radius };
        let mut path = PathBuilder::stroke(LINE_WIDTH);
        path.move_to(point(outer, border));
        path.line_to(point(outer, middle + vertical));
        path.curve_to(point(outer + horizontal, middle), point(outer, middle));
        path.line_to(point(inner, middle));
        // A path without an area is the only error, and it is invisible.
        if let Ok(path) = path.build() {
            window.paint_path(path, self.color);
        }
    }
}

#[cfg(test)]
mod tests {
    use nenrin_git::Edge;

    use super::*;

    #[test]
    fn the_width_has_a_limit() {
        assert_eq!(width(0, Pixels::MAX), width(1, Pixels::MAX));
        assert!(width(2, Pixels::MAX) > width(1, Pixels::MAX));
        assert_eq!(
            width(LANE_LIMIT + 1, Pixels::MAX),
            width(LANE_LIMIT, Pixels::MAX)
        );
        assert_eq!(center(LANE_LIMIT + 5), center(LANE_LIMIT - 1));
        assert!(center(u16::MAX) < width(u16::MAX, Pixels::MAX));
    }

    #[test]
    fn a_row_needs_the_lanes_of_its_lines() {
        let mut row = GraphRow::default();
        assert_eq!(lanes(&row), 1);
        row.edges.push(Edge {
            half: Half::Lower,
            outer: 3,
            inner: 0,
            color: 0,
        });
        assert_eq!(lanes(&row), 4);
    }

    #[test]
    fn a_narrow_list_shows_only_complete_lanes() {
        assert_eq!(width(8, px(88.)), px(84.));
        assert_eq!(width(8, px(5.)), px(14.));
    }
}
