//! The details of a commit, or the difference between two commits.

mod view;

use std::{path::PathBuf, sync::Arc};

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, Point, ScrollHandle,
    ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle, Window,
};
use nenrin_git::{
    Commit, CommitDetails, DiffOptions, DiffTarget, Error, FileSummary, Oid, Repository,
};

use super::labels::{self, Label};
use crate::{
    model::{RepositoryEvent, RepositoryModel},
    settings::Settings,
    ui::diff_view::DiffView,
};

/// What the panel describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject {
    Nothing,
    Commit(Oid),
    /// The difference between an older and a newer commit.
    Range {
        from: Oid,
        to: Oid,
    },
    /// More commits than a comparison can show.
    Many(usize),
}

/// The information that Git returned for a [`Subject`].
enum Content {
    /// The files are in [`Details::files`].
    Commit(Arc<CommitDetails>),
    Range {
        from: Arc<Commit>,
        to: Arc<Commit>,
    },
}

pub struct Details {
    model: Entity<RepositoryModel>,
    pub(super) subject: Subject,
    content: Option<Content>,
    error: Option<SharedString>,
    files: Vec<FileSummary>,
    pub(super) selected: Option<usize>,
    /// The file that the user follows through the history, with the names that
    /// it had before.
    followed: Vec<PathBuf>,
    /// Whether the next call of [`Self::show`] selects another file, also in the
    /// same commit.
    has_new_file: bool,
    labels: Vec<Label>,
    pub(super) diff: Entity<DiffView>,
    /// Whether the difference takes the whole page.
    is_expanded: bool,
    reading: Task<()>,
    reading_diff: Task<()>,
    scroll: UniformListScrollHandle,
    message_scroll: ScrollHandle,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl Focusable for Details {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Details {
    pub fn new(model: Entity<RepositoryModel>, cx: &mut Context<Self>) -> Self {
        let mut ignores_spaces = Settings::get(cx).ignores_spaces;
        let subscriptions = [
            cx.observe_global::<Settings>(move |this, cx| {
                let current = Settings::get(cx).ignores_spaces;
                if std::mem::replace(&mut ignores_spaces, current) != current {
                    this.read_diff(cx);
                }
            }),
            cx.subscribe(&model, |this, _, event, cx| {
                if matches!(event, RepositoryEvent::Refreshed) {
                    this.update_labels(cx);
                }
            }),
        ];
        Self {
            model,
            subject: Subject::Nothing,
            content: None,
            error: None,
            files: Vec::new(),
            selected: None,
            followed: Vec::new(),
            has_new_file: false,
            labels: Vec::new(),
            diff: cx.new(|cx| DiffView::new("No file is selected", cx)),
            is_expanded: false,
            reading: Task::ready(()),
            reading_diff: Task::ready(()),
            scroll: UniformListScrollHandle::new(),
            message_scroll: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        }
    }

    pub fn is_expanded(&self) -> bool {
        self.is_expanded
    }

    /// Shows only the difference, or also the message and the list of files.
    pub fn set_expanded(&mut self, is_expanded: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.is_expanded = is_expanded && self.selected.is_some();
        if self.is_expanded {
            // The arrow keys scroll the difference.
            self.diff.focus_handle(cx).focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    /// Shows the message and the list of files again, and keeps the focus.
    pub fn collapse(&mut self, cx: &mut Context<Self>) {
        self.is_expanded = false;
        cx.notify();
    }

    /// Selects this file in every commit. `None` selects the first file.
    pub fn follow(&mut self, path: Option<PathBuf>) {
        if self.followed.first() != path.as_ref() {
            self.followed = path.into_iter().collect();
            self.has_new_file = true;
        }
    }

    pub fn show(&mut self, subject: Subject, cx: &mut Context<Self>) {
        let has_new_file = std::mem::take(&mut self.has_new_file);
        if self.subject == subject && !has_new_file {
            return;
        }
        self.subject = subject;
        self.reading = Task::ready(());
        let repository = self.model.read(cx).repository().clone();
        let work = match subject {
            Subject::Nothing | Subject::Many(_) => {
                self.install(None, Vec::new(), cx);
                return;
            }
            Subject::Commit(id) => cx.background_spawn(async move { read(&repository, id) }),
            Subject::Range { from, to } => {
                cx.background_spawn(async move { compare(&repository, from, to) })
            }
        };
        self.reading = cx.spawn(async move |this, cx| {
            let result = work.await;
            // The window can be closed.
            let _ = this.update(cx, |this, cx| match result {
                Ok((content, files)) => this.install(Some(content), files, cx),
                Err(error) => {
                    this.install(None, Vec::new(), cx);
                    this.error = Some(error.to_string().into());
                }
            });
        });
        cx.notify();
    }

    fn install(
        &mut self,
        content: Option<Content>,
        files: Vec<FileSummary>,
        cx: &mut Context<Self>,
    ) {
        self.content = content;
        self.error = None;
        self.selected = self.preferred(&files);
        self.files = files;
        if self.selected.is_none() {
            self.is_expanded = false;
        }
        self.scroll
            .scroll_to_item(self.selected.unwrap_or_default(), ScrollStrategy::Center);
        self.message_scroll.set_offset(Point::default());
        self.update_labels(cx);
        self.read_diff(cx);
    }

    /// Returns the file to select in a new list, and learns its previous name.
    fn preferred(&mut self, files: &[FileSummary]) -> Option<usize> {
        let followed = files
            .iter()
            .position(|file| self.followed.contains(&file.path));
        if let Some(old_path) = followed.and_then(|index| files[index].old_path.clone())
            && !self.followed.contains(&old_path)
        {
            self.followed.push(old_path);
        }
        let has_same_name = |file: &FileSummary| {
            let mut followed = self.followed.iter();
            followed.any(|path| path.file_name() == file.path.file_name())
        };
        followed
            .or_else(|| files.iter().position(has_same_name))
            .or((!files.is_empty()).then_some(0))
    }

    fn update_labels(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.model.read(cx).snapshot();
        let id = match self.subject {
            Subject::Commit(id) => Some(id),
            _ => None,
        };
        self.labels = snapshot
            .zip(id)
            .and_then(|(snapshot, id)| labels::labels(snapshot).remove(&id))
            .unwrap_or_default();
        cx.notify();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.files.len() || self.selected == Some(index) {
            return;
        }
        self.selected = Some(index);
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        self.read_diff(cx);
        cx.notify();
    }

    fn step(&mut self, distance: isize, cx: &mut Context<Self>) {
        if let (Some(selected), Some(last)) = (self.selected, self.files.len().checked_sub(1)) {
            self.select(selected.saturating_add_signed(distance).min(last), cx);
        }
    }

    fn target(&self, file: &FileSummary) -> Option<DiffTarget> {
        let (path, old_path) = (file.path.clone(), file.old_path.clone());
        match self.subject {
            Subject::Commit(id) => Some(DiffTarget::Commit { id, path, old_path }),
            Subject::Range { from, to } => Some(DiffTarget::Commits {
                from,
                to,
                path,
                old_path,
            }),
            Subject::Nothing | Subject::Many(_) => None,
        }
    }

    fn read_diff(&mut self, cx: &mut Context<Self>) {
        let file = self.selected.and_then(|index| self.files.get(index));
        let Some(target) = file.and_then(|file| self.target(file)) else {
            self.reading_diff = Task::ready(());
            self.diff
                .update(cx, |diff, cx| diff.clear("No file is selected", cx));
            return;
        };
        self.diff.update(cx, |diff, cx| diff.set_reading(true, cx));
        let options = DiffOptions {
            ignores_spaces: Settings::get(cx).ignores_spaces,
            ..DiffOptions::default()
        };
        let repository = self.model.read(cx).repository().clone();
        let work = cx.background_spawn(async move { repository.diff(&target, options) });
        // A new task replaces this one, so an old result never appears.
        self.reading_diff = cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.diff.update(cx, |diff, cx| match result {
                    Ok(file) => diff.set_file(file, Vec::new(), cx),
                    Err(error) => diff.set_error(error.to_string(), cx),
                });
            });
        });
    }
}

type Read = (Content, Vec<FileSummary>);

fn read(repository: &Repository, id: Oid) -> Result<Read, Error> {
    let mut details = repository.details(id)?;
    let files = std::mem::take(&mut details.files);
    Ok((Content::Commit(Arc::new(details)), files))
}

fn compare(repository: &Repository, from: Oid, to: Oid) -> Result<Read, Error> {
    let files = repository.compare(from, to)?;
    let from = Arc::new(repository.details(from)?.commit);
    let to = Arc::new(repository.details(to)?.commit);
    Ok((Content::Range { from, to }, files))
}
