//! The dialogs that clone or create a repository.

use std::path::{Path, PathBuf};

use futures_channel::mpsc;
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _,
    WeakEntity, Window,
    component::{
        ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{DialogEntrance, DialogFooter, DialogId},
        h_flex,
        input::{Input, InputEvent, InputState},
        progress::Progress as ProgressBar,
        v_flex,
    },
    div, px,
};
use nenrin_git::{Control, Error, Git, Progress, Repository, WebPages};

use super::{WIDTH, field};
use crate::{
    format,
    settings::Settings,
    theme::CAPTION,
    ui::{Shell, elements::caption, held_keys, notices},
};

/// Asks for an address and a folder, copies the repository, and opens it.
pub fn clone(git: &Git, shell: &Entity<Shell>, window: &mut Window, cx: &mut Context<Shell>) {
    let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
    let address = clipboard.filter(|text| is_address(text));
    let form = cx.new(|cx| {
        CloneRepository::new(
            git.clone(),
            shell.downgrade(),
            address.unwrap_or_default().trim(),
            window,
            cx,
        )
    });
    let is_first = std::cell::Cell::new(true);
    let id = window.open_dialog(cx, {
        let form = form.clone();
        move |dialog, window, cx| {
            if is_first.replace(false) {
                form.focus_handle(cx).focus(window, cx);
            }
            let state = form.read(cx);
            let (is_running, is_ready) = (state.is_running(), state.request(cx).is_some());
            let (start, start_with_key) = (form.clone(), form.clone());
            let (stop, stop_with_key) = (form.clone(), form.clone());
            dialog
                .title("Clone a repository")
                .w(px(WIDTH))
                .entrance(DialogEntrance::FadeSlide)
                // A click beside the dialog must not stop a long transfer.
                .overlay_closable(!is_running)
                .child(held_keys::ignore_in_dialog(div()).child(form.clone()))
                .on_ok(move |_, window, cx| {
                    start_with_key.update(cx, |form, cx| form.start(window, cx));
                    false
                })
                // The first request stops the clone. The user can then correct the
                // fields.
                .on_cancel(move |_, _, cx| !stop_with_key.read(cx).stop())
                .footer(
                    DialogFooter::new()
                        .child(
                            held_keys::ignore_in_button(Button::new("cancel"))
                                .outline()
                                .label(if is_running { "Stop" } else { "Cancel" })
                                .on_click(move |_, window, cx| {
                                    if !stop.read(cx).stop() {
                                        window.close_dialog(cx);
                                    }
                                }),
                        )
                        .child(
                            held_keys::ignore_in_button(Button::new("clone"))
                                .primary()
                                .label("Clone")
                                .loading(is_running)
                                .disabled(is_running || !is_ready)
                                .on_click(move |_, window, cx| {
                                    start.update(cx, |form, cx| form.start(window, cx));
                                }),
                        ),
                )
        }
    });
    form.update(cx, |form, _| form.dialog = Some(id));
}

/// The fields and the state of a clone.
struct CloneRepository {
    git: Git,
    shell: WeakEntity<Shell>,
    dialog: Option<DialogId>,
    address: Entity<InputState>,
    folder: Entity<InputState>,
    /// The folder that follows the address. The user can write another folder.
    proposed: String,
    /// The folder that contains new repositories.
    parent: PathBuf,
    running: Option<Running>,
    problem: Option<SharedString>,
    _changes: [Subscription; 2],
}

/// A clone that runs now.
struct Running {
    control: Control,
    progress: Option<Progress>,
    _task: Task<()>,
}

