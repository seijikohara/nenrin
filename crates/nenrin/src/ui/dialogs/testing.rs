//! A window for the tests of the dialogs and the menus.
//!
//! The clipboard, the web pages, and the selection of folders are simulations of
//! the test platform. The settings never reach the disk.

use std::time::Duration;

use gpui_kit::{
    AppContext as _, ElementId, Entity, KeyDownEvent, Keystroke, Modifiers, PlatformInput,
    TestAppContext, VisualTestContext, Window,
    base::{
        Root,
        test_support::{ElementSnapshot, snapshots},
    },
    test::{TestEventExt as _, TestWindowExt as _},
};
use nenrin_git::{Repository, testing};

use crate::{
    actions,
    model::{RepositoryModel, Snapshot},
    settings::{Settings, Values},
    theme,
    ui::{Shell, held_keys::HeldKey},
};

/// More than the time of a transition.
const TRANSITION: Duration = Duration::from_millis(400);

/// The number of events that macOS sends while a test holds a key.
const REPEATS: usize = 3;

/// More than the number of controls in a dialog.
const FOCUS_STEPS: usize = 20;

/// The window of the app. The tests find the controls by their accessible names.
pub struct TestWindow {
    pub cx: VisualTestContext,
    pub shell: Entity<Shell>,
}

