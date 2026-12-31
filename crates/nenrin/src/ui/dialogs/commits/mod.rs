//! The commands for commits.

pub mod rebase;
mod reset;

use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Entity, Window,
    component::menu::{PopupMenu, PopupMenuItem},
};
use nenrin_git::{Commit, InProgress, Oid, Operation};

use super::{branches, tags, worktrees};
use crate::{
    assets::IconName,
    format,
    model::{RepositoryModel, Snapshot},
    ui::{elements::copy, notices},
};

/// Adds the commands for the selected commits. The newest commit is the first.
pub fn commit_menu(
    menu: PopupMenu,
    model: &Entity<RepositoryModel>,
    snapshot: &Arc<Snapshot>,
    commits: &[Commit],
) -> PopupMenu {
    match commits {
        [] => menu,
        [commit] => one_commit(menu, model, snapshot, commit),
        _ => {
            let ids: Vec<String> = commits.iter().map(|commit| commit.id.to_string()).collect();
            let count = format::count(commits.len(), "commit");
            let copy = PopupMenuItem::new("Copy IDs")
                .icon(IconName::Copy)
                .on_click(move |_, window, cx| copy(ids.join("\n"), "the IDs", window, cx));
            let menu = menu.item(copy).separator();
            apply_items(menu, model, snapshot, commits, &format!(" {count}"))
        }
    }
}

fn one_commit(
    menu: PopupMenu,
    model: &Entity<RepositoryModel>,
    snapshot: &Arc<Snapshot>,
    commit: &Commit,
) -> PopupMenu {
    let id = commit.id;
    let head = &snapshot.status.head;
    let menu = menu
        .item(
            PopupMenuItem::new("Copy ID")
                .icon(IconName::Copy)
                .on_click(move |_, window, cx| copy(id.to_string(), "the ID", window, cx)),
        )
        .item(item("Copy message", model, move |model, window, cx| {
            copy_message(model, id, window, cx);
        }));
    let menu = match snapshot.web_pages() {
        Some(pages) => menu.item(
            PopupMenuItem::new(format!("Open on {}", pages.service()))
                .icon(IconName::ExternalLink)
                .on_click(move |_, _, cx| cx.open_url(&pages.commit(id))),
        ),
        None => menu,
    };
    let is_detached_here = head.branch().is_none() && head.commit() == Some(id);
    let menu = menu
        .separator()
        .item(
            item("New branch here…", model, move |model, window, cx| {
                branches::create(model, &id.short(), window, cx);
            })
            .icon(IconName::GitBranchPlus),
        )
        .item(
            item("New tag here…", model, move |model, window, cx| {
                tags::create(model, &id.short(), window, cx);
            })
            .icon(IconName::Tag),
        )
        .item(
            item("New worktree here…", model, move |model, window, cx| {
                worktrees::add(model, Some(&id.short()), window, cx);
            })
            .icon(IconName::FolderPlus),
        )
        .separator()
        .item(
            item("Switch to this commit", model, move |model, _, cx| {
                let target = id.to_string();
                perform(model, Operation::SwitchCommit { target }, cx);
            })
            .disabled(is_detached_here),
        );
    let menu = apply_items(menu, model, snapshot, std::slice::from_ref(commit), "");
    let name = head.branch().unwrap_or("HEAD");
    let (commit, reset_head) = (commit.clone(), head.clone());
    let status = &snapshot.status;
    let waiting = status
        .in_progress
        .as_ref()
        .filter(|_| status.step.is_some());
    let waiting = waiting.map(InProgress::name);
    let can_edit_all = status.in_progress.is_none() && head.commit().is_some();
    let can_rebase = can_edit_all && head.commit() != Some(id);
    let edit_all = format!("Edit all commits of {name}…");
    let is_first = commit.parents.is_empty();
    let menu = menu
        .separator()
        .item(item(
            &format!("Reset {name} to here…"),
            model,
            move |model, window, cx| {
                reset::open(model, reset_head.clone(), waiting, &commit, window, cx);
            },
        ))
        .item(
            item(
                "Edit the commits after this one…",
                model,
                move |model, window, cx| rebase::open(model, Some(id), window, cx),
            )
            .disabled(!can_rebase),
        );
    // No commit comes before the first one, so the other command cannot include it.
    if !is_first {
        return menu;
    }
    menu.item(
        item(&edit_all, model, |model, window, cx| {
            rebase::open(model, None, window, cx);
        })
        .disabled(!can_edit_all),
    )
}

/// Adds the commands that create new commits from the selected commits.
fn apply_items(
    menu: PopupMenu,
    model: &Entity<RepositoryModel>,
    snapshot: &Snapshot,
    commits: &[Commit],
    suffix: &str,
) -> PopupMenu {
    // Git needs to know which side of a merge counts, so a merge is no source.
    let is_possible = snapshot.status.in_progress.is_none()
        && commits.iter().all(|commit| commit.parents.len() < 2);
    let newest_first: Vec<Oid> = commits.iter().map(|commit| commit.id).collect();
    let oldest_first: Vec<Oid> = newest_first.iter().rev().copied().collect();
    let (pick_head, revert_head) = (snapshot.status.head.clone(), snapshot.status.head.clone());
    menu.item(
        item(
            &format!("Cherry-pick{suffix}"),
            model,
            move |model, _, cx| {
                let (ids, head) = (oldest_first.clone(), pick_head.clone());
                perform(model, Operation::CherryPick { ids, head }, cx);
            },
        )
        .disabled(!is_possible),
    )
    .item(
        item(&format!("Revert{suffix}"), model, move |model, _, cx| {
            let (ids, head) = (newest_first.clone(), revert_head.clone());
            perform(model, Operation::Revert { ids, head }, cx);
        })
        .disabled(!is_possible),
    )
}

/// Returns a row of the menu that works with the repository.
fn item(
    label: &str,
    model: &Entity<RepositoryModel>,
    act: impl Fn(&Entity<RepositoryModel>, &mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    let model = model.clone();
    PopupMenuItem::new(label.to_owned()).on_click(move |_, window, cx| act(&model, window, cx))
}

fn perform(model: &Entity<RepositoryModel>, operation: Operation, cx: &mut App) {
    model.update(cx, |model, cx| model.perform(operation, cx));
}

/// Copies the complete message. The list knows only its first line.
fn copy_message(model: &Entity<RepositoryModel>, id: Oid, window: &mut Window, cx: &mut App) {
    let repository = model.read(cx).repository().clone();
    let work = cx.background_spawn(async move { repository.details(id) });
    window
        .spawn(cx, async move |cx| {
            let result = work.await;
            // The window can be closed.
            let _ = cx.update(|window, cx| match result {
                Ok(details) => {
                    let message = [details.commit.subject, details.body].join("\n\n");
                    copy(message.trim_end(), "the message", window, cx);
                }
                Err(error) => {
                    notices::show_error("Git cannot read the message", &error, window, cx);
                }
            });
        })
        .detach();
}
