//! The selected rows of a list.

use std::{collections::HashSet, hash::Hash};

use gpui_kit::{FocusHandle, Modifiers, Window};

/// The rows that the user selected. A key identifies a row, so the selection
/// survives a new order of the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection<K: Eq + Hash> {
    /// The row that the keyboard moves.
    cursor: Option<K>,
    /// The other end of a range.
    anchor: Option<K>,
    keys: HashSet<K>,
    /// The place of the last cursor whose row disappeared. The arrow keys continue there.
    gap: Option<usize>,
}

impl<K: Eq + Hash> Default for Selection<K> {
    fn default() -> Self {
        Self {
            cursor: None,
            anchor: None,
            keys: HashSet::new(),
            gap: None,
        }
    }
}

impl<K: Clone + Eq + Hash> Selection<K> {
    /// Returns the row that the keyboard moves.
    pub fn cursor(&self) -> Option<&K> {
        self.cursor.as_ref()
    }

    pub fn contains(&self, key: &K) -> bool {
        self.keys.contains(key)
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Returns whether the page can select a row itself after its list was empty, so the user sees
    /// the content of the row. If a selected row disappeared and the list has the focus, the next
    /// key can still mean the missing row.
    pub fn is_free(&self, focus: &FocusHandle, window: &Window) -> bool {
        self.is_empty() && (self.gap.is_none() || !focus.is_focused(window))
    }

    /// Returns the selected rows in the order of the list.
    pub fn in_order<'a>(&self, order: impl IntoIterator<Item = &'a K>) -> Vec<K>
    where
        K: 'a,
    {
        order
            .into_iter()
            .filter(|key| self.keys.contains(key))
            .cloned()
            .collect()
    }

    /// Selects only one row.
    pub fn select(&mut self, key: K) {
        self.gap = None;
        self.keys = HashSet::from([key.clone()]);
        self.anchor = Some(key.clone());
        self.cursor = Some(key);
    }

