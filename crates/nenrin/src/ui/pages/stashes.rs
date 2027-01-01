//! The page with the saved changes.

use std::{collections::HashMap, ops::Range, path::PathBuf, rc::Rc};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Rems, Render,
    Role, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        list::ListItem,
        menu::{ContextMenuExt as _, PopupMenuItem},
        resizable::{h_resizable, resizable_panel, v_resizable},
        scroll::Scrollbar,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, rems, uniform_list,
};
use nenrin_git::{DiffOptions, DiffTarget, Error, FileSummary, Oid, Operation, Repository, Stash};

use super::{CONTENT_WIDTH, LIST_WIDTH, LIST_WIDTHS};
use crate::{
    actions::{
        Confirm, CopyRow, LIST_CONTEXT, Remove, SaveStash, SelectFirst, SelectLast, SelectNext,
        SelectPrevious, dispatch,
    },
    assets::IconName,
    format,
    model::{RepositoryEvent, RepositoryModel, Request},
    settings::Settings,
    theme::{BODY, CAPTION, change_color},
    ui::{
        diff_view::DiffView,
        elements::{
            button_caption, button_code, button_line, button_line_caption, caption, copy,
            empty_actions, explained, header, item_row, list_item, one_line, reading,
        },
        selection::Selection,
    },
};

/// Shows about 5 files.
const FILES_HEIGHT: f32 = 150.;
const FILES_HEIGHTS: (f32, f32) = (60., 480.);
/// The smallest width of the message beside the buttons.
const MESSAGE_WIDTH: f32 = 200.;
/// Two lines of text with space around them.
const STASH_HEIGHT: Rems = rems(3.5);
const FILE_HEIGHT: Rems = rems(1.75);
/// The position of the commit with the untracked files in the parents of a
/// stash. The other parents are the current commit and the index.
const UNTRACKED_PARENT: usize = 2;

const NO_STASH: &str = "Select a stash to see its changes";
const NO_FILE: &str = "Select a file to see its changes";

/// A file in a stash.
#[derive(Clone, Debug, PartialEq, Eq)]
struct StashFile {
    /// The commit that contains the change. Git keeps the untracked files in
    /// another commit.
    commit: Oid,
    summary: FileSummary,
}

/// The files of a stash, or the reason why Git cannot read them.
type Files = Result<Rc<[StashFile]>, SharedString>;

pub struct StashesPage {
    model: Entity<RepositoryModel>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    stashes: Vec<Stash>,
    selection: Selection<Oid>,
    /// A stash never changes, so the page reads the files of each one once.
    files: HashMap<Oid, Files>,
    is_reading: bool,
    files_focus: FocusHandle,
    files_scroll: UniformListScrollHandle,
    file_selection: Selection<PathBuf>,
    diff: Entity<DiffView>,
    /// The number of the latest request for a difference.
    diff_request: u64,
    _subscriptions: [Subscription; 3],
}

impl Focusable for StashesPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Reads the files of a stash with the untracked ones.
fn read_files(repository: &Repository, id: Oid) -> Result<Vec<StashFile>, Error> {
    let details = repository.details(id)?;
    let untracked = match details.commit.parents.get(UNTRACKED_PARENT) {
        Some(&commit) => repository
            .details(commit)?
            .files
            .into_iter()
            .map(|summary| StashFile { commit, summary })
            .collect(),
        None => Vec::new(),
    };
    let tracked = details.files.into_iter().map(|summary| StashFile {
        commit: id,
        summary,
    });
    Ok(tracked.chain(untracked).collect())
}

/// Splits the description of a stash into the text of the user and the branch.
/// Git writes `On main: text`, or `WIP on main: 1a2b3c4 Subject` without a text.
fn describe(message: &str) -> (SharedString, Option<SharedString>) {
    let branch = |name: &str| (name != "(no branch)").then(|| SharedString::from(name.to_owned()));
    let parts = |prefix: &str| message.strip_prefix(prefix)?.split_once(": ");
    if let Some((name, text)) = parts("On ") {
        (text.to_owned().into(), branch(name))
    } else if let Some((name, _)) = parts("WIP on ") {
        ("Changes without a message".into(), branch(name))
    } else {
        (message.to_owned().into(), None)
    }
}

