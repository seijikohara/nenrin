//! An open repository, and the operations that run in it.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use futures_channel::mpsc;
use gpui_kit::{AppContext as _, Context, EventEmitter, SharedString, Task};
use nenrin_git::{
    Control, Error, Execution, Head, JournalEntry, Oid, Operation, Outcome, Progress, Repository,
};
use nenrin_macos::FolderWatcher;

use super::Snapshot;

/// The time to wait for more changes of files before the app reads them.
const SETTLE_TIME: Duration = Duration::from_millis(250);
/// The shortest time between two readings because of changed files.
const SHORTEST_INTERVAL: Duration = Duration::from_secs(1);
/// A build can change files all the time. The app then uses at most this part
/// of the time to read the repository.
const REFRESH_SHARE: u32 = 8;
/// The files that Git and Nenrin change while they work.
const INTERNAL_FOLDERS: [&str; 2] = ["objects", "nenrin"];

/// A change that the user requested.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Performs an operation.
    Perform(Operation),
    /// Reverses an operation. It must be the newest one.
    Undo {
        /// The number of the entry in the window.
        id: u64,
        /// The position in the window.
        head: Head,
    },
    /// Repeats the operation that the last undo reversed.
    Redo {
        /// The number of the entry in the window.
        id: u64,
        /// The position in the window.
        head: Head,
    },
}

/// A change that runs now.
#[derive(Clone, Debug)]
pub struct Activity {
    pub request: Request,
    /// The latest report of Git.
    pub progress: Option<Progress>,
    id: u64,
    group: Option<u64>,
    control: Control,
}

/// A request that has not started yet.
struct Waiting {
    request: Request,
    /// The steps with the same number belong together. A failure stops the steps
    /// after it.
    group: Option<u64>,
}

/// The latest operation. A user can repeat its commands in a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Performed {
    pub title: String,
    /// The list is empty if the operation has no equivalent in Git.
    pub commands: Vec<String>,
}

/// What a finished request did.
#[derive(Debug)]
pub struct Report {
    pub request: Request,
    pub result: Result<Outcome, Error>,
    /// The entry that the request added to the list of operations. Only an operation
    /// that changed the repository has an entry.
    pub entry: Option<JournalEntry>,
    /// The position after an undo or a redo.
    pub head: Option<Head>,
}

/// A page of the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Changes,
    History,
    Worktrees,
    Stashes,
    Undo,
}

/// A place that a link in the window leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    Page(Page),
    /// A commit in the history.
    Commit(Oid),
    /// The commits that changed a file.
    FileHistory(PathBuf),
    /// The origin of each line of a file. `None` means the file on the disk.
    Blame(PathBuf, Option<Oid>),
    /// The commits of a branch or a tag with this full name, such as
    /// `refs/heads/main`.
    Name(String),
    /// Another folder with a repository, such as a worktree.
    Repository(PathBuf),
}

/// What happened to a repository.
#[derive(Debug)]
pub enum RepositoryEvent {
    /// The repository has another state.
    Refreshed,
    /// A request is complete.
    Performed(Box<Report>),
    /// The user followed a link.
    Show(Destination),
}

/// An open repository.
pub struct RepositoryModel {
    repository: Repository,
    snapshot: Option<Arc<Snapshot>>,
    error: Option<SharedString>,
    activities: Vec<Activity>,
    waiting: VecDeque<Waiting>,
    latest: Option<Performed>,
    refresh: Refresh,
    refresh_duration: Duration,
    revision: u64,
    next_id: u64,
    /// Reads the repository after a change. `None` means that macOS does not report
    /// the changes of the files.
    watch: Option<Task<()>>,
}

/// The state of the reading of the repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refresh {
    Idle,
    Running,
    /// The repository changed during the reading.
    Outdated,
}

/// Requests in the same lane run one after another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lane {
    /// Changes of the repository on this Mac.
    Local,
    /// Exchanges with a server. They can take minutes, so local changes do not
    /// wait for them.
    Transfer,
}

impl Request {
    /// Describes the request, such as "Merge feature".
    pub fn title(&self) -> String {
        match self {
            Self::Perform(operation) => operation.title(),
            Self::Undo { .. } => "Undo".to_owned(),
            Self::Redo { .. } => "Redo".to_owned(),
        }
    }

