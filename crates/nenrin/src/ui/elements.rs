//! Small elements that several parts of the window share.

use std::panic::Location;

use gpui_kit::{
    App, AppContext as _, ClipboardItem, Div, ElementId, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Rems, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, StyledText, TestSupportExt as _, Text, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        alert::{Alert, AlertVariant},
        button::{Button, ButtonVariants as _},
        empty::{
            Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant,
            EmptyTitle,
        },
        h_flex,
        list::ListItem,
        notification::{Notification, NotificationType},
        spinner::Spinner,
        tag::Tag,
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative, rems, text,
};

use crate::{
    assets::IconName,
    theme::{BODY, CAPTION, TITLE},
};

/// The widest line of an explanation.
const EXPLANATION_WIDTH: f32 = 440.;
/// The height of a line in a message, as in the notifications of GPUI Kit.
const MESSAGE_LINE_HEIGHT: Rems = rems(1.25);

/// Creates a text that VoiceOver reads. The place of the call identifies the text.
#[track_caller]
fn readable(text: impl Into<SharedString>) -> Text {
    let text = text.into();
    if text.is_empty() {
        Text::new_inaccessible(text)
    } else {
        Text::new(ElementId::CodeLocation(*Location::caller()), text)
    }
}

/// Shows text in the font for code.
///
/// The place of the call identifies the text for VoiceOver. A call that runs several times
/// needs a parent with a different ID each time.
#[track_caller]
pub fn code(text: impl Into<SharedString>, cx: &App) -> Div {
    code_style(cx).child(readable(text))
}

/// Creates a [`code`] inside an element with a name, such as a button or a row.
///
/// VoiceOver reads only the name and the description of such an element. The caller adds the
/// text to one of them.
pub fn button_code(text: impl Into<SharedString>, cx: &App) -> Div {
    code_style(cx).child(text.into())
}

fn code_style(cx: &App) -> Div {
    div().font_family(cx.theme().mono_font_family.clone())
}

/// Shows secondary information. See [`code`] for the identity of the text.
#[track_caller]
pub fn caption(text: impl Into<SharedString>, cx: &App) -> Div {
    caption_style(cx).child(readable(text))
}

/// Creates a [`caption`] inside an element with a name. See [`button_code`].
pub fn button_caption(text: impl Into<SharedString>, cx: &App) -> Div {
    caption_style(cx).child(text.into())
}

fn caption_style(cx: &App) -> Div {
    div()
        .text_size(CAPTION)
        .text_color(cx.theme().muted_foreground)
}

/// Shows a text in one line. A text without sufficient space ends with an ellipsis, and only
/// then the tooltip shows the whole text.
pub fn one_line(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    button_line(id, text.clone()).when(!text.is_empty(), |this| {
        this.role(Role::Label).aria_value(text)
    })
}

/// Creates a [`one_line`] inside an element with a name. See [`button_code`].
pub fn button_line(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    let content = StyledText::new(text.clone());
    let layout = content.layout().clone();
    div()
        .id(id)
        .min_w_0()
        .truncate()
        .child(content)
        .tooltip(move |window, cx| {
            if layout.text() == *text {
                cx.new(|_| gpui_kit::Empty).into()
            } else {
                let text = text.clone();
                Tooltip::element(move |_, _| {
                    div()
                        .id("whole-text")
                        .test_support()
                        .aria_label(text.clone())
                        .child(text.clone())
                })
                .build(window, cx)
            }
        })
}

/// Shows secondary information in one line. See [`one_line`].
pub fn one_line_caption(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    one_line(id, text)
        .text_size(CAPTION)
        .text_color(cx.theme().muted_foreground)
}

/// Creates a [`one_line_caption`] inside an element with a name. See [`button_code`].
pub fn button_line_caption(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    button_line(id, text)
        .text_size(CAPTION)
        .text_color(cx.theme().muted_foreground)
}