impl StashesPage {
    pub fn new(
        model: Entity<RepositoryModel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.subscribe_in(&model, window, |this, _, event, window, cx| {
                if matches!(event, RepositoryEvent::Refreshed) {
                    this.synchronize(window, cx);
                }
            }),
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.observe_global_in::<Settings>(window, |this, _, cx| this.read_diff(cx)),
        ];
        let mut page = Self {
            model,
            focus: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            stashes: Vec::new(),
            selection: Selection::default(),
            files: HashMap::new(),
            is_reading: false,
            files_focus: cx.focus_handle().tab_stop(true),
            files_scroll: UniformListScrollHandle::new(),
            file_selection: Selection::default(),
            diff: cx.new(|cx| DiffView::new(NO_STASH, cx)),
            diff_request: 0,
            _subscriptions: subscriptions,
        };
        page.synchronize(window, cx);
        page
    }

    /// Shows the latest stashes, and the content of the first one after an empty list.
    fn synchronize(&mut self, window: &Window, cx: &mut Context<Self>) {
        let was_empty = self.stashes.is_empty();
        self.update_stashes(cx);
        if was_empty
            && self.selection.is_free(&self.focus, window)
            && let Some(first) = self.stashes.first()
        {
            self.select(first.id, cx);
        }
    }

    fn update_stashes(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.model.read(cx).snapshot();
        let stashes = snapshot.map(|snapshot| snapshot.stashes.clone());
        let stashes = stashes.unwrap_or_default();
        if stashes == self.stashes {
            return;
        }
        let previous = ids(&self.stashes);
        self.stashes = stashes;
        let order = ids(&self.stashes);
        self.files.retain(|id, _| order.contains(id));
        let selected = self.selection.cursor().copied();
        self.selection.update(&previous, &order);
        if self.selection.cursor().copied() != selected {
            self.show_files(cx);
        }
        cx.notify();
    }

    fn selected(&self) -> Option<&Stash> {
        let cursor = self.selection.cursor()?;
        self.stashes.iter().find(|stash| stash.id == *cursor)
    }

    fn selected_files(&self) -> Option<&Files> {
        self.files.get(self.selection.cursor()?)
    }

    fn select(&mut self, id: Oid, cx: &mut Context<Self>) {
        if self.selection.cursor() != Some(&id) {
            self.selection.select(id);
            self.show_files(cx);
        }
        cx.notify();
    }

    fn step(&mut self, distance: isize, cx: &mut Context<Self>) {
        let order = ids(&self.stashes);
        let mut selection = self.selection.clone();
        selection.step(distance, false, &order);
        if let Some(&id) = selection.cursor() {
            self.select(id, cx);
            let index = order.iter().position(|other| *other == id);
            self.scroll
                .scroll_to_item(index.unwrap_or_default(), ScrollStrategy::Nearest);
        }
    }

    /// Returns a stash whose files the page does not know yet. The selected
    /// stash is the first.
    fn next_unknown(&self) -> Option<Oid> {
        let selected = self.selection.cursor().copied();
        let all = self.stashes.iter().map(|stash| stash.id);
        selected
            .into_iter()
            .chain(all)
            .find(|id| !self.files.contains_key(id))
    }

    /// Reads the files of a stash in the background.
    fn read(&mut self, id: Oid, cx: &mut Context<Self>) {
        self.is_reading = true;
        let repository = self.model.read(cx).repository().clone();
        let reading = cx.background_spawn(async move { read_files(&repository, id) });
        cx.spawn(async move |this, cx| {
            let result = reading.await;
            // The window can show another repository.
            let _ = this.update(cx, |this, cx| {
                this.is_reading = false;
                let files = result
                    .map(Rc::from)
                    .map_err(|error| error.to_string().into());
                this.files.insert(id, files);
                if this.selection.cursor() == Some(&id) {
                    this.show_files(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Selects the first file of the selected stash.
    fn show_files(&mut self, cx: &mut Context<Self>) {
        self.file_selection.clear();
        if let Some(Ok(files)) = self.selected_files()
            && let Some(first) = files.first()
        {
            self.file_selection.select(first.summary.path.clone());
        }
        self.files_scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.read_diff(cx);
    }

    fn selected_file(&self) -> Option<&StashFile> {
        let path = self.file_selection.cursor()?;
        let files = self.selected_files()?.as_ref().ok()?;
        files.iter().find(|file| file.summary.path == *path)
    }

    fn select_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.file_selection.cursor() != Some(&path) {
            self.file_selection.select(path);
            self.read_diff(cx);
        }
        cx.notify();
    }

    fn step_file(&mut self, distance: isize, cx: &mut Context<Self>) {
        let Some(Ok(files)) = self.selected_files() else {
            return;
        };
        let order: Vec<PathBuf> = files.iter().map(|file| file.summary.path.clone()).collect();
        let mut selection = self.file_selection.clone();
        selection.step(distance, false, &order);
        if let Some(path) = selection.cursor().cloned() {
            let index = order.iter().position(|other| *other == path);
            self.files_scroll
                .scroll_to_item(index.unwrap_or_default(), ScrollStrategy::Nearest);
            self.select_file(path, cx);
        }
    }

    /// Reads the difference of the selected file in the background.
    fn read_diff(&mut self, cx: &mut Context<Self>) {
        self.diff_request += 1;
        let request = self.diff_request;
        let Some(file) = self.selected_file().cloned() else {
            let text = if self.selection.is_empty() {
                NO_STASH
            } else {
                NO_FILE
            };
            self.diff.update(cx, |diff, cx| diff.clear(text, cx));
            return;
        };
        self.diff.update(cx, |diff, cx| diff.set_reading(true, cx));
        let repository = self.model.read(cx).repository().clone();
        let options = DiffOptions {
            ignores_spaces: Settings::get(cx).ignores_spaces,
            ..DiffOptions::default()
        };
        let reading = cx.background_spawn(async move {
            let target = DiffTarget::Commit {
                id: file.commit,
                path: file.summary.path,
                old_path: file.summary.old_path,
            };
            repository.diff(&target, options)
        });
        cx.spawn(async move |this, cx| {
            let result = reading.await;
            let _ = this.update(cx, |this, cx| {
                // The user can select another file before the first one appears.
                if this.diff_request != request {
                    return;
                }
                this.diff.update(cx, |diff, cx| match result {
                    Ok(file) => diff.set_file(file, Vec::new(), cx),
                    Err(error) => diff.set_error(error.to_string(), cx),
                });
            });
        })
        .detach();
    }

    /// Performs an operation with a stash that the list still contains.
    fn perform(&self, id: Oid, build: fn(Oid) -> Operation, cx: &mut Context<Self>) {
        let exists = self.stashes.iter().any(|stash| stash.id == id);
        if exists && !self.is_changing(id, cx) {
            self.model
                .update(cx, |model, cx| model.perform(build(id), cx));
        }
    }

    fn perform_with_selected(&self, build: fn(Oid) -> Operation, cx: &mut Context<Self>) {
        if let Some(&id) = self.selection.cursor() {
            self.perform(id, build, cx);
        }
    }

    /// Returns whether an operation with this stash runs or waits. A second click has
    /// no target.
    fn is_changing(&self, stash: Oid, cx: &App) -> bool {
        self.model.read(cx).is_performing(|request| {
            matches!(
                request,
                Request::Perform(Operation::ApplyStash { id, .. } | Operation::DropStash { id })
                    if *id == stash
            )
        })
    }
}

fn ids(stashes: &[Stash]) -> Vec<Oid> {
    stashes.iter().map(|stash| stash.id).collect()
}

const fn apply(id: Oid) -> Operation {
    Operation::ApplyStash { id, drops: false }
}

const fn pop(id: Oid) -> Operation {
    Operation::ApplyStash { id, drops: true }
}

const fn delete(id: Oid) -> Operation {
    Operation::DropStash { id }
}

impl StashesPage {
    /// Shows a stash. The list of GPUI Kit knows its selected row only by its position, so a
    /// uniform list draws only the visible rows, and [`Selection`] keeps the selected stash.
    fn render_stash(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(stash) = self.stashes.get(index) else {
            return div().into_any_element();
        };
        let id = stash.id;
        let (title, branch) = describe(&stash.message);
        let age = format::age(stash.created_at, format::now());
        let files = match self.files.get(&id) {
            Some(Ok(files)) => Some(format::count(files.len(), "file")),
            Some(Err(_)) | None => None,
        };
        let facts: Vec<String> = branch
            .map(|branch| format!("from {branch}"))
            .into_iter()
            .chain(files)
            .collect();
        let label = [&[title.to_string(), age.clone()], facts.as_slice()].concat();
        let is_selected = self.selection.contains(&id);
        let is_current = self.focus.is_focused(window) && is_selected;
        let row =
            list_item(("stash", index), label.join(", "), is_selected)
                .when(is_current, |this| this.aria_active_descendant())
                .w_full()
                .h(STASH_HEIGHT)
                .px_4()
                .text_size(BODY)
                .child(
                    v_flex()
                        .size_full()
                        .min_w_0()
                        .justify_center()
                        .gap_1()
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap_3()
                                .child(button_line("title", title).flex_1())
                                .child(button_caption(age, cx).flex_none()),
                        )
                        .child(h_flex().min_w_0().gap_3().children(
                            facts.into_iter().enumerate().map(|(index, fact)| {
                                button_line_caption(("fact", index), fact, cx)
                            }),
                        )),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.select(id, cx);
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.select(id, cx);
                    }),
                );
        item_row(index, id, row)
            .context_menu({
                let page = cx.weak_entity();
                move |menu, _, _| {
                    let item = |label: &'static str, icon, build: fn(Oid) -> Operation| {
                        let page = page.clone();
                        PopupMenuItem::new(label)
                            .icon(icon)
                            .on_click(move |_, _, cx| {
                                // The window can show another repository.
                                let _ = page.update(cx, |page, cx| page.perform(id, build, cx));
                            })
                    };
                    menu.item(item("Apply", IconName::ArchiveRestore, apply))
                        .item(item("Apply and drop", IconName::ArchiveRestore, pop))
                        .separator()
                        .item(item("Drop", IconName::Trash, delete).danger())
                }
            })
            .into_any_element()
    }

    fn render_stashes(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("stashes")
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .key_context(LIST_CONTEXT)
            .role(Role::List)
            .aria_label("Stashes")
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| this.step(isize::MIN, cx)))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| this.step(isize::MAX, cx)))
            .on_action(
                cx.listener(|this, _: &Confirm, _, cx| this.perform_with_selected(apply, cx)),
            )
            .on_action(
                cx.listener(|this, _: &Remove, _, cx| this.perform_with_selected(delete, cx)),
            )
            .on_action(cx.listener(|this, _: &CopyRow, window, cx| {
                if let Some(stash) = this.selected() {
                    copy(describe(&stash.message).0, "the message", window, cx);
                }
            }))
            .child(
                uniform_list(
                    "stash-rows",
                    self.stashes.len(),
                    cx.processor(|this, range: Range<usize>, window, cx| {
                        range
                            .map(|index| this.render_stash(index, window, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .track_scroll(&self.scroll),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .into_any_element()
    }

    /// Shows the selected stash with its commands.
    fn render_summary(&self, stash: &Stash, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = stash.id;
        let is_changing = self.is_changing(id, cx);
        let (title, _) = describe(&stash.message);
        let button = |name: &'static str, label: &'static str, build: fn(Oid) -> Operation| {
            Button::new(name)
                .small()
                .label(label)
                .disabled(is_changing)
                .on_click(cx.listener(move |this, _, _, cx| this.perform(id, build, cx)))
        };
        h_flex()
            .flex_none()
            // In a narrow window, the buttons are below the message.
            .flex_wrap()
            .min_h_12()
            .gap_2()
            .px_4()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(MESSAGE_WIDTH))
                    .text_size(BODY)
                    .child(one_line("title", title).font_semibold())
                    .child(caption(format::date_time(stash.created_at), cx)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(
                        button("apply", "Apply", apply)
                            .primary()
                            .tooltip("Restore the changes and keep the stash"),
                    )
                    .child(
                        button("pop", "Apply and drop", pop)
                            .outline()
                            .tooltip("Restore the changes and delete the stash"),
                    )
                    .child(
                        button("drop", "Drop", delete)
                            .outline()
                            .tooltip("Delete the stash"),
                    ),
            )
    }

    /// Shows a file of the stash. A uniform list draws only the visible rows of a large stash.
    fn render_file(file: &StashFile, index: usize, is_selected: bool, cx: &App) -> ListItem {
        let summary = &file.summary;
        let kind = format::change_name(summary.kind);
        let (folder, name) = format::folder_and_name(&summary.path);
        let lines = match summary.lines {
            Some((added, removed)) => format!("{added} added lines, {removed} removed lines"),
            None => "binary file".to_owned(),
        };
        let label = format!("{folder}{name}, {kind}, {lines}");
        let theme = cx.theme();
        list_item(("file", index), label, is_selected)
            .w_full()
            .h(FILE_HEIGHT)
            .px_4()
            .text_size(BODY)
            .child(
                h_flex()
                    .size_full()
                    .min_w_0()
                    .gap_2()
                    .child(
                        button_code(format::change_letter(summary.kind), cx)
                            .flex_none()
                            .w_4()
                            .text_size(CAPTION)
                            .text_color(change_color(summary.kind, cx)),
                    )
                    .child(button_line("name", name).flex_none().max_w_2_3())
                    .child(button_line_caption("folder", folder, cx).flex_1())
                    .map(|this| match summary.lines {
                        Some((added, removed)) => {
                            let count = |text, color| {
                                button_caption(text, cx).flex_none().text_color(color)
                            };
                            this.when(added > 0, |this| {
                                this.child(count(format!("+{added}"), theme.green))
                            })
                            .when(removed > 0, |this| {
                                this.child(count(format!("−{removed}"), theme.red))
                            })
                        }
                        None => this.child(button_caption("Binary", cx).flex_none()),
                    }),
            )
    }

    fn render_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let files = match self.selected_files() {
            Some(Ok(files)) => files.clone(),
            Some(Err(error)) => {
                let title = "Git cannot read the stash";
                return explained(IconName::CircleAlert, title, error.clone()).into_any_element();
            }
            None => return reading("Reading the files…", cx).into_any_element(),
        };
        div()
            .id("files")
            .relative()
            .size_full()
            .track_focus(&self.files_focus)
            .key_context(LIST_CONTEXT)
            .role(Role::List)
            .aria_label("Files of the stash")
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step_file(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step_file(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| this.step_file(isize::MIN, cx)))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| this.step_file(isize::MAX, cx)))
            .on_action(cx.listener(|this, _: &CopyRow, window, cx| {
                if let Some(path) = this.file_selection.cursor() {
                    copy(path.display().to_string(), "the path", window, cx);
                }
            }))
            .child(
                uniform_list(
                    "file-rows",
                    files.len(),
                    cx.processor(move |this, range: Range<usize>, window, cx| {
                        range
                            .map(|index| {
                                let path = files[index].summary.path.clone();
                                let is_selected = this.file_selection.contains(&path);
                                let is_current = this.files_focus.is_focused(window) && is_selected;
                                Self::render_file(&files[index], index, is_selected, cx)
                                    .when(is_current, |this| this.aria_active_descendant())
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, window, cx| {
                                            this.files_focus.focus(window, cx);
                                            this.select_file(path.clone(), cx);
                                        },
                                    ))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .track_scroll(&self.files_scroll),
            )
            .child(Scrollbar::vertical(&self.files_scroll))
            .into_any_element()
    }

    fn render_content(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.stashes.is_empty() {
            let explanation = "A stash keeps changes for later, and gives you a clean working tree. \
                               You can apply it on every branch.";
            let save = Button::new("save-first")
                .primary()
                .label("Stash the changes…")
                .on_click(dispatch(SaveStash));
            return explained(IconName::Archive, "There are no stashes", explanation)
                .content(empty_actions([save]))
                .into_any_element();
        }
        let details = match self.selected() {
            Some(stash) => self.render_details(stash, cx),
            None => self.diff.clone().into_any_element(),
        };
        h_resizable("stash-columns")
            .child(
                resizable_panel()
                    .size(px(LIST_WIDTH))
                    .size_range(px(LIST_WIDTHS.0)..px(LIST_WIDTHS.1))
                    .child(self.render_stashes(cx)),
            )
            .child(
                resizable_panel()
                    .size_range(CONTENT_WIDTH.to_pixels(window.rem_size())..Pixels::MAX)
                    .child(details),
            )
            .into_any_element()
    }

    /// Shows the content of the selected stash.
    fn render_details(&self, stash: &Stash, cx: &mut Context<Self>) -> AnyElement {
        let parts = v_resizable("stash-parts")
            .child(
                resizable_panel()
                    .size(px(FILES_HEIGHT))
                    .size_range(px(FILES_HEIGHTS.0)..px(FILES_HEIGHTS.1))
                    .child(self.render_files(cx)),
            )
            .child(resizable_panel().child(self.diff.clone()));
        v_flex()
            .size_full()
            .min_w_0()
            .child(self.render_summary(stash, cx))
            .child(div().flex_1().min_h_0().child(parts))
            .into_any_element()
    }
}

impl Render for StashesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The window calls this function only while the page is visible.
        if !self.is_reading
            && let Some(id) = self.next_unknown()
        {
            self.read(id, cx);
        }
        let is_empty = self.stashes.is_empty();
        v_flex()
            .size_full()
            // The list has the focus if the page shows one.
            .when(is_empty, |this| this.track_focus(&self.focus))
            .child(
                header("Stashes", cx)
                    .child(div().flex_1())
                    .when(!is_empty, |this| {
                        this.child(
                            Button::new("save")
                                .outline()
                                .small()
                                .icon(IconName::Archive)
                                .label("Stash the changes…")
                                .on_click(dispatch(SaveStash)),
                        )
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_content(window, cx)),
            )
    }
}

#[cfg(test)]
mod tests;
