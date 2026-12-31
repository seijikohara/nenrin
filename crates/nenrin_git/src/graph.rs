//! The lines that connect the commits of a history.

use crate::{Commit, Oid};

/// The part of the graph next to one commit.
///
/// Lanes are columns. The lane 0 is the leftmost one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphRow {
    /// The lane of the commit.
    pub lane: u16,
    /// The number of the color of the commit. The number has no upper limit.
    pub color: u16,
    /// The vertical lines in the upper half, from the left to the right.
    pub upper: Vec<Lane>,
    /// The vertical lines in the lower half, from the left to the right.
    pub lower: Vec<Lane>,
    /// The lines that change the lane. The lines of each half are in the order of their
    /// outer lanes.
    pub bends: Vec<Edge>,
}

/// A vertical line in a half of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lane {
    /// The number of the lane.
    pub lane: u16,
    /// The number of the color.
    pub color: u16,
}

impl GraphRow {
    /// Returns the number of lanes that the row needs.
    pub fn lanes(&self) -> u16 {
        // The last lines are the rightmost ones.
        let straight = [self.upper.last(), self.lower.last()];
        let straight = straight.into_iter().flatten().map(|line| line.lane);
        let bends = self.bends.iter().map(|edge| edge.outer.max(edge.inner));
        let last = straight.chain(bends).fold(self.lane, u16::max);
        last.saturating_add(1)
    }
}

/// A line that connects the lane of a commit with another lane at a border of the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    /// The half of the row that contains the line.
    pub half: Half,
    /// The lane at the border of the row.
    pub outer: u16,
    /// The lane in the middle of the row.
    pub inner: u16,
    /// The number of the color.
    pub color: u16,
}

/// A half of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    /// The half that touches the previous row.
    Upper,
    /// The half that touches the next row.
    Lower,
}

/// Arranges commits in lanes, one commit after the other.
///
/// The history must contain the parents of its commits, so it must have no
/// filter. A line to a missing parent never ends.
#[derive(Clone, Debug, Default)]
pub struct GraphBuilder {
    /// The lines that cross the lower border of the latest row. `None` is a free
    /// lane.
    lanes: Vec<Option<Line>>,
    next_color: u16,
}

/// A line that waits for its parent.
#[derive(Clone, Copy, Debug)]
struct Line {
    parent: Oid,
    color: u16,
}

impl GraphBuilder {
    /// Adds the next commit of a history.
    pub fn push(&mut self, commit: &Commit) -> GraphRow {
        // The line of the leftmost child continues. The others end here.
        let continued = self.lane_to(commit.id);
        let lane = continued.unwrap_or_else(|| self.free_lane());
        let color = match continued.and_then(|lane| self.lanes[lane]) {
            Some(line) => line.color,
            None => self.new_color(),
        };
        let (mut upper, mut bends) = (Vec::new(), Vec::new());
        for (index, slot) in self.lanes.iter_mut().enumerate() {
            let Some(line) = *slot else { continue };
            let ends = line.parent == commit.id;
            if ends {
                *slot = None;
            }
            if ends && index != lane {
                bends.push(Edge {
                    half: Half::Upper,
                    outer: number(index),
                    inner: number(lane),
                    color: line.color,
                });
            } else {
                upper.push(Lane {
                    lane: number(index),
                    color: line.color,
                });
            }
        }

        let mut parents = commit.parents.iter().copied();
        // The first parent keeps the lane, so the main line of a branch is
        // straight.
        if let Some(parent) = parents.next() {
            self.set(lane, Line { parent, color });
        }
        let lines = self.lanes.iter().enumerate();
        let lower = lines
            .filter_map(|(index, line)| {
                Some(Lane {
                    lane: number(index),
                    color: (*line)?.color,
                })
            })
            .collect();
        let start = bends.len();
        for parent in parents {
            let index = self.lane_to(parent).unwrap_or_else(|| {
                let index = self.free_lane();
                let color = self.new_color();
                self.set(index, Line { parent, color });
                index
            });
            if let Some(line) = self.lanes[index] {
                bends.push(Edge {
                    half: Half::Lower,
                    outer: number(index),
                    inner: number(lane),
                    color: line.color,
                });
            }
        }
        bends[start..].sort_by_key(|edge| edge.outer);
        while self.lanes.last().is_some_and(Option::is_none) {
            self.lanes.pop();
        }
        GraphRow {
            lane: number(lane),
            color,
            upper,
            lower,
            bends,
        }
    }

