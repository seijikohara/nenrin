use std::{cell::RefCell, path::Path, rc::Rc, time::Duration};

use gpui_kit::{
    Modifiers, MouseButton, ScrollDelta, TestAppContext, WindowHandle,
    base::Root,
    component::scroll::ScrollbarHandle as _,
    point, px,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use nenrin_git::{Control, MergeMode, Oid, Operation, Outcome, testing::TestRepository};

use super::{search::Target, *};
use crate::{
    actions,
    model::{Page, RepositoryEvent},
    settings::{Settings, Values},
    theme,
    ui::pages::harness::click,
};

/// The page in a window, and the pages that it asked for.
struct Fixture {
    page: Entity<HistoryPage>,
    model: Entity<RepositoryModel>,
    window: WindowHandle<Root>,
    requests: Rc<RefCell<Vec<Destination>>>,
}

impl Fixture {
    fn new(test: &TestRepository, cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            Settings::temporary(Values::default(), cx);
            actions::init(cx);
        });
        let repository = test.repository().clone();
        let model = cx.new(|cx| RepositoryModel::new(repository, cx));
        let requests = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let requests = requests.clone();
            cx.subscribe(&model, move |_, event, _| {
                if let RepositoryEvent::Show(destination) = event {
                    requests.borrow_mut().push(destination.clone());
                }
            })
            .detach();
        });
        cx.run_until_parked();
        let mut page = None;
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|cx| HistoryPage::new(model.clone(), window, cx));
            page = Some(view.clone());
            Root::new(view, window, cx)
        });
        let fixture = Self {
            page: page.unwrap(),
            model,
            window,
            requests,
        };
        fixture.show(Destination::Page(Page::History), cx);
        fixture
    }

    fn update<R>(
        &self,
        cx: &mut TestAppContext,
        act: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> R {
        let result = cx
            .update_window(self.window.into(), |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        cx.update_window(self.window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
        result
    }

    fn show(&self, destination: Destination, cx: &mut TestAppContext) {
        self.update(cx, |window, cx| {
            self.page.update(cx, |page, cx| {
                page.show(&destination, window, cx);
                page.focus_handle(cx).focus(window, cx);
            });
        });
    }

    fn press(&self, keys: &str, cx: &mut TestAppContext) {
        for key in keys.split_whitespace() {
            self.update(cx, |window, cx| window.press(key, cx));
        }
    }

    /// Clicks on the element with this name for VoiceOver.
    fn click_label(&self, label: &str, cx: &mut TestAppContext) {
        self.update(cx, |window, cx| {
            let id = window.find_by_label(label).path().last().cloned();
            window.within("popup-menu").click(id.unwrap(), cx);
        });
    }

    /// Selects a command in the menu of a commit.
    fn choose(&self, index: usize, command: &str, cx: &mut TestAppContext) {
        self.update(cx, |window, cx| window.right_click(("commit", index), cx));
        self.click_label(command, cx);
    }

    fn refresh(&self, cx: &mut TestAppContext) {
        self.update(cx, |_, cx| self.model.update(cx, RepositoryModel::refresh));
    }

    fn subject(&self, cx: &mut TestAppContext) -> Subject {
        cx.read(|cx| self.page.read(cx).list.read(cx).subject())
    }

    fn details<R>(&self, cx: &mut TestAppContext, read: impl FnOnce(&Details, &App) -> R) -> R {
        cx.read(|cx| read(self.page.read(cx).details.read(cx), cx))
    }
}

/// Creates three commits, and returns them with the newest one first.
fn three_commits(test: &TestRepository) -> [Oid; 3] {
    let first = test.commit_file("a.txt", "one\n", "Add a file");
    let second = test.commit_file("a.txt", "one\ntwo\n", "Extend the file");
    let third = test.commit_file("folder/b.txt", "three\n", "Add another file");
    [third, second, first]
}

#[gpui_kit::test]
fn the_keys_select_commits(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let [third, second, first] = three_commits(&test);
    let fixture = Fixture::new(&test, cx);
    assert_eq!(fixture.subject(cx), Subject::Commit(third));
    fixture.press("down", cx);
    assert_eq!(fixture.subject(cx), Subject::Commit(second));
    fixture.press("shift-down", cx);
    let range = Subject::Range {
        from: first,
        to: second,
    };
    assert_eq!(fixture.subject(cx), range);
    fixture.press("cmd-a", cx);
    assert_eq!(fixture.subject(cx), Subject::Many(3));
    fixture.press("end", cx);
    assert_eq!(fixture.subject(cx), Subject::Commit(first));
    fixture.press("cmd-c", cx);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied, Some(first.to_string()));
}

#[gpui_kit::test]
fn the_details_follow_the_selection(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let [_, second, first] = three_commits(&test);
    let fixture = Fixture::new(&test, cx);
    let path = |cx: &mut TestAppContext| {
        fixture.details(cx, |details, cx| {
            let file = details.diff.read(cx).file();
            file.map(|file| file.path.display().to_string())
        })
    };
    assert_eq!(path(cx).as_deref(), Some("folder/b.txt"));
    fixture.update(cx, |window, cx| window.click(("commit", 1_usize), cx));
    assert_eq!(fixture.subject(cx), Subject::Commit(second));
    assert_eq!(path(cx).as_deref(), Some("a.txt"));
    fixture.update(cx, |window, cx| {
        window.click_with_modifiers(("commit", 0_usize), Modifiers::command(), cx);
    });
    assert_eq!(path(cx).as_deref(), Some("folder/b.txt"));

    // A click on the parent asks for its details.
    fixture.update(cx, |window, cx| window.click(("commit", 1_usize), cx));
    fixture.update(cx, |window, cx| window.click(("parent", 0_usize), cx));
    assert_eq!(*fixture.requests.borrow(), [Destination::Commit(first)]);
    fixture.show(Destination::Commit(first), cx);
    assert_eq!(fixture.subject(cx), Subject::Commit(first));
    assert_eq!(path(cx).as_deref(), Some("a.txt"));
}

#[gpui_kit::test]
fn the_difference_can_take_the_page(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    test.write("a.txt", "one\n");
    test.write("b.txt", "two\n");
    test.commit("Add two files");
    let fixture = Fixture::new(&test, cx);
    let state = |cx: &mut TestAppContext| {
        fixture.details(cx, |details, _| (details.is_expanded(), details.selected))
    };
    // The first Return moves to the files, and the second one expands them.
    fixture.press("enter", cx);
    assert_eq!(state(cx), (false, Some(0)));
    fixture.press("down enter", cx);
    assert_eq!(state(cx), (true, Some(1)));
    fixture.update(cx, |window, cx| window.click("previous-file", cx));
    assert_eq!(state(cx), (true, Some(0)));
    fixture.press("escape", cx);
    assert_eq!(state(cx), (false, Some(0)));
}

#[gpui_kit::test]
fn the_selection_survives_a_refresh(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let [third, second, _] = three_commits(&test);
    let fixture = Fixture::new(&test, cx);
    fixture.press("down", cx);
    let fourth = test.commit_file("c.txt", "four\n", "Add a third file");
    fixture.refresh(cx);
    assert_eq!(fixture.subject(cx), Subject::Commit(second));
    fixture.press("up up", cx);
    assert_eq!(fixture.subject(cx), Subject::Commit(fourth));

    // The commit disappears, and no other commit replaces it.
    test.git(&["reset", "--quiet", "--hard", "HEAD~1"]);
    fixture.refresh(cx);
    assert_eq!(fixture.subject(cx), Subject::Nothing);
    // The arrow keys continue at the same place.
    fixture.press("down", cx);
    assert_eq!(fixture.subject(cx), Subject::Commit(third));
}

#[gpui_kit::test]
fn a_commit_stays_selected_until_it_arrives(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let fixture = Fixture::new(&test, cx);
    let [_, second, _] = three_commits(&test);
    // The list is still empty.
    fixture.show(Destination::Commit(second), cx);
    fixture.refresh(cx);
    assert_eq!(fixture.subject(cx), Subject::Commit(second));
}

#[gpui_kit::test]
fn a_click_reaches_the_commit_that_the_user_sees(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let [_, second, first] = three_commits(&test);
    let fixture = Fixture::new(&test, cx);
    let list = cx.read(|cx| fixture.page.read(cx).list.clone());
    let commits = [
        (MouseButton::Left, 1_usize, second),
        (MouseButton::Right, 1, first),
    ];
    for (button, index, id) in commits {
        fixture.update(cx, |window, cx| {
            let position = window.find(("commit", index)).bounds().center();
            // The first row disappears, but the window still shows it.
            list.update(cx, |list, _| {
                list.rows.ids.remove(0);
                list.rows.commits.remove(0);
                list.rows.graph.remove(0);
            });
            click(position, button, window, cx);
        });
        assert_eq!(fixture.subject(cx), Subject::Commit(id));
    }
}

#[gpui_kit::test]
fn the_first_row_opens_the_changes(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    three_commits(&test);
    let fixture = Fixture::new(&test, cx);
    fixture.update(cx, |window, _| {
        assert!(window.try_find("changes").is_none())
    });
    test.write("a.txt", "changed\n");
    fixture.refresh(cx);
    fixture.update(cx, |window, cx| window.click("changes", cx));
    let expected = [Destination::Page(Page::Changes)];
    assert_eq!(*fixture.requests.borrow(), expected);
}

#[gpui_kit::test]
fn a_repository_without_commits_has_an_explanation(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let fixture = Fixture::new(&test, cx);
    assert_eq!(fixture.subject(cx), Subject::Nothing);
    fixture.press("down enter", cx);
    fixture.update(cx, |window, cx| window.click("show-changes", cx));
    let expected = [Destination::Page(Page::Changes)];
    assert_eq!(*fixture.requests.borrow(), expected);
    // The first commit appears without a further action.
    let id = test.commit_file("a.txt", "one\n", "Add a file");
    fixture.refresh(cx);
    assert_eq!(fixture.subject(cx), Subject::Commit(id));
}

/// Types a text into the search field, and waits for the result.
fn search(fixture: &Fixture, text: &str, cx: &mut TestAppContext) {
    fixture.update(cx, |window, cx| {
        fixture.page.update(cx, |page, cx| page.find(window, cx));
    });
    fixture.update(cx, |window, cx| window.input(text, cx));
    cx.executor().advance_clock(Duration::from_secs(1));
    fixture.update(cx, |_, _| {});
}

fn ids(fixture: &Fixture, cx: &mut TestAppContext) -> Vec<Oid> {
    cx.read(|cx| fixture.page.read(cx).list.read(cx).rows.ids.clone())
}

#[gpui_kit::test]
fn the_search_compares_the_selected_part(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let [third, second, first] = three_commits(&test);
    let fixture = Fixture::new(&test, cx);
    search(&fixture, "extend", cx);
    assert_eq!(ids(&fixture, cx), [second]);
    assert_eq!(fixture.subject(cx), Subject::Commit(second));
    let target = |target: Target, cx: &mut TestAppContext| {
        fixture.update(cx, |window, cx| {
            let search = fixture.page.read(cx).search.clone();
            search.update(cx, |search, cx| search.set_target(target, window, cx));
        });
    };
    search(&fixture, "two", cx);
    assert!(ids(&fixture, cx).is_empty());
    target(Target::Content, cx);
    assert_eq!(ids(&fixture, cx), [second]);
    target(Target::Path, cx);
    search(&fixture, "a.txt", cx);
    assert_eq!(ids(&fixture, cx), [second, first]);

    // The first Escape removes the text, and the second one leaves the field.
    fixture.press("escape", cx);
    fixture.update(cx, |_, _| {});
    assert_eq!(ids(&fixture, cx), [third, second, first]);
    fixture.press("escape end", cx);
    assert_eq!(fixture.subject(cx), Subject::Commit(first));
}

#[gpui_kit::test]
fn a_name_and_a_file_limit_the_list(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let [third, second, first] = three_commits(&test);
    test.git(&["branch", "old", "HEAD~2"]);
    test.git(&["mv", "a.txt", "renamed.txt"]);
    let moved = test.commit("Rename the file");
    let fixture = Fixture::new(&test, cx);
    // Git prefers a tag to a branch with the same name.
    test.git(&["tag", "old", "HEAD"]);
    fixture.show(Destination::Name("refs/heads/old".to_owned()), cx);
    assert_eq!(ids(&fixture, cx), [first]);
    fixture.update(cx, |window, _| {
        assert!(window.try_find_by_label("Commits of: old").is_some());
    });
    fixture.show(Destination::FileHistory("renamed.txt".into()), cx);
    assert_eq!(ids(&fixture, cx), [moved, second, first]);
    // The details select the file also under its previous name.
    fixture.press("down", cx);
    let path = |details: &Details, cx: &App| details.diff.read(cx).file().unwrap().path.clone();
    assert_eq!(fixture.details(cx, path), Path::new("a.txt"));

    // A commit outside the list brings back the complete history.
    fixture.show(Destination::Commit(third), cx);
    assert_eq!(ids(&fixture, cx), [moved, third, second, first]);
    assert_eq!(fixture.subject(cx), Subject::Commit(third));
    fixture.show(Destination::FileHistory("renamed.txt".into()), cx);
    fixture.update(cx, |window, cx| window.click("show-all", cx));
    assert_eq!(ids(&fixture, cx).len(), 4);
}

#[gpui_kit::test]
fn the_menu_works_with_one_commit(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    test.write("a.txt", "one\n");
    let first = test.commit("Add a file\n\nThe file has a line.");
    let second = test.commit_file("a.txt", "two\n", "Change the line");
    let fixture = Fixture::new(&test, cx);
    let copied = |cx: &TestAppContext| cx.read_from_clipboard().and_then(|item| item.text());
    fixture.choose(1, "Copy ID", cx);
    assert_eq!(copied(cx), Some(first.to_string()));
    fixture.choose(1, "Copy message", cx);
    let message = "Add a file\n\nThe file has a line.";
    assert_eq!(copied(cx).as_deref(), Some(message));

    fixture.choose(0, "Revert", cx);
    assert_eq!(test.read("a.txt").as_deref(), Some("one\n"));
    assert_eq!(ids(&fixture, cx).len(), 3);
    fixture.choose(1, "Switch to this commit", cx);
    assert_eq!(test.tip("HEAD"), second);
    assert_eq!(test.git(&["branch", "--show-current"]).trim(), "");
}

#[gpui_kit::test]
fn the_menu_applies_several_commits_in_their_order(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    test.commit_file("a.txt", "", "Add a file");
    test.git(&["switch", "--quiet", "--create", "other"]);
    test.commit_file("a.txt", "one\n", "Add one");
    test.commit_file("a.txt", "one\ntwo\n", "Add two");
    test.git(&["switch", "--quiet", "main"]);
    let fixture = Fixture::new(&test, cx);
    fixture.press("shift-down", cx);
    fixture.choose(0, "Cherry-pick 2 commits", cx);
    assert_eq!(test.read("a.txt").as_deref(), Some("one\ntwo\n"));
    fixture.press("home shift-down", cx);
    fixture.choose(1, "Revert 2 commits", cx);
    assert_eq!(test.read("a.txt").as_deref(), Some(""));
}

#[gpui_kit::test]
fn a_reset_asks_what_happens_with_the_changes(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let [third, _, first] = three_commits(&test);
    let fixture = Fixture::new(&test, cx);
    fixture.choose(2, "Reset main to here…", cx);
    fixture.update(cx, |window, cx| window.click("cancel", cx));
    assert_eq!(test.tip("main"), third);
    fixture.choose(2, "Reset main to here…", cx);
    fixture.press("enter", cx);
    assert_eq!(test.tip("main"), first);
    assert_eq!(test.read("a.txt").as_deref(), Some("one\ntwo\n"));
    assert_eq!(ids(&fixture, cx), [first]);

    fixture.choose(0, "Reset main to here…", cx);
    fixture.update(cx, |window, cx| window.click("Hard", cx));
    fixture.press("enter", cx);
    assert_eq!(test.read("a.txt").as_deref(), Some("one\n"));
}

#[gpui_kit::test]
fn a_reset_during_a_merge_needs_its_button(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let [third, ..] = three_commits(&test);
    test.git(&["switch", "--quiet", "--create", "topic", "main~2"]);
    test.commit_file("a.txt", "topic\n", "Topic");
    test.git(&["switch", "--quiet", "main"]);
    let merge = Operation::Merge {
        source: "topic".to_owned(),
        mode: MergeMode::Automatic,
        head: test.repository().head().unwrap(),
    };
    let merge = test.repository().perform(&merge, &Control::default());
    assert!(matches!(merge.result, Ok(Outcome::Interrupted(_))));
    test.write("a.txt", "resolved\n");
    let fixture = Fixture::new(&test, cx);
    assert_eq!(ids(&fixture, cx)[1], third);
    fixture.choose(1, "Reset main to here…", cx);
    fixture.update(cx, |window, cx| window.click("Hard", cx));
    fixture.press("enter", cx);
    assert_eq!(test.read("a.txt").as_deref(), Some("resolved\n"));
    fixture.update(cx, |window, cx| window.click("perform", cx));
    assert_eq!(test.tip("main"), third);
    assert_eq!(test.read("a.txt").as_deref(), Some("one\ntwo\n"));
}

#[gpui_kit::test]
fn a_reset_does_not_remove_an_unknown_commit(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    three_commits(&test);
    let fixture = Fixture::new(&test, cx);
    fixture.choose(2, "Reset main to here…", cx);
    let unknown = test.commit_file("new.txt", "new\n", "Unknown");
    fixture.update(cx, |window, cx| window.click("Hard", cx));
    fixture.press("enter", cx);
    assert_eq!(test.tip("main"), unknown);
    assert_eq!(test.read("new.txt").as_deref(), Some("new\n"));
}

#[gpui_kit::test]
fn the_commands_for_commits_change_only_the_branch_in_the_window(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let [third, ..] = three_commits(&test);
    test.git(&["branch", "other"]);
    test.git(&["switch", "--quiet", "--create", "topic"]);
    test.commit_file("topic.txt", "topic\n", "Topic");
    test.git(&["switch", "--quiet", "main"]);
    let fixture = Fixture::new(&test, cx);
    for (index, command) in [(0, "Cherry-pick"), (1, "Revert")] {
        test.git(&["switch", "--quiet", "other"]);
        fixture.choose(index, command, cx);
        for branch in ["main", "other"] {
            assert_eq!(test.tip(branch), third, "{command} {branch}");
        }
        test.git(&["switch", "--quiet", "main"]);
        fixture.refresh(cx);
    }
}

#[gpui_kit::test]
fn the_blame_goes_back_through_the_versions(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let first = test.commit_file("old.txt", "one\ntwo\nthree\nfour\n", "Add a file");
    test.git(&["mv", "old.txt", "new.txt"]);
    test.write("new.txt", "one\nchanged\nthree\nfour\n");
    let second = test.commit("Rename the file");
    test.write("new.txt", "one\nchanged\nthree\nfour\nfive\n");
    let fixture = Fixture::new(&test, cx);
    fixture.show(Destination::Blame("new.txt".into(), None), cx);
    let blame = |cx: &TestAppContext| {
        cx.read(|cx| {
            let blame = &fixture.page.read(cx).blame;
            let view = blame.as_ref().map(|blame| blame.view.read(cx));
            view.map(|view| (view.target().path.display().to_string(), view.commit()))
        })
    };
    let file = |name: &str, commit: Option<Oid>| Some((name.to_owned(), commit));
    assert_eq!(blame(cx), file("new.txt", None));

    // A click on a line shows its commit, and a second click hides it.
    fixture.update(cx, |window, cx| window.click(("blamed-line", 1_usize), cx));
    assert_eq!(blame(cx), file("new.txt", Some(second)));
    let subject = |details: &Details, _: &App| details.subject;
    assert_eq!(fixture.details(cx, subject), Subject::Commit(second));
    fixture.update(cx, |window, _| {
        assert!(window.try_find("copy-id").is_some())
    });
    fixture.update(cx, |window, cx| window.click(("blamed-line", 1_usize), cx));
    assert_eq!(blame(cx), file("new.txt", None));

    fixture.press("down down", cx);
    fixture.update(cx, |window, cx| window.click("before", cx));
    assert_eq!(blame(cx), file("old.txt", None));
    fixture.press("down", cx);
    assert_eq!(blame(cx), file("old.txt", Some(first)));
    // The first version has no previous one.
    fixture.update(cx, |window, cx| window.click("before", cx));
    assert_eq!(blame(cx), file("old.txt", Some(first)));

    // Escape hides the details, returns to the version, and closes the page.
    fixture.press("escape", cx);
    assert_eq!(blame(cx), file("old.txt", None));
    fixture.press("escape", cx);
    assert_eq!(blame(cx), file("new.txt", None));
    fixture.press("escape", cx);
    assert_eq!(blame(cx), None);
    assert_eq!(fixture.subject(cx), Subject::Commit(second));
    assert_eq!(fixture.details(cx, subject), Subject::Commit(second));
    fixture.press("down", cx);
    assert_eq!(fixture.subject(cx), Subject::Commit(first));
}

/// Returns the first lines of the messages, the newest first.
fn log(test: &TestRepository) -> Vec<String> {
    let log = test.git(&["log", "--format=%s"]);
    log.lines().map(str::to_owned).collect()
}

/// Creates a commit for each name. Every commit adds a file, so a rebase in any
/// order has no conflicts.
fn independent_commits(test: &TestRepository, names: &[&str]) {
    for name in names {
        test.commit_file(name, name, name);
    }
}

#[gpui_kit::test]
fn a_rebase_changes_the_commits_after_another_one(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    independent_commits(&test, &["base", "a", "b", "c", "d"]);
    let fixture = Fixture::new(&test, cx);
    let edit = "Edit the commits after this one…";
    fixture.choose(4, edit, cx);
    // Without a change, the Return key does nothing.
    fixture.press("enter", cx);
    assert_eq!(log(&test), ["d", "c", "b", "a", "base"]);
    // The last commit moves to the start, and a loses its commit.
    fixture.press("alt-up alt-up alt-up down d end f", cx);
    fixture.press("enter", cx);
    assert_eq!(log(&test), ["b", "d", "base"]);
    let files = test.git(&["show", "--format=", "--name-only", "HEAD"]);
    assert_eq!(files.lines().collect::<Vec<_>>(), ["b", "c"]);

    // The first commit has no commit above it.
    fixture.choose(2, edit, cx);
    fixture.press("home s enter", cx);
    assert_eq!(log(&test), ["b", "d", "base"]);
    fixture.press("p end r", cx);
    fixture.update(cx, |window, cx| {
        window.within("dialog").click("input-state", cx);
    });
    fixture.press("cmd-a", cx);
    fixture.update(cx, |window, cx| window.input("Better", cx));
    fixture.update(cx, |window, cx| window.click("perform", cx));
    assert_eq!(log(&test), ["Better", "d", "base"]);
}

#[gpui_kit::test]
fn a_graph_with_many_branches_moves_sideways(cx: &mut TestAppContext) {
    const BRANCHES: usize = 60;
    let test = TestRepository::new();
    let start = test.commit("Start").to_string();
    for number in 0..BRANCHES {
        test.git(&["switch", "--quiet", "--create", &number.to_string(), &start]);
        test.commit(&format!("Commit {number}"));
    }
    let fixture = Fixture::new(&test, cx);
    // Returns the lanes at the left of the graph, and the scroll position of the list.
    let position = |cx: &TestAppContext| {
        cx.read(|cx| {
            let list = fixture.page.read(cx).list.read(cx);
            (list.graph_scroll.offset().x, list.first_row())
        })
    };
    assert_eq!(position(cx), (px(0.), 0));
    let swipe = |x: f32, y: f32, cx: &mut TestAppContext| {
        fixture.update(cx, |window, cx| {
            let delta = ScrollDelta::Pixels(point(px(x), px(y)));
            window.scroll(("commit", 3_usize), delta, cx);
        });
    };
    swipe(-50., 2., cx);
    assert_eq!(position(cx), (px(-50.), 0));
    swipe(500., 0., cx);
    assert_eq!(position(cx), (px(0.), 0));
    // The list still handles a vertical gesture.
    swipe(2., -90., cx);
    assert_eq!(position(cx), (px(0.), 3));
    swipe(0., 90., cx);

    // The circle of the selected commit stays visible: the last branch, and the start.
    fixture.press("end", cx);
    assert_eq!(position(cx).0, px(0.));
    fixture.press("up", cx);
    let (offset, row) = position(cx);
    assert!(offset < px(-100.) && row > 0, "{offset:?}, {row}");
    fixture.press("home", cx);
    assert_eq!(position(cx), (px(0.), 0));
}

#[gpui_kit::test]
fn a_rebase_can_include_the_first_commit(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    independent_commits(&test, &["base", "a", "b"]);
    let fixture = Fixture::new(&test, cx);
    fixture.choose(2, "Edit all commits of main…", cx);
    fixture.press("home alt-down end f enter", cx);
    assert_eq!(log(&test), ["base", "a"]);
}

#[gpui_kit::test]
fn a_dragged_commit_moves(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    independent_commits(&test, &["base", "a", "b", "c"]);
    let fixture = Fixture::new(&test, cx);
    fixture.choose(3, "Edit the commits after this one…", cx);
    fixture.update(cx, |window, cx| {
        window.drag_to(("step", 0_usize), ("step", 2_usize), cx);
    });
    fixture.press("enter", cx);
    assert_eq!(log(&test), ["a", "c", "b", "base"]);
}

#[gpui_kit::test]
fn a_rebase_needs_a_commit_of_the_branch(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    independent_commits(&test, &["base"]);
    test.git(&["switch", "--quiet", "--create", "other"]);
    independent_commits(&test, &["a"]);
    test.git(&["switch", "--quiet", "main"]);
    let fixture = Fixture::new(&test, cx);
    fixture.choose(0, "Edit the commits after this one…", cx);
    fixture.update(cx, |window, _| {
        assert!(window.try_find("perform").is_none())
    });
}