    pub fn select_all(&mut self, order: &[K]) {
        self.keys = order.iter().cloned().collect();
        self.anchor = order.first().cloned();
        if self.cursor.is_none() {
            self.cursor = order.first().cloned();
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Changes the selection in the way of the Finder: the Command key adds or
    /// removes a row, and the Shift key selects a range.
    pub fn click(&mut self, key: K, modifiers: Modifiers, order: &[K]) {
        if modifiers.shift {
            self.extend_to(key, order);
        } else if modifiers.platform {
            if !self.keys.remove(&key) {
                self.keys.insert(key.clone());
            }
            self.anchor = Some(key.clone());
            self.cursor = Some(key);
        } else {
            self.select(key);
        }
    }

    /// Keeps the selection if it contains the row, or selects the row. A context
    /// menu applies to all selected rows.
    pub fn select_for_menu(&mut self, key: K) {
        if !self.contains(&key) {
            self.select(key);
        }
    }

    /// Moves the cursor by a number of rows. `extends` keeps the rows between
    /// the anchor and the cursor in the selection.
    pub fn step(&mut self, distance: isize, extends: bool, order: &[K]) {
        let Some(last) = order.len().checked_sub(1) else {
            return;
        };
        let position = self.position(self.cursor.as_ref(), order);
        let target = match (position, self.gap) {
            (Some(position), _) => position.saturating_add_signed(distance).min(last),
            // The next row is now at the position of the missing one.
            (None, Some(gap)) if distance > 0 => gap.saturating_add_signed(distance - 1).min(last),
            (None, Some(gap)) => gap.saturating_add_signed(distance).min(last),
            (None, None) if distance < 0 => last,
            (None, None) => 0,
        };
        let key = order[target].clone();
        if extends {
            self.extend_to(key, order);
        } else {
            self.select(key);
        }
    }

    fn extend_to(&mut self, key: K, order: &[K]) {
        let anchor = self.position(self.anchor.as_ref(), order);
        let target = self.position(Some(&key), order);
        let (Some(anchor), Some(target)) = (anchor, target) else {
            self.select(key);
            return;
        };
        let range = anchor.min(target)..=anchor.max(target);
        self.keys = order[range].iter().cloned().collect();
        self.cursor = Some(key);
    }

    fn position(&self, key: Option<&K>, order: &[K]) -> Option<usize> {
        let key = key?;
        order.iter().position(|other| other == key)
    }

    /// Gives the selected rows other keys, for example after an item moved to another group.
    pub fn rename(&mut self, new_key: impl Fn(&K) -> K) {
        self.cursor = self.cursor.as_ref().map(&new_key);
        self.anchor = self.anchor.as_ref().map(&new_key);
        self.keys = self.keys.iter().map(&new_key).collect();
    }

    /// Adapts the selection to a new list. A row that disappeared is not selected any more,
    /// and no other row replaces it. The next key would otherwise change a row that the user
    /// did not select.
    pub fn update(&mut self, previous: &[K], order: &[K]) {
        let position = self.position(self.cursor.as_ref(), previous);
        let known: HashSet<&K> = order.iter().collect();
        self.keys.retain(|key| known.contains(key));
        let is_known = |key: &Option<K>| key.as_ref().is_some_and(|key| known.contains(key));
        if !is_known(&self.anchor) {
            self.anchor = None;
        }
        if is_known(&self.cursor) {
            return;
        }
        // The list shows no rows after an error, so the place of the cursor can be unknown.
        let start = self.cursor.take().map(|_| 0);
        // Other rows can appear and disappear, so the place is after the row before it.
        self.gap = position.or(self.gap).or(start).map(|place| {
            let before = previous.iter().take(place).rev();
            let neighbor = before.into_iter().find(|key| known.contains(key));
            self.position(neighbor, order).map_or(0, |index| index + 1)
        });
        self.cursor = order.iter().find(|key| self.keys.contains(key)).cloned();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORDER: [char; 5] = ['a', 'b', 'c', 'd', 'e'];

    fn selected(selection: &Selection<char>) -> String {
        selection.in_order(&ORDER).into_iter().collect()
    }

    fn shift() -> Modifiers {
        Modifiers::shift()
    }

    fn command() -> Modifiers {
        Modifiers::command()
    }

    #[test]
    fn a_click_selects_in_the_way_of_the_finder() {
        let mut selection = Selection::default();
        selection.click('b', Modifiers::none(), &ORDER);
        assert_eq!(selected(&selection), "b");
        selection.click('d', shift(), &ORDER);
        assert_eq!(selected(&selection), "bcd");
        selection.click('a', shift(), &ORDER);
        assert_eq!(selected(&selection), "ab");
        selection.click('e', command(), &ORDER);
        assert_eq!(selected(&selection), "abe");
        selection.click('a', command(), &ORDER);
        assert_eq!(selected(&selection), "be");
        selection.click('c', Modifiers::none(), &ORDER);
        assert_eq!(selected(&selection), "c");
    }

    #[test]
    fn the_keyboard_moves_and_extends() {
        let mut selection = Selection::default();
        selection.step(1, false, &ORDER);
        assert_eq!(selected(&selection), "a");
        selection.step(1, false, &ORDER);
        selection.step(1, true, &ORDER);
        selection.step(1, true, &ORDER);
        assert_eq!(selected(&selection), "bcd");
        selection.step(-1, true, &ORDER);
        assert_eq!(selected(&selection), "bc");
        selection.step(isize::MAX, false, &ORDER);
        assert_eq!(selected(&selection), "e");
        selection.step(isize::MIN, false, &ORDER);
        assert_eq!(selected(&selection), "a");
        selection.step(1, false, &[]);
        assert_eq!(selected(&selection), "a");
    }

    #[test]
    fn a_menu_keeps_the_selection() {
        let mut selection = Selection::default();
        selection.select_all(&ORDER);
        selection.select_for_menu('c');
        assert_eq!(selection.len(), 5);
        selection.select('a');
        selection.select_for_menu('c');
        assert_eq!(selected(&selection), "c");
    }

    #[test]
    fn no_row_replaces_a_missing_one() {
        let order = ['a', 'c', 'd', 'e'];
        let step = |distance| {
            let mut selection = Selection::default();
            selection.select('b');
            selection.update(&ORDER, &order);
            assert!(selection.is_empty());
            assert_eq!(selection.cursor(), None);
            // Another update keeps the place.
            selection.update(&order, &order);
            selection.step(distance, false, &order);
            selected(&selection)
        };
        assert_eq!(step(1), "c");
        assert_eq!(step(-1), "a");
        assert_eq!(step(isize::MAX), "e");
        assert_eq!(step(isize::MIN), "a");

        let mut selection = Selection::default();
        selection.select('c');
        selection.update(&ORDER, &['b', 'd']);
        // The rows above the place change.
        selection.update(&['b', 'd'], &['a', 'b', 'd']);
        selection.step(1, false, &['a', 'b', 'd']);
        assert_eq!(selected(&selection), "d");
        selection.select('e');
        selection.update(&ORDER, &['a', 'b']);
        selection.step(1, false, &['a', 'b']);
        assert_eq!(selected(&selection), "b");
    }

    #[test]
    fn a_renamed_row_stays_selected() {
        let mut selection = Selection::default();
        selection.click('b', Modifiers::none(), &ORDER);
        selection.click('c', shift(), &ORDER);
        selection.rename(|key| if *key == 'c' { 'e' } else { *key });
        assert_eq!(selected(&selection), "be");
        assert_eq!(selection.cursor(), Some(&'e'));
    }

    #[test]
    fn the_rest_of_a_selection_stays() {
        let mut selection = Selection::default();
        selection.select('b');
        selection.click('d', shift(), &ORDER);
        selection.update(&ORDER, &['a', 'b', 'e']);
        assert_eq!(selected(&selection), "b");
        assert_eq!(selection.cursor(), Some(&'b'));
        selection.update(&['a', 'b', 'e'], &['e', 'b']);
        assert_eq!(selected(&selection), "b");
    }
}