impl TestWindow {
    /// Opens a window without a repository.
    pub fn empty(cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            Settings::temporary(Values::default(), cx);
            actions::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut shell = None;
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|cx| Shell::new(Some(testing::git()), window, cx));
            shell = Some(view.clone());
            Root::new(view, window, cx)
        });
        let mut window = Self {
            cx: VisualTestContext::from_window(window.into(), cx),
            shell: shell.unwrap(),
        };
        window.settle();
        window
    }

    /// Opens a window with a repository.
    pub fn new(repository: &Repository, cx: &mut TestAppContext) -> Self {
        let mut this = Self::empty(cx);
        let (shell, repository) = (this.shell.clone(), repository.clone());
        this.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.install(repository, window, cx));
        });
        this
    }

    /// Waits for Git and for the end of the transitions, and draws the window.
    pub fn settle(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.render_frame(cx));
        // A dialog returns the focus after its transition.
        self.cx.executor().advance_clock(TRANSITION);
        self.cx.run_until_parked();
    }

    /// Changes the window, and waits for the result.
    pub fn update<R>(&mut self, act: impl FnOnce(&mut Window, &mut gpui_kit::App) -> R) -> R {
        let result = self.cx.update(act);
        self.settle();
        result
    }

    /// Opens a dialog for the repository.
    pub fn open(
        &mut self,
        open: impl FnOnce(&Entity<RepositoryModel>, &mut Window, &mut gpui_kit::App),
    ) {
        let model = self.model();
        self.update(|window, cx| open(&model, window, cx));
    }

    pub fn model(&self) -> Entity<RepositoryModel> {
        let shell = &self.shell;
        shell.read_with(&self.cx, |shell, _| shell.model().unwrap().clone())
    }

    /// Reads the repository again.
    pub fn snapshot(&self) -> Snapshot {
        let model = self.model();
        let repository = model.read_with(&self.cx, |model, _| model.repository().clone());
        Snapshot::read(&repository).unwrap()
    }

    /// Returns the controls that the user can see.
    fn controls(&mut self) -> Vec<ElementSnapshot> {
        self.settle();
        let controls = self.cx.update(|window, _| snapshots(window));
        controls.into_iter().filter(|it| it.visible()).collect()
    }

    /// Returns the control with an accessible name. The page below a dialog can have
    /// a button with the same name, so the control of the dialog wins.
    pub fn find(&mut self, label: &str) -> Option<ElementSnapshot> {
        let dialog = ElementId::from("dialog");
        let mut controls = self.controls();
        controls.retain(|control| control.label() == Some(label));
        controls.sort_by_key(|control| {
            let is_in_dialog = control.path().contains(&dialog);
            (is_in_dialog, control.bounds().top())
        });
        controls.pop()
    }

    pub fn has(&mut self, label: &str) -> bool {
        self.find(label).is_some()
    }

    /// Returns whether a control reacts to a click.
    pub fn is_enabled(&mut self, label: &str) -> bool {
        self.get(label).disabled() != Some(true)
    }

    /// Returns whether a control has the focus. `None` means that it accepts none.
    pub fn is_focused(&mut self, label: &str) -> Option<bool> {
        self.get(label).focused()
    }

    fn get(&mut self, label: &str) -> ElementSnapshot {
        self.find(label).unwrap_or_else(|| {
            let controls = self.controls();
            let labels: Vec<_> = controls.iter().filter_map(ElementSnapshot::label).collect();
            panic!("{label:?} is not visible: {labels:?}")
        })
    }

    /// Clicks the control with an accessible name.
    pub fn click(&mut self, label: &str) {
        let position = self.get(label).bounds().center();
        self.cx.simulate_click(position, Modifiers::default());
        self.settle();
    }

    /// Clicks a control without an accessible name.
    pub fn click_id(&mut self, id: impl Into<ElementId>) {
        self.update(|window, cx| window.click(id, cx));
    }

    /// Opens the menu of a row in the sidebar, and returns its commands.
    pub fn open_menu(&mut self, row: usize) -> Vec<String> {
        self.update(|window, cx| window.right_click(("row", row), cx));
        let mut items: Vec<_> = self.controls();
        items.retain(|item| item.role() == Some(gpui_kit::Role::MenuItem));
        items.sort_by_key(|item| item.bounds().top());
        let labels = items.iter().filter_map(ElementSnapshot::label);
        labels.map(str::to_owned).collect()
    }

    /// Selects a command in the menu of a row in the sidebar.
    pub fn select(&mut self, row: usize, command: &str) {
        self.open_menu(row);
        self.click(command);
    }

    /// Moves the focus to a control with the Tab key.
    pub fn move_focus_to(&mut self, label: &str) {
        for _ in 0..FOCUS_STEPS {
            if self.is_focused(label) == Some(true) {
                return;
            }
            self.press("tab");
        }
        panic!("The Tab key does not reach {label:?}");
    }

    /// Presses a key, such as `cmd-a`.
    pub fn press(&mut self, key: &str) {
        self.update(|window, cx| window.press(key, cx));
    }

    /// Sends the repeats of a key that went down before, and releases it.
    pub fn repeat(&mut self, key: &'static str) {
        self.cx.update(|_, cx| cx.set_global(HeldKey(|| true)));
        let keystroke = Keystroke::parse(key).unwrap().with_simulated_ime();
        // macOS writes no text while the user holds the Command key.
        let types = !keystroke.modifiers.platform;
        let character = keystroke.key_char.clone().filter(|_| types);
        for _ in 0..REPEATS {
            let event = PlatformInput::KeyDown(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: true,
                prefer_character_input: false,
            });
            let character = character.clone();
            self.update(|window, cx| {
                let result = window.dispatch_event(event, cx);
                // macOS writes the character if no part of the window uses the key.
                if let Some(character) = character.filter(|_| result.propagate) {
                    window.input(&character, cx);
                }
            });
        }
        self.cx.update(|_, cx| cx.set_global(HeldKey(|| false)));
        self.update(|window, cx| window.key_up(key, cx));
    }

    /// Presses a key, holds it, and releases it.
    pub fn hold(&mut self, key: &'static str) {
        self.update(|window, cx| window.key_down(key, false, cx));
        self.repeat(key);
    }

    /// Replaces the text in the focused field.
    pub fn write(&mut self, text: &str) {
        self.press("cmd-a");
        self.insert(text);
    }

    /// Adds text to the focused field.
    pub fn insert(&mut self, text: &str) {
        self.update(|window, cx| window.input(text, cx));
    }

    /// Replaces the text of a field.
    pub fn write_to(&mut self, label: &str, text: &str) {
        self.click(label);
        self.write(text);
    }
}