impl CloneRepository {
    fn new(
        git: Git,
        shell: WeakEntity<Shell>,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let parent = parent_for_new_repositories(&Settings::get(cx).repositories);
        let proposed = proposed_folder(&parent, address);
        let address = address.to_owned();
        let address = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("git@github.com:owner/name.git")
                .default_value(address)
        });
        let folder = cx.new(|cx| InputState::new(window, cx).default_value(proposed.clone()));
        let changes = [
            cx.subscribe_in(&address, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.propose_folder(window, cx);
                    this.problem = None;
                    cx.notify();
                }
            }),
            cx.subscribe(&folder, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.problem = None;
                    cx.notify();
                }
            }),
        ];
        Self {
            git,
            shell,
            dialog: None,
            address,
            folder,
            proposed,
            parent,
            running: None,
            problem: None,
            _changes: changes,
        }
    }

    fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Returns the address and the folder, or `None` if one of them is missing.
    fn request(&self, cx: &App) -> Option<(String, PathBuf)> {
        let address = self.address.read(cx).value().trim().to_owned();
        let folder = full_path(self.folder.read(cx).value().trim());
        // A path without a folder would depend on the folder of the app.
        (!address.is_empty() && folder.is_absolute()).then_some((address, folder))
    }

    /// Changes the folder together with the address until the user edits it.
    fn propose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_edited = self.folder.read(cx).value() != self.proposed;
        let proposed = proposed_folder(&self.parent, &self.address.read(cx).value());
        if is_edited || proposed == self.proposed {
            return;
        }
        self.proposed.clone_from(&proposed);
        self.folder
            .update(cx, |folder, cx| folder.set_value(proposed, window, cx));
    }

    /// Asks for the folder that contains the new folder.
    fn select_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = select_folder(cx, "Select");
        cx.spawn_in(window, async move |this, cx| {
            let Some(parent) = selection.await else {
                return;
            };
            // The user can close the dialog.
            let _ = this.update_in(cx, |this, window, cx| {
                this.parent = parent;
                this.proposed = proposed_folder(&this.parent, &this.address.read(cx).value());
                let proposed = this.proposed.clone();
                this.folder
                    .update(cx, |folder, cx| folder.set_value(proposed, window, cx));
                this.problem = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((address, folder)) = self.request(cx).filter(|_| !self.is_running()) else {
            return;
        };
        let (sender, mut reports) = mpsc::unbounded();
        let control = Control::new(move |progress| {
            // The receiver is only missing after the dialog closed.
            let _ = sender.unbounded_send(progress);
        });
        let work = cx.background_spawn({
            let (git, control) = (self.git.clone(), control.clone());
            async move { Repository::clone_from(&git, &address, &folder, &control) }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(progress) = reports.recv().await {
                let update = this.update(cx, |this, cx| {
                    if let Some(running) = &mut this.running {
                        running.progress = Some(progress);
                        cx.notify();
                    }
                });
                if update.is_err() {
                    break;
                }
            }
        })
        .detach();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            // The user can close the dialog.
            let _ = this.update_in(cx, |this, window, cx| this.finish(result, window, cx));
        });
        self.problem = None;
        self.running = Some(Running {
            control,
            progress: None,
            _task: task,
        });
        cx.notify();
    }

    fn finish(
        &mut self,
        result: Result<Repository, Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.running = None;
        cx.notify();
        match result {
            Ok(repository) => {
                if let Some(dialog) = self.dialog {
                    window.close_dialog_by_id(dialog, cx);
                }
                let folder = repository.root().to_owned();
                // The window can be closed.
                let _ = self
                    .shell
                    .update(cx, |shell, cx| shell.open(folder, window, cx));
            }
            Err(Error::Canceled) => {}
            Err(error) => self.problem = Some(error.to_string().into()),
        }
    }

    /// Stops the clone. Git removes the incomplete folder. Returns whether a
    /// clone runs.
    fn stop(&self) -> bool {
        if let Some(running) = &self.running {
            running.control.cancel();
        }
        self.is_running()
    }
}

impl Drop for Running {
    /// Stops Git if the dialog disappears.
    fn drop(&mut self) {
        self.control.cancel();
    }
}

impl Focusable for CloneRepository {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.address.focus_handle(cx)
    }
}

