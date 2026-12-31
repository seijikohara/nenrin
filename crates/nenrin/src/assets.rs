//! The icons that are part of the executable.

use std::borrow::Cow;

use gpui_kit::{
    AssetSource, Result, SharedString,
    assets::{Assets as ComponentAssets, IconNamed, icon_assets},
};

/// Defines the icons that the executable contains.
///
/// The catalog of the library has more icons than its bundle. An icon outside
/// the bundle would be invisible, so the app has a type for its own icons.
macro_rules! icons {
    ($($name:ident),+ $(,)?) => {
        icon_assets!(AppIcons, [$($name),+]);

        /// An icon of the app.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum IconName {
            $($name),+
        }

        impl IconNamed for IconName {
            fn path(self) -> SharedString {
                match self {
                    $(Self::$name => gpui_kit::assets::IconName::$name.path()),+
                }
            }
        }

        #[cfg(test)]
        const ALL: &[IconName] = &[$(IconName::$name),+];
    };
}

icons![
    Archive,
    ArchiveRestore,
    ArrowDown,
    ArrowDownToLine,
    ArrowLeft,
    ArrowUp,
    ArrowUpFromLine,
    Check,
    ChevronDown,
    ChevronRight,
    ChevronUp,
    CircleAlert,
    CircleCheck,
    Cloud,
    Code,
    Columns2,
    Copy,
    CornerDownRight,
    Download,
    ExternalLink,
    File,
    FileDiff,
    FileText,
    Folder,
    FolderGit2,
    FolderOpen,
    FolderPlus,
    FolderSearch,
    GitBranch,
    GitBranchPlus,
    GitCommitHorizontal,
    GitCompareArrows,
    GitGraph,
    GitMerge,
    GitMergeConflict,
    GitPullRequestArrow,
    GripVertical,
    Link,
    ListFilter,
    Lock,
    Maximize2,
    Minus,
    PanelLeft,
    Pencil,
    Pilcrow,
    Plus,
    Redo2,
    RefreshCw,
    RotateCcwClock,
    Search,
    Settings,
    SquareTerminal,
    Tag,
    TextWrap,
    Trash,
    TriangleAlert,
    Undo2,
    User,
    X,
];

/// The icons of the app and of the components.
#[derive(Clone, Copy, Debug, Default)]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match AppIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => ComponentAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = AppIcons.list(path)?;
        paths.extend(ComponentAssets.list(path)?);
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_executable_contains_every_icon() {
        for icon in ALL {
            let content = Assets.load(&icon.path()).unwrap();
            assert!(content.is_some_and(|content| content.starts_with(b"<svg")));
        }
    }
}
