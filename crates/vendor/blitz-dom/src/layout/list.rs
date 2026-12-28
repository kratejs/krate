use blitz_traits::node_id::NodeId;
use markup5ever::local_name;
use parley::FontFamily;
use style::computed_values::list_style_type::T as ListStyleType;
use style::{
    computed_values::list_style_position::T as ListStylePosition, counter_style::CounterStyle,
};
use stylo_taffy::CopyStyleGetters;

use crate::{
    BaseDocument, Node,
    layout::damage::{ALL_DAMAGE, shapes_alike},
    marks::{LIST_ITEM, MARKER, NUMBERED, TOUCHED},
    node::{ListItemLayout, ListItemLayoutPosition, Marker},
    stylo_to_parley,
};

pub(super) const BULLET_FONT_FAMILY: &str = "Bullet, monospace, sans-serif";

/// Krate patch: reversed is a boolean HTML attribute. Its value, even
/// the string "false", does not affect whether the list counts down.
pub(crate) fn list_start(node: &Node) -> (Option<i32>, i32) {
    if !node.data.is_element_with_tag_name(&local_name!("ol")) {
        return (None, 1);
    }
    let start = node.attr(local_name!("start"))
        .and_then(|v| style::servo::attr::parse_integer(v.chars()).ok());
    let step = if node.attr(local_name!("reversed")).is_some() { -1 } else { 1 };
    (start, step)
}

pub(super) fn collect_list_item_children(doc: &mut BaseDocument, node_id: NodeId) {
    let node = &doc.nodes[node_id];
    let (start, step) = list_start(node);
    let first = start.unwrap_or_else(|| {
        if step > 0 {
            return 1;
        }
        let items = node.flat_children().iter()
            .filter(|id| doc.nodes.marks.of(**id) & LIST_ITEM != 0)
            .count();
        i32::try_from(items).unwrap_or(i32::MAX)
    });
    // The number before the first item can be just outside the range of i32.
    let mut previous = i64::from(first) - i64::from(step);
    collect_items(doc, &mut previous, step, node_id);
}

fn collect_items(
    doc: &mut BaseDocument,
    previous: &mut i64,
    step: i32,
    node_id: NodeId,
) {
    // Krate patch: most boxes have no list items.
    let is_other = |id: NodeId| doc.nodes.marks.of(id) & (LIST_ITEM | MARKER) == 0;
    if doc.nodes[node_id].flat_children().iter().all(|id| is_other(*id)) {
        return;
    }
    let children = doc.nodes[node_id].flat_children().clone();
    let mut last: Option<ListItemLayout> = None;
    for child in children.into_iter() {
        let mark = doc.nodes.marks.of(child);
        if mark & (LIST_ITEM | MARKER) == 0 {
            continue;
        }
        // An item that is as it was keeps its bullet, or has none. Items in it, without
        // a list of their own, count from the first one again when it is constructed.
        let is_clean = mark & TOUCHED == 0;
        if is_clean && mark & NUMBERED == 0 && mark & LIST_ITEM != 0 {
            // Even list-style-type: none consumes a number.
            *previous = advance(*previous, step).into();
            continue;
        }
        if let Some(layout) = node_list_item_child(doc, child, previous, step, last.as_ref()) {
            if let ListItem::New(layout) = layout {
                // Krate patch: a marker inside is a part of the text of the item.
                if matches!(layout.position, ListItemLayoutPosition::Inside) {
                    doc.nodes[child].insert_damage(ALL_DAMAGE);
                }
                let node = &mut doc.nodes[child];
                node.element_data_mut().unwrap().list_item_data = Some(Box::new(layout.clone()));
                doc.nodes.marks.set(child, MARKER);
                last = Some(layout);
            }
            if !is_clean {
                collect_items(doc, previous, step, child);
            }
        } else {
            // Unset marker in case it was previously set
            let node = &mut doc.nodes[child];
            if let Some(element_data) = node.element_data_mut() {
                let was = element_data.list_item_data.take();
                if was.is_some_and(|was| matches!(was.position, ListItemLayoutPosition::Inside)) {
                    node.insert_damage(ALL_DAMAGE);
                }
            }
            if node.element_data().is_some() {
                doc.nodes.marks.unset(child, MARKER);
                if mark & LIST_ITEM == 0 {
                    doc.nodes.marks.unset(child, NUMBERED);
                }
            }
        }
    }
}