    /// Returns whether the request exchanges commits with a server.
    pub fn is_transfer(&self) -> bool {
        match self {
            Self::Perform(operation) => {
                operation.is_transfer() || matches!(operation, Operation::Pull { .. })
            }
            Self::Undo { .. } | Self::Redo { .. } => false,
        }
    }

    fn lane(&self) -> Lane {
        if self.is_transfer() {
            Lane::Transfer
        } else {
            Lane::Local
        }
    }

    /// Runs the request. The function blocks.
    fn run(self, repository: &Repository, control: &Control) -> Report {
        let step = match &self {
            Self::Perform(operation) => {
                let Execution { result, entry } = repository.perform(operation, control);
                return Report {
                    request: self,
                    result,
                    entry,
                    head: None,
                };
            }
            Self::Undo { id, head } => repository.undo(*id, head),
            Self::Redo { id, head } => repository.redo(*id, head),
        };
        Report {
            request: self,
            head: step.as_ref().ok().map(|step| step.head.clone()),
            result: step.map(|step| Outcome::Done(step.entry.title)),
            // An undo and a redo change only the state of an entry.
            entry: None,
        }
    }
}

impl From<Operation> for Request {
    fn from(operation: Operation) -> Self {
        Self::Perform(operation)
    }
}

impl Activity {
    /// Returns the number of the request. No other request of the model has it.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Stops the request. The result explains what the request had already changed.
    pub fn cancel(&self) {
        self.control.cancel();
    }

    /// Returns whether the user stopped the request.
    pub fn is_canceled(&self) -> bool {
        self.control.is_canceled()
    }
}

impl EventEmitter<RepositoryEvent> for RepositoryModel {}

impl RepositoryModel {
    /// Reads a repository, and follows the changes of its files.
    pub fn new(repository: Repository, cx: &mut Context<Self>) -> Self {
        let watch = Self::watch(&repository, cx);
        let mut model = Self {
            repository,
            snapshot: None,
            error: None,
            activities: Vec::new(),
            waiting: VecDeque::new(),
            latest: None,
            refresh: Refresh::Idle,
            refresh_duration: Duration::ZERO,
            revision: 0,
            next_id: 0,
            watch,
        };
        model.refresh(cx);
        model
    }

    /// Returns the repository for functions that only read.
    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    /// Returns the latest state. `None` means that the first reading runs.
    pub fn snapshot(&self) -> Option<&Arc<Snapshot>> {
        self.snapshot.as_ref()
    }

    /// Returns the number of successful readings. The content of a file can change
    /// while the snapshot stays the same, so a view of a file compares this number.
    /// Every reading notifies the observers.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Returns the reason why the latest reading failed.
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// Returns whether the model reads the repository after a change of its files.
    pub fn follows_files(&self) -> bool {
        self.watch.is_some()
    }

    /// Returns the latest operation, also from the previous start of the app.
    pub fn latest(&self) -> Option<Performed> {
        self.latest.clone().or_else(|| {
            let journal = &self.snapshot()?.journal;
            let entry = journal.iter().find(|entry| !entry.is_undone)?;
            Some(Performed {
                title: entry.title.clone(),
                commands: entry.commands.clone(),
            })
        })
    }

    /// Returns the requests that run now.
    pub fn activities(&self) -> &[Activity] {
        &self.activities
    }

    /// Stops a request that runs. A request that ended in the meantime has no effect.
    pub fn cancel(&self, id: u64) {
        if let Some(activity) = self.activities.iter().find(|it| it.id == id) {
            activity.cancel();
        }
    }

    /// Returns whether a request that matches the condition runs or waits.
    pub fn is_performing(&self, condition: impl Fn(&Request) -> bool) -> bool {
        self.activities
            .iter()
            .map(|activity| &activity.request)
            .chain(self.waiting.iter().map(|waiting| &waiting.request))
            .any(condition)
    }

    /// Informs the window that the user followed a link.
    pub fn show(&mut self, destination: Destination, cx: &mut Context<Self>) {
        cx.emit(RepositoryEvent::Show(destination));
    }

    /// Runs a request, or adds it to the waiting requests.
    pub fn perform(&mut self, request: impl Into<Request>, cx: &mut Context<Self>) {
        self.waiting.push_back(Waiting {
            request: request.into(),
            group: None,
        });
        self.start_waiting(cx);
        cx.notify();
    }

    /// Reverses the operation with this number. The window shows the current position.
    pub fn undo(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(head) = self.head() {
            self.perform(Request::Undo { id, head }, cx);
        }
    }

