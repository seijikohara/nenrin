//! Draws the lines that connect the commits of the list.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    App, BorderStyle, Bounds, Hsla, IntoElement, PathBuilder, Pixels, Point, Size, Styled as _,
    Window, bounds, canvas,
    component::{ActiveTheme as _, scroll::ScrollbarHandle},
    fill, point, px, quad, size,
};
use nenrin_git::{Edge, GraphRow, Half, Lane};

use crate::theme::lane_color;

/// The distance between two lanes.
const LANE_WIDTH: f32 = 14.;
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
    let space = (limit / px(LANE_WIDTH)).floor().max(1.);
    px(LANE_WIDTH) * f32::from(lanes.max(1)).min(space)
}

/// The visible part of a graph that is wider than its column. All rows share it.
#[derive(Clone, Debug, Default)]
pub struct GraphScroll(Rc<Cell<Part>>);

#[derive(Clone, Copy, Debug, Default)]
struct Part {
    /// The distance between the first lane and the left border of the column.
    start: Pixels,
    /// The width of all lanes.
    total: Pixels,
    column: Bounds<Pixels>,
}

impl GraphScroll {
    /// Sets the number of lanes and the place of the graph in the window.
    pub fn set_size(&self, lanes: u16, column: Bounds<Pixels>) {
        let total = width(lanes, Pixels::MAX);
        let part = self.0.get();
        self.0.set(Part {
            total,
            column,
            ..part
        });
        self.set_start(part.start);
    }

    fn set_start(&self, start: Pixels) {
        let part = self.0.get();
        let last = (part.total - part.column.size.width).max(px(0.));
        self.0.set(Part {
            start: start.clamp(px(0.), last),
            ..part
        });
    }

    /// Returns whether the column hides some lanes.
    pub fn is_needed(&self) -> bool {
        let part = self.0.get();
        part.total > part.column.size.width
    }

    /// Moves the graph, and returns whether the visible part changed.
    pub fn move_by(&self, distance: Pixels) -> bool {
        let before = self.0.get().start;
        self.set_start(before - distance);
        self.0.get().start != before
    }

    /// Returns to the first lane.
    pub fn reset(&self) {
        self.set_start(px(0.));
    }

    /// Shows a lane with the smallest movement.
    pub fn show(&self, lane: u16) {
        let Part { start, column, .. } = self.0.get();
        let left = px(LANE_WIDTH) * f32::from(lane);
        let first = left + px(LANE_WIDTH) - column.size.width;
        self.set_start(start.min(left).max(first));
    }

    fn view(&self) -> View {
        let part = self.0.get();
        View {
            start: part.start,
            width: part.column.size.width,
        }
    }
}

impl ScrollbarHandle for GraphScroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.0.get().column
    }

    fn offset(&self) -> Point<Pixels> {
        point(-self.0.get().start, px(0.))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.set_start(-offset.x);
    }

    fn content_size(&self) -> Size<Pixels> {
        let part = self.0.get();
        size(part.total, part.column.size.height)
    }
}

/// The part of a row that is visible.
#[derive(Clone, Copy, Debug)]
struct View {
    start: Pixels,
    width: Pixels,
}

impl View {
    /// Returns the first visible lane, and the lane after the last visible one.
    fn lanes(self) -> (u16, u16) {
        let first = (self.start / px(LANE_WIDTH)).floor();
        let end = ((self.start + self.width) / px(LANE_WIDTH)).ceil();
        // The conversion limits the values to the range of the numbers.
        (first as u16, end as u16)
    }

    /// Returns the horizontal position of a lane in the column.
    fn center(self, lane: u16) -> Pixels {
        px(LANE_WIDTH) * (f32::from(lane) + 0.5) - self.start
    }

    /// Returns the lines that cross the visible part. Their number depends only on the
    /// visible lanes, although a history can have hundreds of lines.
    fn edges(self, row: &GraphRow) -> Vec<Edge> {
        let (first, end) = self.lanes();
        let straight = |lines: &[Lane], half| {
            let from = lines.partition_point(|line| line.lane < first);
            let to = lines.partition_point(|line| line.lane < end);
            let lines = lines[from..to].iter().map(move |line| Edge {
                half,
                outer: line.lane,
                inner: line.lane,
                color: line.color,
            });
            lines.collect::<Vec<_>>()
        };
        let mut edges = straight(&row.upper, Half::Upper);
        edges.extend(straight(&row.lower, Half::Lower));
        // The lines from the hidden lanes of a side lie on top of each other in the
        // visible part, so only the last one is visible.
        let last = |crosses: &dyn Fn(&Edge) -> bool| row.bends.iter().rposition(crosses);
        let left = last(&|edge| edge.outer < first && edge.inner >= first);
        let right = last(&|edge| edge.outer >= end && edge.inner < end);
        let bends = row.bends.iter().enumerate();
        edges.extend(
            bends
                .filter(|(index, edge)| {
                    (first..end).contains(&edge.outer) || [left, right].contains(&Some(*index))
                })
                .map(|(_, edge)| *edge),
        );
        edges
    }
}