fn advance(previous: i64, step: i32) -> i32 {
    (previous + i64::from(step)).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Overrides affect following ordinals even when the item has no marker.
fn overridden_ordinal(
    node: &Node,
    style: &style::properties::ComputedValues,
    previous: i64,
) -> Option<i32> {
    let counters = style.get_counters();
    if let Some(pair) = counters.counter_set.0.0.iter().rev().find(|p| &*p.name.0 == "list-item") {
        return Some(pair.value);
    }
    if node.data.is_element_with_tag_name(&local_name!("li"))
        && let Some(value) = node.attr(local_name!("value"))
        && let Ok(number) = style::servo::attr::parse_integer(value.chars())
    {
        return Some(number);
    }
    let increment = counters.counter_increment.0.0.iter()
        .filter(|pair| &*pair.name.0 == "list-item")
        .map(|pair| pair.value)
        .reduce(i32::saturating_add)?;
    let reset = counters.counter_reset.0.0.iter()
        .rev().find(|pair| &*pair.name.0 == "list-item")
        .map_or(0, |pair| pair.value);
    Some(advance(previous, reset.saturating_add(increment)))
}

// Return a child node which is of display: list-item
fn node_list_item_child(
    doc: &mut BaseDocument,
    child_id: NodeId,
    previous: &mut i64,
    step: i32,
    last: Option<&ListItemLayout>,
) -> Option<ListItem> {
    let node = &doc.nodes[child_id];

    // We only care about elements with display: list-item (li's have this automatically)
    let styles = node.primary_styles()?;
    if !styles.get_box().display.is_list_item() {
        return None;
    }

    //Break on container elements when already in a list
    if node
        .element_data()
        .map(|element_data| {
            matches!(
                element_data.name.local,
                local_name!("ol") | local_name!("ul"),
            )
        })
        .unwrap_or(false)
    {
        return None;
    };

    let list_style_type = styles.get_list_style_type();
    let list_style_position = styles.clone_list_style_position();
    let explicit = overridden_ordinal(node, &styles, *previous);
    let ordinal = explicit.unwrap_or_else(|| advance(*previous, step));
    *previous = ordinal.into();
    let marker = marker_for_style(list_style_type, ordinal);
    let numbered = explicit.is_some() || matches!(marker, Some(Marker::String(_)));
    doc.nodes.marks.put(child_id, NUMBERED, numbered);
    let marker = marker?;

    // Krate patch: the marker it has is shaped with the same style. Every change
    // among the items of a list comes here for all of them.
    let scale = doc.viewport.scale();
    let is_outside = list_style_position == ListStylePosition::Outside;
    let fits = |layout: &ListItemLayout| {
        layout.marker == marker
            && match &layout.position {
                ListItemLayoutPosition::Inside => !is_outside,
                ListItemLayoutPosition::Outside(text) => {
                    is_outside && text.scale() == scale && shapes_alike(&layout.style, &styles)
                }
            }
    };
    let element = node.element_data().unwrap();
    if element.list_item_data.as_deref().is_some_and(fits) {
        return Some(ListItem::AsBefore);
    }
    // That of the item before is painted with the colour of the item it is on.
    if let Some(layout) = last.filter(|layout| fits(layout)) {
        return Some(ListItem::New(layout.clone()));
    }
    let style = (*styles).clone();

    let position = match list_style_position {
        ListStylePosition::Inside => ListItemLayoutPosition::Inside,
        ListStylePosition::Outside => {
            let mut parley_style = stylo_to_parley::style(child_id, &styles);
            // The UA stylesheet gives `::marker` `white-space: pre` (CSS Lists 3
            // §3.1). Without it the tree builder collapses the trailing space of
            // "1. " away and an outside marker ends flush against the item text.
            parley_style.white_space_collapse = parley::WhiteSpaceCollapse::Preserve;

            if let Some(font_family) = font_for_bullet_style(list_style_type) {
                parley_style.font_family = font_family;
            }

            // Create a parley tree builder
            let mut font_ctx = doc.font_ctx.lock().unwrap();
            let mut builder = doc.layout_ctx.tree_builder(
                &mut font_ctx,
                doc.viewport.scale(),
                true,
                &parley_style,
            );

            match &marker {
                Marker::Char(char) => {
                    let mut buf = [0u8; 4];
                    builder.push_text(char.encode_utf8(&mut buf));
                }
                Marker::String(str) => builder.push_text(str),
            };

            let mut layout = builder.build().0;
            let width = layout.calculate_content_widths().max;
            layout.break_all_lines(Some(width));

            ListItemLayoutPosition::Outside(std::sync::Arc::new(layout))
        }
    };

    Some(ListItem::New(ListItemLayout {
        marker,
        position,
        content_box_subpixel_offset: taffy::Point::ZERO,
        style,
    }))
}

/// What a list item gets for a marker.
enum ListItem {
    New(ListItemLayout),
    /// The one it has.
    AsBefore,
}

// Determine the marker to render for a given list style type
fn marker_for_style(list_style_type: &ListStyleType, ordinal: i32) -> Option<Marker> {
    Some(match &list_style_type.0 {
        CounterStyle::None => return None,
        CounterStyle::Name(name) => match &*name.0 {
            "disc" => Marker::Char('•'),
            "circle" => Marker::Char('◦'),
            "square" => Marker::Char('▪'),
            "disclosure-open" => Marker::Char('▾'),
            "disclosure-closed" => Marker::Char('▸'),
            _ => {
                // Use the same numbering as counter() for letters, Roman
                // numerals, padded decimal and the decimal fallback.
                let mut text = String::new();
                crate::counters::format(ordinal, &list_style_type.0, &mut text);
                text.push_str(if &*name.0 == "cjk-decimal" { "、" } else { ". " });
                Marker::String(text)
            }
        },
        CounterStyle::String(atom_string) => Marker::String(atom_string.as_ref().to_string()),
        CounterStyle::Symbols { .. } => {
            let mut text = String::new();
            crate::counters::format(ordinal, &list_style_type.0, &mut text);
            text.push(' ');
            Marker::String(text)
        }
    })
}

// Override the font to our specific bullet font when rendering bullets
fn font_for_bullet_style(list_style_type: &ListStyleType) -> Option<FontFamily<'static>> {
    if list_style_type.0.is_bullet() {
        return Some(BULLET_FONT_FAMILY.into());
    }

    None
}

