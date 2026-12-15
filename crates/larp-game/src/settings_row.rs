//! The title's stepper row, changed so that it can also show a row of the
//! layer in the title's Settings list.
//!
//! A stepper of the title turns its value into a text through a conversion
//! its code registers by name, and a row of the layer has none. The row's
//! data does have a text key the stepper never uses, `Transition`, which a
//! toggle of the title uses for the screen it opens. The changed row shows
//! the text of that key in place of the converted value when the key is set.
//! For a stepper of the title it is empty, so those look as before.

use crate::rbf::{Doc, Elem, Node};

const CONTENT: &str = "GRD_StepperContent";
const VALUE: &str = "TXT_StepperLabel";
/// The text beside the title's own, for a row whose data has a text key.
const TEXT: &str = "TXT_StepperText";
/// The member of a row's data that holds the text key.
pub const TEXT_MEMBER: &str = "Transition";

/// A piece of the title's layout is not where this code expects it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing(pub &'static str);

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the title's stepper row has no {}", self.0)
    }
}

fn object<'a>(parent: &'a mut Elem, name: &'static str) -> Result<&'a mut Elem, Missing> {
    parent
        .get_mut("Children")
        .and_then(|c| c.elems_mut().find(|e| e.string_of("Name") == Some(name)))
        .ok_or(Missing(name))
}

fn local(kind: &str, path: &str) -> Elem {
    Elem::new(kind).with(Elem::text("PathType", "PATH_LOCAL")).with(Elem::text("Path", path))
}

/// A binding of the object's `member` to `source` of the row's data. A row
/// whose data cannot give it keeps what the layout says.
fn link(member: &str, source: &str) -> Elem {
    Elem::new("Item")
        .with(local("MemberPath", member))
        .with(Elem::new("BindingSetup").with(Elem::text("Path", source)))
        .with(Elem::text("LinkAttributes", "OPTIONAL_LINK"))
}

/// The title's stepper row with the second value text.
pub fn patched(stock: &Doc) -> Result<Doc, Missing> {
    let mut doc = stock.clone();
    let row = doc.root.get_mut("PrefabObject").ok_or(Missing("PrefabObject"))?;

    let content = object(row, CONTENT)?;
    let value = object(content, VALUE)?;
    let mut text = value.clone();
    text.set("Name", TEXT);
    let links = text.get_mut("BindingSet").and_then(|s| s.get_mut("LinkRequests")).ok_or(Missing("LinkRequests"))?;
    links.nodes = vec![Node::Elem(link("Text", TEXT_MEMBER)), Node::Elem(link("Enabled", "Enabled"))];
    // True while the key is empty: a hash string without a value is the
    // empty one, and equal is the conversion's default.
    let unset = Elem::typed("Converter", "rage__fwuiBoolValueConversion").with(Elem::typed("TargetValue", "rage__fwuiValueHashString"));
    value
        .get_mut("BindingSet")
        .and_then(|s| s.get_mut("LinkRequests"))
        .ok_or(Missing("LinkRequests"))?
        .push(link("Visible", TEXT_MEMBER).with(unset));
    let children = content.get_mut("Children").ok_or(Missing("Children"))?;
    let after = children.nodes.iter().position(|n| matches!(n, Node::Elem(e) if e.string_of("Name") == Some(VALUE)));
    children.nodes.insert(after.ok_or(Missing(VALUE))? + 1, Node::Elem(text));

    // The row colours its texts by its state (focused, disabled) from this list.
    let styled = row
        .get_mut("BehaviorSet")
        .and_then(|s| s.get_mut("Behaviors"))
        .and_then(|b| b.elems_mut().find(|b| b.attr("type") == Some("uiBehaviorStyledStateMultiTarget")))
        .and_then(|b| b.get_mut("Contexts"))
        .ok_or(Missing("styled texts"))?;
    styled.push(local("Item", &format!("{CONTENT}.{TEXT}")));
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rbf::tests::samples;

    fn stock() -> Doc {
        let path = samples().join("data.rpf/data/ui/ui_content.rpf/settings_menu/controls/list_items/settings_list_item_stepper.zmt");
        Doc::parse(&std::fs::read(path).expect("the stock stepper row")).expect("a readable layout")
    }

    fn count(at: &Elem, wanted: &dyn Fn(&Elem) -> bool) -> usize {
        usize::from(wanted(at)) + at.elems().map(|e| count(e, wanted)).sum::<usize>()
    }

    /// The components of the longest local binding path under `at`.
    fn longest_path(at: &Elem) -> usize {
        let own = match at.string_of("PathType") {
            Some("PATH_LOCAL") => at.string_of("Path").map_or(0, |p| p.split('.').count()),
            _ => 0,
        };
        at.elems().map(longest_path).max().unwrap_or(0).max(own)
    }

    #[test]
    #[ignore = "requires the title's layout files in LARP_RBF_SAMPLES"]
    fn the_patched_row_has_one_more_text_and_reads_back() {
        let stock = stock();
        let built = patched(&stock).expect("a patched row");
        let read = Doc::parse(&built.write()).expect("a readable layout");
        assert_eq!(read, built);
        let texts = |doc: &Doc| count(&doc.root, &|e| e.attr("type") == Some("UIText"));
        assert_eq!(texts(&read), texts(&stock) + 1);
        let bound = |doc: &Doc| count(&doc.root, &|e| e.name == "BindingSetup" && e.string_of("Path") == Some(TEXT_MEMBER));
        assert_eq!((bound(&stock), bound(&read)), (0, 2));
    }

    /// The title joins an object's place in its tree (two entries a level)
    /// and a local binding path in a list of 48 entries without a check. A
    /// longer path in a layout of ours crashed it, so none is added here.
    #[test]
    #[ignore = "requires the title's layout files in LARP_RBF_SAMPLES"]
    fn the_patched_row_has_no_longer_binding_path_than_the_stock_row() {
        let stock = stock();
        let built = patched(&stock).expect("a patched row");
        assert_eq!(longest_path(&built.root), longest_path(&stock.root));
        let depth = |doc: &Doc| {
            fn deepest(at: &Elem) -> usize {
                at.get("Children").map_or(0, |c| 1 + c.elems().map(deepest).max().unwrap_or(0))
            }
            doc.root.get("PrefabObject").map_or(0, deepest)
        };
        assert_eq!(depth(&built), depth(&stock));
    }
}
