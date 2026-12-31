//! The names of branches and tags beside the commits.

use std::collections::HashMap;

use gpui_kit::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _,
    component::{ActiveTheme as _, Icon, Sizable as _, h_flex, tooltip::Tooltip},
    div,
    prelude::FluentBuilder as _,
    relative, rems,
};
use nenrin_git::{Head, Oid};

use crate::{assets::IconName, model::Snapshot, theme::CAPTION, ui::elements::badge};

/// The largest part of a row that the names can take.
const MAX_SHARE: f32 = 0.4;

/// A name that points to a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub kind: LabelKind,
    pub name: SharedString,
}

/// The order of the variants is the order of the labels of a commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LabelKind {
    /// The branch or the commit that is checked out.
    Current,
    Branch,
    Tag,
    RemoteBranch,
}

impl LabelKind {
    const fn icon(self) -> IconName {
        match self {
            Self::Current => IconName::Check,
            Self::Branch => IconName::GitBranch,
            Self::Tag => IconName::Tag,
            Self::RemoteBranch => IconName::Cloud,
        }
    }
}

/// Collects the names of all commits.
pub fn labels(snapshot: &Snapshot) -> HashMap<Oid, Vec<Label>> {
    let mut labels: HashMap<Oid, Vec<Label>> = HashMap::new();
    let mut add = |id: Oid, kind: LabelKind, name: String| {
        let name = name.into();
        labels.entry(id).or_default().push(Label { kind, name });
    };
    let head = &snapshot.status.head;
    if let Head::Detached(id) = head {
        add(*id, LabelKind::Current, "HEAD".to_owned());
    }
    for branch in &snapshot.refs.branches {
        let kind = if head.branch() == Some(&branch.name) {
            LabelKind::Current
        } else {
            LabelKind::Branch
        };
        add(branch.tip, kind, branch.name.clone());
    }
    for tag in &snapshot.refs.tags {
        add(tag.target, LabelKind::Tag, tag.name.clone());
    }
    for branch in &snapshot.refs.remote_branches {
        let name = format!("{}/{}", branch.remote, branch.name);
        add(branch.tip, LabelKind::RemoteBranch, name);
    }
    for labels in labels.values_mut() {
        labels.sort_by_key(|label| label.kind);
    }
    labels
}

/// Shows a name. The current branch has a filled background.
pub fn label(label: &Label, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let is_current = label.kind == LabelKind::Current;
    let color = if is_current {
        theme.primary_foreground
    } else {
        theme.muted_foreground
    };
    let name = label.name.clone();
    h_flex()
        .id(name.clone())
        .min_w_0()
        .max_w(rems(10.))
        .h(rems(1.125))
        .gap_1()
        .px_1p5()
        .rounded_sm()
        .border_1()
        .border_color(if is_current {
            theme.primary
        } else {
            theme.muted_foreground.opacity(0.4)
        })
        .when(is_current, |this| this.bg(theme.primary))
        .text_size(CAPTION)
        .text_color(color)
        .child(
            Icon::new(label.kind.icon())
                .xsmall()
                .flex_none()
                .text_color(color),
        )
        .child(div().min_w_0().truncate().child(name.clone()))
        .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
}

/// Shows the first names, and the number of the others.
pub fn row(labels: &[Label], limit: usize, cx: &App) -> impl IntoElement + use<> {
    let hidden = labels.get(limit..).unwrap_or_default();
    let names: Vec<&str> = hidden.iter().map(|label| &*label.name).collect();
    let names = SharedString::from(names.join("\n"));
    h_flex()
        .flex_none()
        // The subject needs the other part of a narrow list.
        .max_w(relative(MAX_SHARE))
        .gap_1()
        .children(labels.iter().take(limit).map(|name| label(name, cx)))
        .when(!hidden.is_empty(), |this| {
            this.child(
                badge(format!("+{}", hidden.len()), cx.theme().muted_foreground)
                    .id("more")
                    .tooltip(move |window, cx| Tooltip::new(names.clone()).build(window, cx)),
            )
        })
}

#[cfg(test)]
mod tests {
    use nenrin_git::testing::TestRepository;

    use super::*;

    fn names(test: &TestRepository, id: Oid) -> Vec<String> {
        let snapshot = Snapshot::read(test.repository()).unwrap();
        let labels = labels(&snapshot);
        let labels = labels.get(&id).into_iter().flatten();
        labels
            .map(|label| format!("{:?} {}", label.kind, label.name))
            .collect()
    }

    #[test]
    fn the_current_branch_is_the_first_name() {
        let test = TestRepository::new();
        let first = test.commit("1");
        test.git(&["branch", "a"]);
        test.git(&["tag", "v1"]);
        test.add_origin();
        test.git(&["push", "--quiet", "origin", "a"]);
        assert_eq!(
            names(&test, first),
            [
                "Current main",
                "Branch a",
                "Tag v1",
                "RemoteBranch origin/a"
            ]
        );
        test.git(&["switch", "--detach"]);
        assert_eq!(names(&test, first)[0], "Current HEAD");
        let second = test.commit("2");
        assert_eq!(names(&test, second), ["Current HEAD"]);
    }
}
