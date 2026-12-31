//! The commits of the list, and their arrival in parts.

use std::ops::ControlFlow;

use futures_channel::mpsc;
use gpui_kit::{AppContext as _, Context, Task};
use nenrin_git::{
    Commit, Control, Error, Filter, GraphBuilder, GraphRow, LogQuery, Oid, Repository,
};

use super::graph;

/// Commits with their places in the graph.
#[derive(Debug, Default)]
pub struct Rows {
    pub commits: Vec<Commit>,
    /// The order of the commits for the selection.
    pub ids: Vec<Oid>,
    /// The graph is empty for a search, because the lines need all commits.
    pub graph: Vec<GraphRow>,
    /// The number of lanes of the widest row.
    pub lanes: u16,
}

impl Rows {
    fn arrange(commits: Vec<Commit>, builder: Option<&mut GraphBuilder>) -> Self {
        let graph: Vec<GraphRow> = builder.map_or_else(Vec::new, |builder| {
            commits.iter().map(|commit| builder.push(commit)).collect()
        });
        Self {
            ids: commits.iter().map(|commit| commit.id).collect(),
            lanes: graph.iter().map(graph::lanes).max().unwrap_or_default(),
            commits,
            graph,
        }
    }

    /// Adds the next part of the history.
    pub fn append(&mut self, mut part: Self) {
        self.commits.append(&mut part.commits);
        self.ids.append(&mut part.ids);
        self.graph.append(&mut part.graph);
        self.lanes = self.lanes.max(part.lanes);
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn position(&self, id: Oid) -> Option<usize> {
        self.ids.iter().position(|other| *other == id)
    }
}

/// A running reading of the history. It ends when the value is gone.
pub struct Reading {
    control: Control,
    _task: Task<()>,
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

impl Reading {
    /// Reads the history, and calls `on_part` for each part. `on_end` receives
    /// the result.
    pub fn start<T: 'static>(
        repository: Repository,
        query: LogQuery,
        cx: &mut Context<T>,
        on_part: impl Fn(&mut T, Rows, &mut Context<T>) + 'static,
        on_end: impl FnOnce(&mut T, Result<(), Error>, &mut Context<T>) + 'static,
    ) -> Self {
        let control = Control::default();
        let (sender, mut parts) = mpsc::unbounded();
        let work = cx.background_spawn({
            let control = control.clone();
            async move {
                let mut builder = (query.filter == Filter::None).then(GraphBuilder::default);
                repository.log_until_canceled(&query, &control, &mut |commits| {
                    let part = Rows::arrange(commits, builder.as_mut());
                    match sender.unbounded_send(part) {
                        Ok(()) => ControlFlow::Continue(()),
                        Err(_) => ControlFlow::Break(()),
                    }
                })
            }
        });
        let task = cx.spawn(async move |this, cx| {
            while let Ok(part) = parts.recv().await {
                if this.update(cx, |this, cx| on_part(this, part, cx)).is_err() {
                    return;
                }
            }
            let result = work.await;
            // The window can be closed.
            let _ = this.update(cx, |this, cx| on_end(this, result, cx));
        });
        Self {
            control,
            _task: task,
        }
    }

    /// Ends the reading. The commits that are already in the list stay there.
    pub fn stop(&self) {
        self.control.cancel();
    }
}