impl Render for CloneRepository {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_running = self.is_running();
        let address = Input::new(&self.address)
            .aria_label("Address")
            .disabled(is_running);
        let folder = Input::new(&self.folder)
            .aria_label("Folder")
            .disabled(is_running);
        let select = Button::new("select-folder")
            .outline()
            .label("Choose…")
            .disabled(is_running)
            .on_click(cx.listener(|this, _, window, cx| this.select_parent(window, cx)));
        v_flex()
            .gap_4()
            .child(field("Address", address))
            .child(field(
                "Folder",
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(folder))
                    .child(div().flex_none().child(select)),
            ))
            .children(
                self.running
                    .as_ref()
                    .map(|running| render_progress(running.progress.as_ref(), cx)),
            )
            .children(self.problem.clone().map(|problem| {
                div()
                    .id("problem")
                    .test_support()
                    .role(Role::Alert)
                    .aria_label(problem.clone())
                    .text_size(CAPTION)
                    .text_color(cx.theme().red)
                    .child(problem)
            }))
    }
}

fn render_progress(progress: Option<&Progress>, cx: &App) -> impl IntoElement + use<> {
    let percent = progress.and_then(|progress| progress.percent);
    let phase = progress.map_or("Connecting to the server", |progress| &progress.phase);
    let text = match percent {
        Some(percent) => format!("{phase}: {percent}%"),
        None => format!("{phase}…"),
    };
    let bar = ProgressBar::new("progress").accessibility_label(phase.to_owned());
    let bar = match percent {
        Some(percent) => bar.value(f32::from(percent)),
        None => bar.loading(true),
    };
    v_flex().gap_1p5().child(bar).child(caption(text, cx))
}

/// Asks for a folder, creates a repository in it, and opens it. The function
/// opens a folder that is a repository already.
pub fn create(git: &Git, _: &Entity<Shell>, window: &mut Window, cx: &mut Context<Shell>) {
    let git = git.clone();
    let selection = select_folder(cx, "Create repository");
    cx.spawn_in(window, async move |shell, cx| {
        let Some(folder) = selection.await else {
            return;
        };
        let work = cx.background_spawn({
            let folder = folder.clone();
            async move { open_or_create(&git, &folder) }
        });
        let result = work.await;
        // The window can be closed.
        let _ = shell.update_in(cx, |shell, window, cx| match result {
            Ok(repository) => shell.open(repository.root().to_owned(), window, cx),
            Err(error) => {
                let title = format!(
                    "Nenrin cannot create a repository in {}",
                    format::path(&folder)
                );
                notices::show_error(title, &error, window, cx);
            }
        });
    })
    .detach();
}

/// Creates a repository unless the folder is the root of one. A folder inside
/// another repository gets its own repository.
fn open_or_create(git: &Git, folder: &Path) -> Result<Repository, Error> {
    let folder = folder.canonicalize()?;
    match Repository::open(git, &folder) {
        Ok(repository) if repository.root() == folder => Ok(repository),
        Ok(_) | Err(Error::NoRepository(_)) => Repository::create(git, &folder),
        Err(error) => Err(error),
    }
}

/// Shows the dialog of macOS for one folder.
fn select_folder(cx: &App, button: &'static str) -> Task<Option<PathBuf>> {
    let selection = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(button.into()),
    });
    cx.background_spawn(async move { selection.await.ok()?.ok()??.into_iter().next() })
}

/// Returns the folder that contains the latest repository. A new Mac has none, so
/// the home folder is the first proposal.
fn parent_for_new_repositories(repositories: &[PathBuf]) -> PathBuf {
    let latest = repositories.first().and_then(|path| path.parent());
    latest
        .map(Path::to_owned)
        .or_else(std::env::home_dir)
        .unwrap_or_default()
}

/// Returns the short path of the folder for the repository at an address.
fn proposed_folder(parent: &Path, address: &str) -> String {
    format::path(&parent.join(name_from_address(address)))
}

/// Returns the last part of an address without the extension.
fn name_from_address(address: &str) -> &str {
    let address = address.trim().trim_end_matches('/');
    let name = address.rsplit(['/', ':']).next().unwrap_or_default();
    match name.strip_suffix(".git").unwrap_or(name) {
        "." | ".." => "",
        name => name,
    }
}

/// Replaces `~` with the home folder.
fn full_path(path: &str) -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    match path.strip_prefix('~') {
        Some("") => home,
        Some(rest) if rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(path),
    }
}