#[cfg(test)]
mod tests {
    use crate::node::Marker;
    use style::{
        Atom,
        counter_style::CounterStyle,
        values::{CustomIdent, computed::ListStyleType},
    };

    use super::marker_for_style;

    fn list_style(s: &str) -> ListStyleType {
        ListStyleType(CounterStyle::Name(CustomIdent(Atom::from(s))))
    }

    #[test]
    fn test_marker_for_disc() {
        let result = marker_for_style(&ListStyleType::disc(), 1);
        assert_eq!(result, Some(Marker::Char('•')));
    }

    #[test]
    fn test_marker_for_decimal() {
        let result_1 = marker_for_style(&list_style("decimal"), 1);
        let result_2 = marker_for_style(&list_style("decimal"), 2);
        assert_eq!(result_1, Some(Marker::String("1. ".to_string())));
        assert_eq!(result_2, Some(Marker::String("2. ".to_string())));
    }

    #[test]
    fn test_marker_for_lower_alpha() {
        let result_1 = marker_for_style(&list_style("lower-alpha"), 1);
        let result_2 = marker_for_style(&list_style("lower-alpha"), 2);
        let result_extended_1 = marker_for_style(&list_style("lower-alpha"), 27);
        let result_extended_2 = marker_for_style(&list_style("lower-alpha"), 28);
        assert_eq!(result_1, Some(Marker::String("a. ".to_string())));
        assert_eq!(result_2, Some(Marker::String("b. ".to_string())));
        assert_eq!(result_extended_1, Some(Marker::String("aa. ".to_string())));
        assert_eq!(result_extended_2, Some(Marker::String("ab. ".to_string())));
    }

    #[test]
    fn test_marker_for_upper_alpha() {
        let result_1 = marker_for_style(&list_style("upper-alpha"), 1);
        let result_2 = marker_for_style(&list_style("upper-alpha"), 2);
        let result_extended_1 = marker_for_style(&list_style("upper-alpha"), 27);
        let result_extended_2 = marker_for_style(&list_style("upper-alpha"), 28);
        assert_eq!(result_1, Some(Marker::String("A. ".to_string())));
        assert_eq!(result_2, Some(Marker::String("B. ".to_string())));
        assert_eq!(result_extended_1, Some(Marker::String("AA. ".to_string())));
        assert_eq!(result_extended_2, Some(Marker::String("AB. ".to_string())));
    }
}
