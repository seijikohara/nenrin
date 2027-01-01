//! A window for the tests of the pages.

use std::{sync::Arc, time::Duration};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, ElementId, Entity, MouseButton, MouseDownEvent,
    MouseUpEvent, Pixels, PlatformInput, Point, Role, TestAppContext, VisualTestContext, Window,
    base::Root, px, size, test::TestWindowExt as _,
};
use nenrin_git::testing::{self, TestRepository};

use crate::{
    actions,
    model::{Destination, Page, RepositoryModel, Snapshot},
    settings::{Settings, Values},
    theme,
    ui::Shell,
};

/// Longer than the animation at the end of a dialog, which returns the focus
/// afterwards. Shorter than the time of a notification.
const ANIMATIONS: Duration = Duration::from_millis(500);
/// The drawing can start other background work, which changes the next drawing.
const ROUNDS: u32 = 3;

/// A window that shows a page of a repository.
pub struct TestWindow<'a> {
    cx: &'a mut TestAppContext,
    window: AnyWindowHandle,
    shell: Entity<Shell>,
}

/// Sends the events of a click without a drawing between them.
pub fn click(position: Point<Pixels>, button: MouseButton, window: &mut Window, cx: &mut App) {
    let down = MouseDownEvent {
        button,
        position,
        click_count: 1,
        ..MouseDownEvent::default()
    };
    let up = MouseUpEvent {
        button,
        position,
        click_count: 1,
        ..MouseUpEvent::default()
    };
    window.dispatch_event(PlatformInput::MouseDown(down), cx);
    window.dispatch_event(PlatformInput::MouseUp(up), cx);
}

impl<'a> TestWindow<'a> {
    pub fn open(test: &TestRepository, page: Page, cx: &'a mut TestAppContext) -> Self {
        // The window waits for real Git processes.
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            let values = Values {
                repositories: vec![test.repository().root().to_owned()],
                ..Values::default()
            };
            Settings::temporary(values, cx);
            actions::init(cx);
        });
        let mut shell = None;
        let window = cx.open_window(size(px(1_280.), px(800.)), |window, cx| {
            let view = cx.new(|cx| Shell::new(Some(testing::git()), window, cx));
            shell = Some(view.clone());
            Root::new(view, window, cx)
        });
        let mut this = Self {
            window: window.into(),
            shell: shell.unwrap(),
            cx,
        };
        this.settle();
        this.act(|window, cx, shell| {
            shell.update(cx, |shell, cx| {
                shell.show(&Destination::Page(page), window, cx);
            });
        });
        this
    }

    /// Waits for all background work, and draws the result.
    pub fn settle(&mut self) {
        for _ in 0..ROUNDS {
            self.cx.run_until_parked();
            self.cx.executor().advance_clock(ANIMATIONS / ROUNDS);
            self.cx
                .update_window(self.window, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
    }

    fn act(&mut self, act: impl FnOnce(&mut Window, &mut App, &Entity<Shell>)) {
        let shell = self.shell.clone();
        self.cx
            .update_window(self.window, |_, window, cx| act(window, cx, &shell))
            .unwrap();
        self.settle();
    }

    /// Uses the pointer or the keyboard, and waits for the result.
    pub fn update(&mut self, act: impl FnOnce(&mut Window, &mut App)) {
        self.act(|window, cx, _| act(window, cx));
    }

    pub fn press(&mut self, keys: &str) {
        for key in keys.split_whitespace() {
            self.update(|window, cx| window.press(key, cx));
        }
    }

    pub fn click(&mut self, id: &'static str) {
        self.update(|window, cx| window.click(id, cx));
    }

    /// Clicks on a button in a row of a list.
    pub fn click_in(&mut self, list: &'static str, index: usize, id: &'static str) {
        self.update(|window, cx| window.within((list, index)).click(id, cx));
    }

    pub fn read<R>(&mut self, read: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        self.cx
            .update_window(self.window, |_, window, cx| read(window, cx))
            .unwrap()
    }

    /// Clicks an element after `change` changed the page and before the next drawing. The
    /// element is the one that the user sees.
    pub fn click_before_drawing(
        &mut self,
        id: impl Into<ElementId>,
        button: MouseButton,
        change: impl FnOnce(&mut App, &Entity<Shell>),
    ) {
        let id = id.into();
        let position = self.read(|window, _| window.find(id).bounds().center());
        self.act(|window, cx, shell| {
            change(cx, shell);
            click(position, button, window, cx);
        });
    }

    /// Reads the repository without a change of the window.
    pub fn read_again(&mut self) -> Snapshot {
        let model = self.model();
        let repository = self.read(|_, cx| model.read(cx).repository().clone());
        Snapshot::read(&repository).unwrap()
    }

    /// Returns the texts that VoiceOver reads for the rows of a list.
    pub fn rows(&mut self, list: &'static str) -> Vec<String> {
        self.read(|window, _| {
            (0_usize..)
                .map_while(|index| window.try_find((list, index)))
                .map(|row| {
                    assert_eq!(row.role(), Some(Role::ListItem));
                    assert!(row.selected().is_some(), "VoiceOver reads the selection");
                    row.label().unwrap_or_default().to_owned()
                })
                .collect()
        })
    }

    /// Starts the accessibility tree, as VoiceOver does.
    pub fn start_voiceover(&mut self) {
        VisualTestContext::from_window(self.window, self.cx).simulate_accessibility_activation();
        self.settle();
    }

    /// Returns the text of the element that VoiceOver follows.
    pub fn spoken(&mut self) -> String {
        let tree = self.accessibility_tree();
        let focus = ["active_descendant_focus", "gpui_focus"];
        let id = focus.iter().find_map(|name| tree[name].as_str()).unwrap();
        let label = &tree["nodes"][id]["aria"]["label"];
        label.as_str().unwrap_or_default().to_owned()
    }

    /// Returns the texts of all accessibility elements.
    pub fn accessible_texts(&mut self) -> Vec<String> {
        let tree = self.accessibility_tree();
        let nodes = tree["nodes"].as_object().unwrap().values();
        nodes
            .flat_map(|node| {
                ["label", "value", "description"].map(|key| node["aria"][key].as_str())
            })
            .flatten()
            .map(str::to_owned)
            .collect()
    }

    fn accessibility_tree(&mut self) -> serde_json::Value {
        let tree = self.read(|window, _| window.debug_a11y_tree_json());
        serde_json::from_str(&tree.unwrap()).unwrap()
    }

    /// Returns whether the window contains an element.
    pub fn has(&mut self, id: &'static str) -> bool {
        self.read(|window, _| window.try_find(id).is_some())
    }

    /// Returns whether an element is visible and has the keyboard focus.
    pub fn is_focused(&mut self, id: impl Into<ElementId>) -> bool {
        let id = id.into();
        let control = self.read(|window, _| window.try_find(id));
        control.and_then(|control| control.focused()) == Some(true)
    }

    pub fn shell(&self) -> &Entity<Shell> {
        &self.shell
    }

    pub fn model(&mut self) -> Entity<RepositoryModel> {
        let shell = self.shell.clone();
        self.read(|_, cx| shell.read(cx).model().unwrap().clone())
    }

    pub fn snapshot(&mut self) -> Arc<Snapshot> {
        let model = self.model();
        self.read(|_, cx| model.read(cx).snapshot().unwrap().clone())
    }

    /// Returns the text in the clipboard.
    pub fn copied(&mut self) -> String {
        let item = self.read(|_, cx| cx.read_from_clipboard());
        item.and_then(|item| item.text()).unwrap_or_default()
    }
}