/// Returns whether a text from the clipboard is the address of a repository.
fn is_address(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() || text.contains(char::is_whitespace) {
        return false;
    }
    if let Some((scheme, rest)) = text.split_once("://") {
        let is_web = matches!(scheme, "http" | "https");
        let segments = rest.trim_end_matches('/').split('/').count();
        // A page of a file or of an issue has a longer address.
        let is_repository =
            rest.ends_with(".git") || (segments == 3 && WebPages::from_remote(text).is_some());
        return matches!(scheme, "ssh" | "git") || (is_web && is_repository);
    }
    // The short form of SSH, such as `git@github.com:owner/name.git`.
    text.split_once(':').is_some_and(|(server, path)| {
        server.contains('@') && !server.contains('/') && path.contains('/')
    })
}

#[cfg(test)]
mod tests {
    use gpui_kit::{ClipboardItem, TestAppContext, test::TestWindowExt as _};
    use nenrin_git::testing::{self, TestRepository};

    use super::*;
    use crate::{actions, ui::dialogs::testing::TestWindow};

    fn root(window: &TestWindow) -> PathBuf {
        let model = window.model();
        model.read_with(&window.cx, |model, _| model.repository().root().to_owned())
    }

    fn open_clone(window: &mut TestWindow) {
        window.update(|window, cx| {
            window.dispatch_action(Box::new(actions::CloneRepository), cx);
        });
    }

    #[test]
    fn an_address_leads_to_a_repository() {
        for address in [
            "https://github.com/harbor/tides",
            "https://github.com/harbor/tides/",
            "https://example.com/deep/path/tides.git",
            "ssh://git@example.com/tides",
            "git@github.com:harbor/tides.git",
            " git@github.com:harbor/tides.git\n",
        ] {
            assert!(is_address(address), "{address}");
        }
        for text in [
            "",
            "tides",
            "https://example.com",
            "https://github.com/harbor/tides/issues/1",
            "git clone https://github.com/harbor/tides",
            "name@example.com",
            "/Users/mina/tides",
        ] {
            assert!(!is_address(text), "{text}");
        }
    }

    #[test]
    fn the_folder_has_the_name_of_the_repository() {
        for (address, name) in [
            ("https://github.com/harbor/tides.git", "tides"),
            ("https://github.com/harbor/tides/", "tides"),
            ("git@example.com:tides.git", "tides"),
            ("/srv/git/tides", "tides"),
            ("", ""),
            ("..", ""),
        ] {
            assert_eq!(name_from_address(address), name, "{address}");
        }
        let proposed = proposed_folder(Path::new("/work"), "git@example.com:a/tides.git");
        assert_eq!(proposed, "/work/tides");
        let known = [PathBuf::from("/work/harbor"), PathBuf::from("/other/a")];
        assert_eq!(parent_for_new_repositories(&known), Path::new("/work"));
    }

    #[test]
    fn a_tilde_is_the_home_folder() {
        let home = std::env::home_dir().unwrap();
        assert_eq!(full_path("~"), home);
        assert_eq!(full_path("~/work/a"), home.join("work/a"));
        assert_eq!(full_path("/work/~a"), Path::new("/work/~a"));
        assert!(full_path("work").is_relative());
    }

    #[test]
    fn a_new_repository_does_not_replace_another() {
        let test = TestRepository::new();
        let first = test.commit("Start");
        let git = testing::git();
        let root = test.repository().root();
        let opened = open_or_create(&git, root).unwrap();
        assert_eq!(opened.head().unwrap().commit(), Some(first));

        test.write("nested/a.txt", "one\n");
        let nested = root.join("nested").canonicalize().unwrap();
        assert_eq!(open_or_create(&git, &nested).unwrap().root(), nested);
        assert!(open_or_create(&git, &root.join("missing")).is_err());
    }