    /// Returns the leftmost lane with a line to a commit.
    fn lane_to(&self, id: Oid) -> Option<usize> {
        self.lanes
            .iter()
            .position(|line| line.is_some_and(|line| line.parent == id))
    }

    /// Returns the leftmost lane without a line.
    fn free_lane(&self) -> usize {
        let free = self.lanes.iter().position(Option::is_none);
        free.unwrap_or(self.lanes.len())
    }

    fn set(&mut self, lane: usize, line: Line) {
        if lane == self.lanes.len() {
            self.lanes.push(None);
        }
        self.lanes[lane] = Some(line);
    }

    fn new_color(&mut self) -> u16 {
        let color = self.next_color;
        self.next_color = color.wrapping_add(1);
        color
    }
}

/// Returns the number of a lane. More lanes do not fit on a screen.
fn number(lane: usize) -> u16 {
    u16::try_from(lane).unwrap_or(u16::MAX)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::Person;

    /// Creates a commit with a hash that contains `number`.
    fn commit(number: usize, parents: &[usize]) -> Commit {
        let id = |number: usize| format!("{number:040x}").parse().unwrap();
        Commit {
            id: id(number),
            parents: parents.iter().map(|parent| id(*parent)).collect(),
            author: Person {
                name: String::new(),
                email: String::new(),
            }
            .into(),
            authored_at: 0,
            committed_at: 0,
            subject: String::new(),
        }
    }

    /// Arranges a history. The number of a commit is its position.
    fn arrange(parents: &[Vec<usize>]) -> Vec<GraphRow> {
        let mut builder = GraphBuilder::default();
        parents
            .iter()
            .enumerate()
            .map(|(number, parents)| builder.push(&commit(number, parents)))
            .collect()
    }

    fn lanes(rows: &[GraphRow]) -> Vec<u16> {
        rows.iter().map(|row| row.lane).collect()
    }

    /// Returns the outer lanes, the inner lanes, and the colors of a half.
    fn half(row: &GraphRow, half: Half) -> Vec<(u16, u16, u16)> {
        let straight = match half {
            Half::Upper => &row.upper,
            Half::Lower => &row.lower,
        };
        let straight = straight.iter();
        let bends = row.bends.iter().filter(|edge| edge.half == half);
        straight
            .map(|line| (line.lane, line.lane, line.color))
            .chain(bends.map(|edge| (edge.outer, edge.inner, edge.color)))
            .collect()
    }

    #[test]
    fn a_line_without_branches_stays_in_one_lane() {
        let rows = arrange(&[vec![1], vec![2], vec![]]);
        assert_eq!(lanes(&rows), [0, 0, 0]);
        assert_eq!(half(&rows[0], Half::Upper), []);
        assert_eq!(half(&rows[0], Half::Lower), [(0, 0, 0)]);
        assert_eq!(half(&rows[1], Half::Upper), [(0, 0, 0)]);
        assert_eq!(half(&rows[2], Half::Lower), []);
    }

    #[test]
    fn a_merged_branch_leaves_and_returns() {
        // 0 merges 2 into 1. Both continue from 3.
        let rows = arrange(&[vec![1, 2], vec![3], vec![3], vec![]]);
        assert_eq!(lanes(&rows), [0, 0, 1, 0]);
        assert_eq!(half(&rows[0], Half::Lower), [(0, 0, 0), (1, 0, 1)]);
        assert_eq!(half(&rows[1], Half::Lower), [(0, 0, 0), (1, 1, 1)]);
        assert_eq!(rows[2].color, 1);
        assert_eq!(half(&rows[3], Half::Upper), [(0, 0, 0), (1, 0, 1)]);
        assert_eq!(rows[3].color, 0);
    }

    #[test]
    fn a_merge_joins_an_existing_line() {
        // 0 and 1 are the ends of two branches. 1 merges the parent of 0.
        let rows = arrange(&[vec![2], vec![3, 2], vec![3], vec![]]);
        assert_eq!(lanes(&rows), [0, 1, 0, 0]);
        assert_eq!(
            half(&rows[1], Half::Lower),
            [(0, 0, 0), (1, 1, 1), (0, 1, 0)]
        );
    }

    #[test]
    fn a_new_line_uses_the_leftmost_free_lane() {
        // The histories of 0, 1, and 2 are independent. 1 ends first.
        let rows = arrange(&[
            vec![5],
            vec![3],
            vec![6],
            vec![],
            vec![7],
            vec![],
            vec![],
            vec![],
        ]);
        assert_eq!(lanes(&rows), [0, 1, 2, 1, 1, 0, 2, 1]);
        assert_eq!(rows[4].color, 3);
    }

    #[test]
    fn the_lines_are_in_the_order_of_their_lanes() {
        for seed in 0..200 {
            for row in arrange(&random_history(seed, 60)) {
                assert!(row.upper.is_sorted_by_key(|line| line.lane));
                assert!(row.lower.is_sorted_by_key(|line| line.lane));
                for half in [Half::Upper, Half::Lower] {
                    let bends = row.bends.iter().filter(|edge| edge.half == half);
                    assert!(bends.clone().is_sorted_by_key(|edge| edge.outer));
                    assert!(bends.clone().all(|edge| edge.inner == row.lane));
                    assert!(bends.clone().all(|edge| edge.outer != edge.inner));
                }
            }
        }
    }

    #[test]
    fn a_row_needs_the_lanes_of_its_lines() {
        assert_eq!(GraphRow::default().lanes(), 1);
        let rows = arrange(&[vec![1, 2, 3], vec![], vec![], vec![]]);
        let lanes: Vec<_> = rows.iter().map(GraphRow::lanes).collect();
        assert_eq!(lanes, [3, 3, 3, 3]);
    }

    #[test]
    fn a_merge_can_have_many_parents() {
        let rows = arrange(&[vec![1, 2, 3], vec![], vec![], vec![]]);
        assert_eq!(
            half(&rows[0], Half::Lower),
            [(0, 0, 0), (1, 0, 1), (2, 0, 2)]
        );
        assert_eq!(lanes(&rows), [0, 0, 1, 2]);
    }

    /// Creates the parents of random commits. Every parent is a later commit.
    fn random_history(seed: u64, count: usize) -> Vec<Vec<usize>> {
        let mut state = seed;
        let mut random = |limit: usize| {
            // The constants of Knuth's MMIX generator.
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as usize % limit
        };
        (0..count)
            .map(|number| {
                let rest = count - number - 1;
                let parents = [0, 1, 1, 1, 1, 2, 2, 3][random(8)].min(rest);
                let mut parents: Vec<usize> = (0..parents)
                    .map(|_| number + 1 + random(rest.min(12)))
                    .collect();
                let mut known = HashSet::new();
                parents.retain(|parent| known.insert(*parent));
                parents
            })
            .collect()
    }

    #[test]
    fn the_lines_continue_across_the_rows() {
        for seed in 0..200 {
            let rows = arrange(&random_history(seed, 60));
            let border = |row: &GraphRow, side| -> HashSet<(u16, u16)> {
                half(row, side)
                    .into_iter()
                    .map(|(outer, _, color)| (outer, color))
                    .collect()
            };
            for (number, pair) in rows.windows(2).enumerate() {
                let above = border(&pair[0], Half::Lower);
                let below = border(&pair[1], Half::Upper);
                assert_eq!(above, below, "seed {seed}, row {number}");
                let lanes: HashSet<u16> = below.iter().map(|(lane, _)| *lane).collect();
                assert_eq!(lanes.len(), below.len(), "two lines share a lane");
            }
            assert!(border(&rows[0], Half::Upper).is_empty());
            assert!(border(rows.last().unwrap(), Half::Lower).is_empty());
        }
    }

    #[test]
    fn a_line_leads_from_each_commit_to_its_parents() {
        for seed in 0..200 {
            let history = random_history(seed, 60);
            let rows = arrange(&history);
            for (child, parents) in history.iter().enumerate() {
                let row = &rows[child];
                let starts: Vec<_> = half(row, Half::Lower)
                    .into_iter()
                    .filter(|(_, inner, _)| *inner == row.lane)
                    .collect();
                assert_eq!(starts.len(), parents.len(), "seed {seed}, commit {child}");
                for (index, parent) in parents.iter().enumerate() {
                    let leads_to_parent = |(lane, _, color): &(u16, u16, u16)| {
                        (child + 1..=*parent).all(|number| {
                            let end = if number == *parent {
                                rows[number].lane
                            } else {
                                *lane
                            };
                            half(&rows[number], Half::Upper).contains(&(*lane, end, *color))
                        })
                    };
                    assert!(starts.iter().any(leads_to_parent), "seed {seed}");
                    if index == 0 {
                        let straight = (row.lane, row.lane, row.color);
                        assert!(leads_to_parent(&straight), "seed {seed}, commit {child}");
                    }
                }
            }
        }
    }
}
