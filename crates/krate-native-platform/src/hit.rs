//! What is at a point of a page, for engines that do not tell what was
//! right-clicked (WKWebView).

use serde::Deserialize;

use crate::menu::ContextClick;

/// JavaScript that describes the element at a position in the view, as JSON
/// text for [`add`].
pub(crate) fn script(x: i32, y: i32) -> String {
    format!(
        "(function(x,y){{var o={{}};try{{var e=document.elementFromPoint(x,y);if(e&&e.closest){{\
         var a=e.closest('a[href]');if(a)o.link=a.href;\
         var i=e.closest('img');if(i)o.image=i.currentSrc||i.src;\
         var m=e.closest('video,audio');if(m)o.media=m.currentSrc||m.src;\
         var d=e.closest('input,textarea,[contenteditable]');\
         if(d){{var t=d.tagName!=='INPUT'||/^(|text|search|url|tel|email|password|number)$/.test((d.type||'').toLowerCase());\
         o.editable=!!(t&&!d.readOnly&&!d.disabled&&(/^(INPUT|TEXTAREA)$/.test(d.tagName)||d.isContentEditable))}}}}\
         o.selection=String(getSelection())}}catch(_){{}}return JSON.stringify(o)}})({x},{y})"
    )
}

/// Adds the answer of [`script`]. One that makes no sense adds nothing.
pub(crate) fn add(click: &mut ContextClick, answer: &str) {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Hit {
        link: String,
        image: String,
        media: String,
        editable: bool,
        selection: String,
    }
    let Ok(hit) = serde_json::from_str::<Hit>(answer) else {
        return;
    };
    for (kind, there) in [
        ("link", !hit.link.is_empty()),
        ("image", !hit.image.is_empty()),
        ("media", !hit.media.is_empty()),
        ("editable", hit.editable),
        ("selection", !hit.selection.is_empty()),
    ] {
        if there && !click.kinds.contains(&kind) {
            click.kinds.push(kind);
        }
    }
    click.link_url = hit.link;
    click.image_url = hit.image;
    click.media_url = hit.media;
    click.selection_text = hit.selection;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hit_fills_the_click() {
        let mut click = ContextClick {
            kinds: vec!["page", "editable"],
            ..ContextClick::default()
        };
        add(
            &mut click,
            r#"{"link":"krate://app/a","editable":true,"selection":"wrod"}"#,
        );
        assert_eq!(click.kinds, ["page", "editable", "link", "selection"]);
        assert_eq!(click.link_url, "krate://app/a");
        assert_eq!(click.selection_text, "wrod");
        let before = click.clone();
        add(&mut click, "");
        assert_eq!(click, before);
        assert!(script(3, 4).ends_with("(3,4)"));
    }
}