    /// Repeats the operation with this number. The window shows the current position.
    pub fn redo(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(head) = self.head() {
            self.perform(Request::Redo { id, head }, cx);
        }
    }

    /// Returns the position in the window.
    fn head(&self) -> Option<Head> {
        let snapshot = self.snapshot.as_ref();
        snapshot.map(|snapshot| snapshot.status.head.clone())
    }

    /// Runs operations one after another. An operation starts only if the previous
    /// one was successful.
    pub fn perform_all(
        &mut self,
        operations: impl IntoIterator<Item = Operation>,
        cx: &mut Context<Self>,
    ) {
        let group = Some(self.new_id());
        self.waiting
            .extend(operations.into_iter().map(|operation| Waiting {
                request: operation.into(),
                group,
            }));
        self.start_waiting(cx);
        cx.notify();
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Starts the first waiting request of every free lane.
    fn start_waiting(&mut self, cx: &mut Context<Self>) {
        for lane in [Lane::Local, Lane::Transfer] {
            if self.is_busy(lane) {
                continue;
            }
            let position = self
                .waiting
                .iter()
                .position(|waiting| waiting.request.lane() == lane);
            if let Some(waiting) = position.and_then(|position| self.waiting.remove(position)) {
                self.start(waiting, cx);
            }
        }
    }

    fn is_busy(&self, lane: Lane) -> bool {
        self.activities
            .iter()
            .any(|activity| activity.request.lane() == lane)
    }

    fn start(&mut self, Waiting { request, group }: Waiting, cx: &mut Context<Self>) {
        let id = self.new_id();
        let (sender, mut reports) = mpsc::unbounded();
        let control = Control::new(move |progress| {
            // The receiver is only missing after the window closed.
            let _ = sender.unbounded_send(progress);
        });
        self.activities.push(Activity {
            request: request.clone(),
            progress: None,
            id,
            group,
            control: control.clone(),
        });

        cx.spawn(async move |this, cx| {
            while let Ok(progress) = reports.recv().await {
                let update = this.update(cx, |this, cx| this.set_progress(id, progress, cx));
                if update.is_err() {
                    break;
                }
            }
        })
        .detach();

        let work = cx.background_spawn({
            let repository = self.repository.clone();
            async move { request.run(&repository, &control) }
        });
        cx.spawn(async move |this, cx| {
            let report = work.await;
            // The window can be closed.
            let _ = this.update(cx, |this, cx| this.finish(id, report, cx));
        })
        .detach();
    }

    fn set_progress(&mut self, id: u64, progress: Progress, cx: &mut Context<Self>) {
        let activity = self
            .activities
            .iter_mut()
            .find(|activity| activity.id == id);
        if let Some(activity) = activity {
            activity.progress = Some(progress);
            cx.notify();
        }
    }

    fn finish(&mut self, id: u64, report: Report, cx: &mut Context<Self>) {
        let position = self.activities.iter().position(|it| it.id == id);
        let group = position.and_then(|position| self.activities.remove(position).group);
        if report.result.is_err() && group.is_some() {
            self.waiting.retain(|waiting| waiting.group != group);
        }
        if let Ok(outcome) = &report.result {
            self.latest = Some(performed(&report, outcome));
        }
        if let Err(error) = &report.result {
            log::info!("“{}” failed: {error}", report.request.title());
        }
        cx.emit(RepositoryEvent::Performed(Box::new(report)));
        self.refresh(cx);
        self.start_waiting(cx);
        cx.notify();
    }

    /// Reads the repository again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refresh != Refresh::Idle {
            self.refresh = Refresh::Outdated;
            return;
        }
        self.refresh = Refresh::Running;
        let start = Instant::now();
        let repository = self.repository.clone();
        let reading = cx.background_spawn(async move { Snapshot::read(&repository) });
        cx.spawn(async move |this, cx| {
            let result = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_duration = start.elapsed();
                let is_outdated = this.refresh == Refresh::Outdated;
                this.refresh = Refresh::Idle;
                this.install(result, cx);
                if is_outdated {
                    this.refresh(cx);
                }
            });
        })
        .detach();
    }

    fn install(&mut self, result: Result<Snapshot, Error>, cx: &mut Context<Self>) {
        match result {
            Ok(snapshot) => {
                self.error = None;
                self.revision += 1;
                if self.snapshot.as_deref() != Some(&snapshot) {
                    self.snapshot = Some(Arc::new(snapshot));
                    cx.emit(RepositoryEvent::Refreshed);
                }
            }
            Err(error) => {
                log::warn!("the repository is not readable: {error}");
                self.error = Some(error.to_string().into());
            }
        }
        cx.notify();
    }

    /// Replaces the state of the repository without events.
    #[cfg(test)]
    pub fn set_snapshot(&mut self, snapshot: Snapshot) {
        self.snapshot = Some(Arc::new(snapshot));
    }

    /// Reads the repository after its files changed. Returns `None` if macOS cannot
    /// report the changes.
    fn watch(repository: &Repository, cx: &mut Context<Self>) -> Option<Task<()>> {
        let (sender, mut changes) = mpsc::unbounded();
        let root = repository.root().to_owned();
        let git_folder = repository.common_folder().to_owned();
        let folders: &[&Path] = if git_folder.starts_with(&root) {
            &[&root]
        } else {
            &[&root, &git_folder]
        };
        let watcher = FolderWatcher::new(folders, {
            let git_folder = git_folder.clone();
            move |files| {
                if files.iter().any(|file| is_relevant(file, &git_folder)) {
                    let _ = sender.unbounded_send(());
                }
            }
        });
        let watcher = match watcher {
            Ok(watcher) => watcher,
            Err(error) => {
                log::warn!("the app does not follow the changes of files: {error}");
                return None;
            }
        };
        Some(cx.spawn(async move |this, cx| {
            // The changes end when the watcher does.
            let _watcher = watcher;
            while changes.recv().await.is_ok() {
                cx.background_executor().timer(SETTLE_TIME).await;
                while changes.try_recv().is_ok() {}
                let refresh = this.update(cx, |this, cx| {
                    this.refresh(cx);
                    this.refresh_duration
                });
                let Ok(duration) = refresh else { return };
                let pause = SHORTEST_INTERVAL.max(duration * REFRESH_SHARE);
                cx.background_executor().timer(pause).await;
            }
        }))
    }
}