    #[gpui_kit::test]
    fn a_clone_opens_the_new_repository(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let first = test.commit("Start");
        let mut window = TestWindow::empty(cx);
        open_clone(&mut window);
        assert!(!window.is_enabled("Clone"));
        window.write(&test.repository().root().to_string_lossy());
        assert!(window.is_enabled("Clone"));

        let folder = test.beside("copy");
        window.write_to("Folder", "copy");
        assert!(!window.is_enabled("Clone"), "the path has no start");
        window.write(&folder.to_string_lossy());
        window.press("enter");
        assert_eq!(root(&window), folder);
        assert_eq!(window.snapshot().status.head.commit(), Some(first));
        assert!(!window.has("Clone"), "the dialog disappears");
    }

    #[gpui_kit::test]
    fn a_failed_clone_keeps_the_fields(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let mut window = TestWindow::empty(cx);
        open_clone(&mut window);
        window.write(&test.beside("missing").to_string_lossy());
        window.write_to("Folder", &test.beside("copy").to_string_lossy());
        window.click("Clone");
        assert!(window.is_enabled("Clone"), "the user can try again");
        let has_problem = |window: &mut TestWindow| {
            window.update(|window, _| window.try_find("problem").is_some())
        };
        assert!(has_problem(&mut window));
        window.write_to("Address", "/another");
        assert!(!has_problem(&mut window));
        window.click("Cancel");
        assert!(!window.has("Clone"));
    }

    #[gpui_kit::test]
    fn a_stopped_clone_leaves_no_folder(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let folder = test.beside("copy");
        let source = test.repository().root().to_string_lossy().into_owned();
        let mut window = TestWindow::empty(cx);
        let shell = window.shell.downgrade();
        let form = window.update(|window, cx| {
            let git = testing::git();
            let form = cx.new(|cx| CloneRepository::new(git, shell, &source, window, cx));
            form.update(cx, |form, cx| {
                let path = folder.to_string_lossy().into_owned();
                let field = form.folder.clone();
                field.update(cx, |field, cx| field.set_value(path, window, cx));
                assert!(!form.stop(), "no clone runs");
                form.start(window, cx);
                assert!(form.stop());
            });
            form
        });
        form.read_with(&window.cx, |form, _| {
            assert!(!form.is_running());
            assert_eq!(form.problem, None);
        });
        assert!(!folder.exists());
    }

    #[gpui_kit::test]
    fn the_folder_follows_the_address_until_an_edit(cx: &mut TestAppContext) {
        cx.write_to_clipboard(ClipboardItem::new_string(
            "git@github.com:harbor/tides.git".to_owned(),
        ));
        let mut window = TestWindow::empty(cx);
        window.update(|_, cx| {
            Settings::update(cx, |values| values.remember(Path::new("/work/harbor")));
        });
        open_clone(&mut window);
        let value = |window: &mut TestWindow, label: &str| {
            let field = window.find(label).unwrap();
            field.value().unwrap_or_default().to_owned()
        };
        assert_eq!(
            value(&mut window, "Address"),
            "git@github.com:harbor/tides.git"
        );
        assert_eq!(value(&mut window, "Folder"), "/work/tides");
        window.write("/srv/buoys.git");
        assert_eq!(value(&mut window, "Folder"), "/work/buoys");
        window.write_to("Folder", "/work/mine");
        window.write_to("Address", "/srv/other.git");
        assert_eq!(value(&mut window, "Folder"), "/work/mine");

        window.click("Choose…");
        let select = |_: &_| Some(vec![PathBuf::from("/elsewhere")]);
        window.cx.simulate_path_prompt_response(select);
        assert_eq!(value(&mut window, "Folder"), "/elsewhere/other");
    }

    #[gpui_kit::test]
    fn creates_a_repository_in_a_folder(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let folder = test.beside("new");
        std::fs::create_dir(&folder).unwrap();
        let mut window = TestWindow::empty(cx);
        window.update(|window, cx| {
            window.dispatch_action(Box::new(actions::CreateRepository), cx);
        });
        assert!(window.cx.did_prompt_for_paths());
        let selected = folder.clone();
        window
            .cx
            .simulate_path_prompt_response(move |_| Some(vec![selected]));
        window.settle();
        assert_eq!(root(&window), folder);
    }
}