/// Shows an icon in the color of secondary information.
pub fn quiet_icon(icon: IconName, cx: &App) -> Icon {
    Icon::new(icon)
        .small()
        .text_color(cx.theme().muted_foreground)
}

/// Adds a short state, such as "Unfinished", to a tag. A long text ends with an
/// ellipsis. The name or the description of the element around the tag contains the text.
pub fn state_tag(tag: Tag, text: impl Into<SharedString>) -> Tag {
    tag.small()
        .flex_none()
        .max_w_64()
        .text_size(CAPTION)
        .child(button_line("state", text))
}

/// Shows in the middle of a page that it has no content. The caller adds the buttons
/// with [`empty_actions`].
pub fn empty(icon: IconName, title: impl Into<SharedString>) -> Empty {
    Empty::new().size_full().header(empty_header(icon, title))
}

/// Explains in the middle of a page why it has no content, or what the user can do.
pub fn explained(
    icon: IconName,
    title: impl Into<SharedString>,
    explanation: impl Into<SharedString>,
) -> Empty {
    let explanation = EmptyDescription::new()
        .text_size(BODY)
        .child(text!(explanation));
    let header = empty_header(icon, title).description(explanation);
    Empty::new().size_full().header(header)
}

fn empty_header(icon: IconName, title: impl Into<SharedString>) -> EmptyHeader {
    let title = title.into();
    // The component gives the title no role, so VoiceOver would not know the heading.
    let heading = div()
        .id("empty-title")
        .test_support()
        .role(Role::Heading)
        .aria_label(title.clone())
        .child(title);
    EmptyHeader::new()
        .max_w(px(EXPLANATION_WIDTH))
        .media(
            EmptyMedia::new()
                .with_variant(EmptyMediaVariant::Icon)
                .child(Icon::new(icon)),
        )
        .title(EmptyTitle::new().text_size(TITLE).child(heading))
}

/// Returns the buttons below the explanation of a page without content.
pub fn empty_actions(buttons: impl IntoIterator<Item = Button>) -> EmptyContent {
    let buttons = h_flex()
        .flex_wrap()
        .justify_center()
        .gap_2()
        .children(buttons);
    EmptyContent::new()
        .max_w(px(EXPLANATION_WIDTH))
        .child(buttons)
}

/// Shows that a page reads its content.
#[track_caller]
pub fn reading(text: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .text_size(BODY)
        .text_color(cx.theme().muted_foreground)
        .child(Spinner::new().small())
        .child(readable(text))
}

/// Shows an important message without buttons. The text must also name the state.
pub fn alert(id: &'static str, variant: AlertVariant, text: SharedString) -> impl IntoElement {
    let icon = match variant {
        AlertVariant::Error => IconName::CircleAlert,
        _ => IconName::TriangleAlert,
    };
    // The part has no role, so VoiceOver reads only the component inside. The label
    // identifies the part in the tests.
    div().id(id).test_support().aria_label(text.clone()).child(
        Alert::new("alert", text)
            .with_variant(variant)
            .small()
            .icon(Icon::new(icon))
            .text_size(BODY)
            .line_height(relative(1.5)),
    )
}

/// Shows an important state with its buttons above the content of a page. VoiceOver
/// reads `label`, because `content` has only plain texts. `id` is different for each banner
/// of a page.
///
/// The component `Alert` accepts only a text as its content, so a message with buttons
/// cannot use the component.
pub fn banner<C: IntoElement>(
    id: &'static str,
    icon: IconName,
    color: Hsla,
    label: SharedString,
    content: C,
    cx: &App,
) -> impl IntoElement + use<C> {
    h_flex()
        .id(id)
        .test_support()
        .role(Role::Alert)
        .aria_label(label)
        .flex_none()
        .min_h_10()
        .gap_2()
        .px_4()
        .py_1p5()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(color.opacity(0.08))
        .text_size(BODY)
        .child(Icon::new(icon).small().text_color(color))
        .child(content)
}