/// Describes a successful request.
fn performed(report: &Report, outcome: &Outcome) -> Performed {
    let title = match (&report.request, outcome) {
        (Request::Undo { .. }, Outcome::Done(title)) => format!("Undone: {title}"),
        (Request::Redo { .. }, Outcome::Done(title)) => format!("Repeated: {title}"),
        (request, _) => request.title(),
    };
    let commands = match (&report.request, &report.entry) {
        // The list of operations has the real commands. They can depend on the
        // repository.
        (Request::Perform(_), Some(entry)) => entry.commands.clone(),
        (Request::Perform(operation), None) => operation.commands(),
        (Request::Undo { .. } | Request::Redo { .. }, _) => Vec::new(),
    };
    Performed { title, commands }
}

/// Returns whether the change of a file can change what the window shows.
fn is_relevant(file: &Path, git_folder: &Path) -> bool {
    let Ok(internal) = file.strip_prefix(git_folder) else {
        return true;
    };
    let is_internal = internal.components().next().is_some_and(|first| {
        INTERNAL_FOLDERS
            .iter()
            .any(|folder| first.as_os_str() == *folder)
    });
    let is_lock = file
        .extension()
        .is_some_and(|extension| extension == "lock");
    !is_internal && !is_lock
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui_kit::{Entity, TestAppContext};
    use nenrin_git::testing::TestRepository;

    use super::*;

    /// Opens a repository with one commit, and records the events.
    fn open(
        test: &TestRepository,
        cx: &mut TestAppContext,
    ) -> (Entity<RepositoryModel>, Rc<RefCell<Vec<String>>>) {
        cx.executor().allow_parking();
        let repository = test.repository().clone();
        let model = cx.new(|cx| RepositoryModel::new(repository, cx));
        let events = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&model, move |_, event, _| {
                let text = match event {
                    RepositoryEvent::Refreshed => "refreshed".to_owned(),
                    RepositoryEvent::Performed(report) => {
                        let result = if report.result.is_ok() { "ok" } else { "error" };
                        format!("{}: {result}", report.request.title())
                    }
                    RepositoryEvent::Show(destination) => format!("{destination:?}"),
                };
                events.borrow_mut().push(text);
            })
            .detach();
        });
        cx.run_until_parked();
        (model, events)
    }

    fn create_branch(name: &str) -> Operation {
        Operation::CreateBranch {
            name: name.to_owned(),
            start: "HEAD".to_owned(),
            switches: false,
        }
    }

    #[gpui_kit::test]
    fn requests_run_one_after_another(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        let (model, events) = open(&test, cx);
        events.borrow_mut().clear();

        model.update(cx, |model, cx| {
            for name in ["first", "second", "first"] {
                model.perform(create_branch(name), cx);
            }
            assert_eq!(model.activities().len(), 1);
            assert!(model.is_performing(|request| *request == create_branch("second").into()));
        });
        cx.run_until_parked();

        let performed: Vec<_> = events
            .borrow()
            .iter()
            .filter(|event| *event != "refreshed")
            .cloned()
            .collect();
        assert_eq!(
            performed,
            [
                "Create the branch first: ok",
                "Create the branch second: ok",
                "Create the branch first: error",
            ]
        );
        model.read_with(cx, |model, _| {
            assert!(model.activities().is_empty());
            let snapshot = model.snapshot().unwrap();
            assert_eq!(snapshot.refs.branches.len(), 3);
            assert_eq!(
                snapshot.undoable().unwrap().title,
                "Create the branch second"
            );
        });
    }

    #[gpui_kit::test]
    fn a_failure_stops_the_steps_after_it(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        let (model, _) = open(&test, cx);
        model.update(cx, |model, cx| {
            model.perform_all(["first", "main", "second"].map(create_branch), cx);
            // Another request does not belong to the steps.
            model.perform(create_branch("third"), cx);
        });
        cx.run_until_parked();
        let branches = test.git(&["branch", "--format=%(refname:short)"]);
        let branches: Vec<_> = branches.lines().collect();
        assert_eq!(branches, ["first", "main", "third"]);
    }

    #[gpui_kit::test]
    fn a_late_stop_does_not_affect_the_next_request(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        let (model, _) = open(&test, cx);
        let start = |name: &str, cx: &mut TestAppContext| {
            model.update(cx, |model, cx| {
                model.perform(create_branch(name), cx);
                model.activities()[0].id()
            })
        };
        let first = start("first", cx);
        cx.run_until_parked();
        let second = start("second", cx);
        model.read_with(cx, |model, _| {
            model.cancel(first);
            assert!(!model.activities()[0].is_canceled());
            model.cancel(second);
            assert!(model.activities()[0].is_canceled());
        });
    }

    #[gpui_kit::test]
    fn undo_and_redo_are_requests(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        let (model, _) = open(&test, cx);
        let branches = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            model.read_with(cx, |model, _| model.snapshot().unwrap().refs.branches.len())
        };
        let perform = |request: Request, cx: &mut TestAppContext| {
            model.update(cx, |model, cx| model.perform(request, cx));
            branches(cx)
        };
        assert_eq!(perform(create_branch("first").into(), cx), 2);
        let (id, head) = model.read_with(cx, |model, _| {
            let snapshot = model.snapshot().unwrap();
            (snapshot.undoable().unwrap().id, model.head().unwrap())
        });
        let undo = Request::Undo {
            id,
            head: head.clone(),
        };
        assert_eq!(perform(undo, cx), 1);
        assert_eq!(perform(Request::Redo { id, head }, cx), 2);
    }

    #[gpui_kit::test]
    fn an_unchanged_repository_causes_no_event(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        let (model, events) = open(&test, cx);
        assert_eq!(*events.borrow(), ["refreshed"]);
        model.update(cx, |model, cx| {
            model.refresh(cx);
            model.refresh(cx);
        });
        cx.run_until_parked();
        assert_eq!(*events.borrow(), ["refreshed"]);
        test.write("a.txt", "two\n");
        model.update(cx, |model, cx| model.refresh(cx));
        cx.run_until_parked();
        assert_eq!(*events.borrow(), ["refreshed", "refreshed"]);
    }

    #[test]
    fn internal_files_are_not_relevant() {
        let git_folder = Path::new("/work/app/.git");
        let is_relevant = |file: &str| is_relevant(Path::new(file), git_folder);
        assert!(is_relevant("/work/app/src/main.rs"));
        assert!(is_relevant("/work/app/Cargo.lock"));
        assert!(is_relevant("/work/app/.git/HEAD"));
        assert!(is_relevant("/work/app/.git/refs/heads/main"));
        assert!(is_relevant("/work/app/.git/worktrees/other/HEAD"));
        assert!(!is_relevant("/work/app/.git/index.lock"));
        assert!(!is_relevant("/work/app/.git/objects/ab/cdef"));
        assert!(!is_relevant("/work/app/.git/nenrin/journal.json"));
    }
}
