//! The page with the commits, and the details of the selected commit.

mod blame;
mod details;
mod files;
mod graph;
mod labels;
mod list;
mod message;
mod rows;
mod search;
mod syntax;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, Window,
    component::{
        resizable::{h_resizable, resizable_panel},
        v_flex,
    },
    div, px,
};
use nenrin_git::{Filter, LogQuery, Oid, Scope};

use self::{
    blame::{Blame, BlameEvent, Target},
    details::{Details, Subject},
    list::{CommitList, ListEvent},
    search::{SearchBar, SearchEvent},
};
use crate::model::{Destination, RepositoryModel};

const DETAILS_WIDTH: f32 = 420.;
const DETAILS_WIDTHS: (f32, f32) = (320., 720.);

pub struct HistoryPage {
    model: Entity<RepositoryModel>,
    search: Entity<SearchBar>,
    list: Entity<CommitList>,
    details: Entity<Details>,
    /// The page with the lines of a file, which hides the list.
    blame: Option<OpenBlame>,
    /// Whether the page has started to read the commits.
    is_used: bool,
    _subscriptions: [Subscription; 3],
}

struct OpenBlame {
    view: Entity<Blame>,
    _events: Subscription,
}

impl Focusable for HistoryPage {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.blame {
            Some(blame) => blame.view.focus_handle(cx),
            None => self.list.focus_handle(cx),
        }
    }
}

impl HistoryPage {
    pub fn new(
        model: Entity<RepositoryModel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let list = cx.new(|cx| CommitList::new(model.clone(), cx));
        let details = cx.new(|cx| Details::new(model.clone(), cx));
        let search = cx.new(|cx| SearchBar::new(model.clone(), list.clone(), window, cx));
        let subscriptions = [
            cx.subscribe_in(&list, window, |this, list, event, window, cx| match event {
                ListEvent::Selected if this.blame.is_some() => {}
                ListEvent::Selected => {
                    let subject = list.read(cx).subject();
                    this.show_details(subject, cx);
                }
                ListEvent::Opened => this.details.focus_handle(cx).focus(window, cx),
            }),
            // The expanded difference takes the place of the list.
            cx.observe(&details, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &search,
                window,
                |this, search, event, window, cx| match event {
                    SearchEvent::Changed => this.set_query(search.read(cx).query(cx), cx),
                    SearchEvent::Left => this.list.focus_handle(cx).focus(window, cx),
                },
            ),
        ];
        Self {
            model,
            search,
            list,
            details,
            blame: None,
            is_used: false,
            _subscriptions: subscriptions,
        }
    }

    /// Shows a commit, the commits of a name or a file, or the origin of the
    /// lines of a file.
    pub fn show(&mut self, destination: &Destination, window: &mut Window, cx: &mut Context<Self>) {
        let is_first = !std::mem::replace(&mut self.is_used, true);
        match destination {
            Destination::Blame(path, id) => self.open_blame(path.clone(), *id, window, cx),
            _ => self.close_blame(cx),
        }
        let next = match destination {
            Destination::Name(name) => Some((Scope::Name(name.clone()), None)),
            Destination::FileHistory(path) => Some((Scope::Head, Some(path.clone()))),
            Destination::Commit(id) if self.list.read(cx).can_contain(*id) => None,
            Destination::Commit(_) => Some((Scope::All, None)),
            _ => is_first.then_some((Scope::All, None)),
        };
        if let Some((scope, followed)) = next {
            self.search
                .update(cx, |search, cx| search.reset(scope, followed, window, cx));
            // The commit below needs a list that already reads the commits.
            let query = self.search.read(cx).query(cx);
            self.set_query(query, cx);
        }
        if let Destination::Commit(id) = destination {
            self.list.update(cx, |list, cx| list.reveal(*id, cx));
        }
    }

    fn set_query(&mut self, query: LogQuery, cx: &mut Context<Self>) {
        if self.list.read(cx).is_showing(&query) {
            return;
        }
        self.list.update(cx, |list, cx| list.set_query(query, cx));
        if self.blame.is_none() {
            self.follow_query(cx);
        }
    }

    /// Selects the file of the query in every commit.
    fn follow_query(&mut self, cx: &mut Context<Self>) {
        let followed = match &self.list.read(cx).query().filter {
            Filter::Path(path) => Some(path.clone()),
            _ => None,
        };
        self.details
            .update(cx, |details, _| details.follow(followed));
    }

    fn show_details(&mut self, subject: Subject, cx: &mut Context<Self>) {
        self.details
            .update(cx, |details, cx| details.show(subject, cx));
    }

    fn open_blame(
        &mut self,
        path: PathBuf,
        id: Option<Oid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.details.update(cx, Details::collapse);
        let model = self.model.clone();
        let view = cx.new(|cx| Blame::new(model, Target { path, id }, cx));
        let events = cx.subscribe_in(&view, window, |this, view, event, window, cx| {
            match event {
                BlameEvent::Selected(id) => {
                    let path = view.read(cx).target().path.clone();
                    this.details
                        .update(cx, |details, _| details.follow(Some(path)));
                    this.show_details(id.map_or(Subject::Nothing, Subject::Commit), cx);
                }
                BlameEvent::Closed => {
                    this.close_blame(cx);
                    this.list.focus_handle(cx).focus(window, cx);
                }
            }
            cx.notify();
        });
        self.blame = Some(OpenBlame {
            view,
            _events: events,
        });
        cx.notify();
    }

    fn close_blame(&mut self, cx: &mut Context<Self>) {
        if self.blame.take().is_some() {
            self.follow_query(cx);
            let subject = self.list.read(cx).subject();
            self.show_details(subject, cx);
            cx.notify();
        }
    }

    /// Moves the focus to the search field.
    pub fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_blame(cx);
        self.details.update(cx, Details::collapse);
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }
}

impl Render for HistoryPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.details.read(cx).is_expanded() {
            return div().size_full().child(self.details.clone());
        }
        let details = resizable_panel()
            .size(px(DETAILS_WIDTH))
            .size_range(px(DETAILS_WIDTHS.0)..px(DETAILS_WIDTHS.1))
            .child(self.details.clone());
        let content = match &self.blame {
            Some(blame) if blame.view.read(cx).commit().is_some() => h_resizable("blame")
                .child(resizable_panel().child(blame.view.clone()))
                .child(details)
                .into_any_element(),
            // The code needs the width, so the details appear on demand.
            Some(blame) => blame.view.clone().into_any_element(),
            None => {
                let commits = v_flex()
                    .size_full()
                    .child(self.search.clone())
                    .child(div().flex_1().min_h_0().child(self.list.clone()));
                h_resizable("history")
                    .child(resizable_panel().child(commits))
                    .child(details)
                    .into_any_element()
            }
        };
        div().size_full().child(content)
    }
}