/// Shows the title and the commands of a page or of a part of it.
pub fn header(title: impl Into<SharedString>, cx: &App) -> Div {
    let title = title.into();
    h_flex()
        .flex_none()
        .h_10()
        .gap_2()
        .px_4()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .id(title.clone())
                .role(Role::Heading)
                .aria_label(title.clone())
                .text_size(BODY)
                .font_semibold()
                .child(title),
        )
}

/// Returns a row of a list. The component of GPUI Kit shows the selection, but it does not
/// report its role and the selection to VoiceOver.
pub fn list_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    is_selected: bool,
) -> ListItem {
    ListItem::new(id)
        .role(Role::ListItem)
        .accessibility_label(label)
        .selected(is_selected)
        .aria_selected(is_selected)
}

/// Puts an item into a row of a list. A press belongs to the item, so its release cannot
/// click another item that moved to the row. A menu belongs to the row, because the library
/// shows an open menu only while its element is below the position of the click.
pub fn item_row(
    index: usize,
    item: impl std::fmt::Display,
    content: impl IntoElement,
) -> Stateful<Div> {
    let item = SharedString::from(format!("item {item}"));
    let content = div().id(item).w_full().child(content);
    div().id(("place", index)).w_full().child(content)
}

/// Returns a button with only an icon. The tooltip and VoiceOver use `label`.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: IconName,
    label: impl Into<SharedString>,
) -> Button {
    let label = label.into();
    Button::new(id)
        .ghost()
        .small()
        .icon(Icon::new(icon))
        .accessibility_label(label.clone())
        .tooltip(label)
}

/// Creates a message in the style of GPUI Kit whose texts VoiceOver reads.
///
/// The title and the message of the component are strings without a node.
pub fn notification(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
) -> Notification {
    let (title, message) = (title.into(), message.into());
    Notification::new().content(move |_, _, _| {
        let line = || div().text_sm().line_height(MESSAGE_LINE_HEIGHT);
        v_flex()
            .when(!title.is_empty(), |this| {
                this.child(line().font_semibold().child(text!(title.clone())))
            })
            .when(!message.is_empty(), |this| {
                this.child(line().child(text!(message.clone())))
            })
            .into_any_element()
    })
}

/// Copies a text, and confirms the copy.
pub fn copy(text: impl Into<String>, name: &str, window: &mut Window, cx: &mut App) {
    struct Copied;
    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
    window.push_notification(
        notification("", format!("Copied {name}"))
            .id::<Copied>()
            .with_type(NotificationType::Success),
        cx,
    );
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::{
        Context, Render, TestAppContext, VisualTestContext, base::Root, size,
        test::TestWindowExt as _,
    };

    use super::*;

    /// More than the delay of a tooltip.
    const DELAY: Duration = Duration::from_secs(1);
    const TEXT: &str = "A text with several words";

    struct Lines;

    impl Render for Lines {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let line = |id, width: f32| {
                let line = div().id(id).test_support().w(px(width));
                line.child(one_line("text", TEXT))
            };
            div().child(line("narrow", 60.)).child(line("wide", 600.))
        }
    }

    #[gpui_kit::test]
    fn the_tooltip_shows_only_a_text_that_does_not_fit(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let window = cx.open_window(size(px(800.), px(400.)), |window, cx| {
            let view = cx.new(|_| Lines);
            Root::new(view, window, cx)
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        for (line, is_cut) in [("narrow", true), ("wide", false)] {
            cx.update(|window, cx| window.render_frame(cx));
            cx.update(|window, cx| window.hover(line, cx));
            cx.executor().advance_clock(DELAY);
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
            let whole = cx.update(|window, _| window.try_find("whole-text"));
            let label = whole.as_ref().and_then(|text| text.label());
            assert_eq!(label, is_cut.then_some(TEXT), "{line}");
        }
    }
}
