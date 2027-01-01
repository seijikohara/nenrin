//! The names of branches and tags beside the commits.

use std::collections::HashMap;

use gpui_kit::{
    Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _,
    component::{Icon, Sizable as _, h_flex, tag::Tag, tooltip::Tooltip},
    div,
    prelude::FluentBuilder as _,
    relative, rems,
};
use nenrin_git::{Head, Oid};

use crate::{assets::IconName, model::Snapshot, theme::CAPTION, ui::elements::state_tag};

/// The largest part of a row that the names can take.
const MAX_SHARE: f32 = 0.4;
/// The name of a commit that is checked out without a branch.
const DETACHED: &str = "HEAD";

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

impl Label {
    /// Describes the name for VoiceOver. The word tells what the icon shows.
    pub fn spoken(&self) -> String {
        let kind = match self.kind {
            LabelKind::Current if &*self.name == DETACHED => return self.name.to_string(),
            LabelKind::Current => "current branch",
            LabelKind::Branch => "branch",
            LabelKind::Tag => "tag",
            LabelKind::RemoteBranch => "remote branch",
        };
        format!("{kind} {}", self.name)
    }
}

/// Describes for VoiceOver what [`row`] shows.
pub fn spoken(labels: &[Label], limit: usize) -> Vec<String> {
    let names = labels.iter().take(limit).map(Label::spoken);
    names.chain(hidden_count(labels, limit)).collect()
}

/// Returns the number of the names that a row leaves out, such as "+2".
fn hidden_count(labels: &[Label], limit: usize) -> Option<String> {
    (labels.len() > limit).then(|| format!("+{}", labels.len() - limit))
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
        add(*id, LabelKind::Current, DETACHED.to_owned());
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

/// Shows a name. The current branch has a filled background. The caller adds the text
/// [`Label::spoken`] to an element for VoiceOver.
pub fn label(label: &Label) -> Stateful<Div> {
    let tag = if label.kind == LabelKind::Current {
        Tag::primary()
    } else {
        Tag::secondary().outline()
    };
    let name = label.name.clone();
    let text = h_flex()
        .min_w_0()
        .gap_1()
        .child(Icon::new(label.kind.icon()).xsmall().flex_none())
        .child(div().min_w_0().truncate().child(name.clone()));
    h_flex()
        // A branch and a tag can have the same name.
        .id((name.clone(), label.kind as usize))
        .min_w_0()
        .max_w(rems(10.))
        .child(
            tag.small()
                .min_w_0()
                .h(rems(1.125))
                .text_size(CAPTION)
                .child(text),
        )
        .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
}

/// Shows the first names, and the number of the others.
pub fn row(labels: &[Label], limit: usize) -> impl IntoElement + use<> {
    let hidden = labels.get(limit..).unwrap_or_default();
    let names: Vec<&str> = hidden.iter().map(|label| &*label.name).collect();
    let names = SharedString::from(names.join("\n"));
    h_flex()
        .flex_none()
        // The subject needs the other part of a narrow list.
        .max_w(relative(MAX_SHARE))
        .gap_1()
        .children(labels.iter().take(limit).map(label))
        .when_some(hidden_count(labels, limit), |this, count| {
            this.child(
                div()
                    .id("more")
                    .flex_none()
                    .child(state_tag(Tag::secondary().outline(), count))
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