/// Draws the lines and the circle of a row. GPUI Kit has no component for a graph of commits.
///
/// `changes` is the half that contains a line to the changes that are not in a
/// commit.
pub fn graph(
    row: &GraphRow,
    node: Node,
    changes: Option<Half>,
    scroll: &GraphScroll,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let (background, quiet) = (theme.background, theme.muted_foreground);
    let view = scroll.view();
    let edges = view.edges(row);
    let mut lines: Vec<Line> = edges
        .iter()
        .map(|edge| Line {
            half: edge.half,
            outer: view.center(edge.outer),
            inner: view.center(edge.inner),
            color: lane_color(edge.color, cx),
        })
        .collect();
    let lane = view.center(row.lane);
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
    use super::*;

    /// Creates a column that is `lanes` wide.
    fn column(lanes: u16) -> Bounds<Pixels> {
        let width = px(LANE_WIDTH) * f32::from(lanes);
        bounds(point(px(8.), px(0.)), size(width, px(300.)))
    }

    /// Creates a row with `count` lines through both halves, and its commit in `lane`.
    fn crowded(count: u16, lane: u16) -> GraphRow {
        let lines: Vec<_> = (0..count).map(|lane| Lane { lane, color: lane }).collect();
        GraphRow {
            lane,
            color: lane,
            upper: lines.clone(),
            lower: lines,
            bends: Vec::new(),
        }
    }

    #[test]
    fn the_width_follows_the_number_of_lanes() {
        assert_eq!(width(0, Pixels::MAX), width(1, Pixels::MAX));
        assert_eq!(width(300, Pixels::MAX), px(LANE_WIDTH * 300.));
    }

    #[test]
    fn a_narrow_list_shows_only_complete_lanes() {
        assert_eq!(width(8, px(88.)), px(84.));
        assert_eq!(width(8, px(5.)), px(14.));
    }

    #[test]
    fn the_graph_stays_between_its_ends() {
        let scroll = GraphScroll::default();
        scroll.set_size(4, column(4));
        assert!(!scroll.is_needed());
        assert!(!scroll.move_by(px(-20.)));
        scroll.set_size(30, column(10));
        assert!(scroll.is_needed());
        assert!(!scroll.move_by(px(20.)));
        assert!(scroll.move_by(px(-20.)));
        assert_eq!(scroll.view().start, px(20.));
        assert!(scroll.move_by(-Pixels::MAX));
        assert_eq!(scroll.view().lanes(), (20, 30));
        // A wider column has space for more lanes.
        scroll.set_size(30, column(25));
        assert_eq!(scroll.view().lanes(), (5, 30));
        scroll.reset();
        assert_eq!(scroll.view().lanes(), (0, 25));
    }

    #[test]
    fn a_lane_appears_with_the_smallest_movement() {
        let scroll = GraphScroll::default();
        scroll.set_size(30, column(10));
        for (lane, first) in [(9, 0), (10, 1), (29, 20), (25, 20), (19, 19), (0, 0)] {
            scroll.show(lane);
            assert_eq!(scroll.view().lanes(), (first, first + 10), "lane {lane}");
        }
    }

    #[test]
    fn a_row_draws_only_the_visible_lines() {
        let scroll = GraphScroll::default();
        for count in [30, 3_000] {
            scroll.set_size(count, column(10));
            scroll.show(15);
            let mut row = crowded(count, 15);
            let edges = scroll.view().edges(&row);
            assert_eq!(edges.len(), 20);
            assert!(edges.iter().all(|edge| (6..16).contains(&edge.outer)));

            // Many branches start at the commit.
            row.bends = (0..count)
                .filter(|lane| *lane != 15)
                .map(|outer| Edge {
                    half: Half::Upper,
                    outer,
                    inner: 15,
                    color: outer,
                })
                .collect();
            let edges = scroll.view().edges(&row);
            let bends: Vec<_> = edges[20..].iter().map(|edge| edge.outer).collect();
            assert_eq!(bends, [5, 6, 7, 8, 9, 10, 11, 12, 13, 14, count - 1]);
            scroll.reset();
        }
    }

    #[test]
    fn a_line_between_hidden_lanes_crosses_the_visible_part() {
        let scroll = GraphScroll::default();
        scroll.set_size(30, column(10));
        let bend = |outer, inner| GraphRow {
            bends: vec![Edge {
                half: Half::Lower,
                outer,
                inner,
                color: 0,
            }],
            ..GraphRow::default()
        };
        scroll.show(19);
        assert_eq!(scroll.view().lanes(), (10, 20));
        for (outer, inner, count) in [(25, 0, 1), (0, 25, 1), (0, 9, 0), (25, 20, 0), (12, 0, 1)] {
            let edges = scroll.view().edges(&bend(outer, inner));
            assert_eq!(edges.len(), count, "{outer} to {inner}");
        }
    }
}
