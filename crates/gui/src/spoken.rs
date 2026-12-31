//! The roles that Slint cannot give, for screen readers (docs/design/gui.md, section 15).
//!
//! The interface marks an element with one of these words as its `accessible-id`. Here, on the way to the system, the
//! word becomes a role and is taken off.

use accesskit::{Node, Role, TreeUpdate};

/// `heading 1`.
const HEADING: &str = "heading";
/// A sheet. Nothing outside it is to be used while it is open.
const DIALOG: &str = "dialog";
/// The list of an archive's contents.
const TREE: &str = "tree";
/// `tree-item 2`: a row, and its level from 1.
const TREE_ITEM: &str = "tree-item";
/// Covered by a sheet, with all that is in it.
const BEHIND: &str = "behind";

/// AccessKit tells macOS neither the level of a row in an outline nor whether it is open, and a row of a list is read
/// as its text. There the tree stays a list.
const TREES: bool = !cfg!(target_os = "macos");

/// Of the three systems, AccessKit gives only Windows the level.
pub(crate) const LEVEL_IN_WORDS: bool = !cfg!(windows);

/// Before the first window: it goes for all of them.
pub(crate) fn start() {
    accesskit_winit::revise_updates(revise);
}

fn revise(update: &mut TreeUpdate) {
    for (_, node) in &mut update.nodes {
        revise_node(node, TREES);
    }
}

fn revise_node(node: &mut Node, trees: bool) {
    let Some(mark) = node.author_id().map(str::to_owned) else {
        // Slint sends an element whose component has no role as one that is not known. An icon is the usual one.
        if node.role() == Role::Unknown && node.label().is_none() && node.value().is_none() {
            node.set_role(Role::GenericContainer);
        }
        return;
    };
    node.clear_author_id();
    let (word, number) = mark.split_once(' ').unwrap_or((&mark, ""));
    let number = number.parse().unwrap_or(1);
    match word {
        HEADING => {
            node.set_role(Role::Heading);
            node.set_level(number);
            // The text of a label is its value. A heading is named by it.
            if let Some(text) = node.value().map(str::to_owned) {
                node.set_label(text);
                node.clear_value();
            }
        }
        DIALOG => {
            node.set_role(Role::Dialog);
            node.set_modal();
        }
        TREE if trees => node.set_role(Role::Tree),
        TREE_ITEM if trees => {
            node.set_role(Role::TreeItem);
            node.set_level(number);
        }
        BEHIND => node.set_hidden(),
        _ => {}
    }
    // A group is only there to carry a mark: what is in it is read as if it were not.
    if node.role() == Role::Group {
        node.set_role(Role::GenericContainer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use accesskit::{NodeId, TreeId, TreeInfo};
    use accesskit_consumer::{NodeRef, Tree, common_filter};

    fn node(role: Role, mark: &str, children: &[u64]) -> Node {
        let mut node = Node::new(role);
        if !mark.is_empty() {
            node.set_author_id(mark);
        }
        node.set_children(children.iter().map(|&id| NodeId(id)).collect::<Vec<_>>());
        node
    }

    fn text(role: Role, mark: &str, text: &str) -> Node {
        let mut node = node(role, mark, &[]);
        if role == Role::Label {
            node.set_value(text);
        } else {
            node.set_label(text);
        }
        node
    }

    /// What a screen reader finds, one line each, with what holds it before it.
    fn read(node: &NodeRef<'_>, depth: usize, lines: &mut Vec<String>) {
        let name = node.label().or_else(|| node.value()).unwrap_or_default();
        lines.push(format!("{}{:?} {name}", " ".repeat(depth), node.role()));
        for child in node.filtered_children(common_filter) {
            read(&child, depth + 1, lines);
        }
    }

    /// The window as it is with a sheet open over an archive, or without one.
    fn window(asking: bool) -> Vec<String> {
        let covered = if asking { "behind" } else { "plain" };
        let mut nodes = vec![
            (NodeId(1), node(Role::Window, "", &[2, 5, 6])),
            (NodeId(2), node(Role::Group, covered, &[3, 4])),
            (NodeId(3), text(Role::Label, "heading 1", "trip.zip")),
            (NodeId(4), text(Role::Label, "", "ZIP, 2 files")),
            (NodeId(5), text(Role::Button, "", "Cancel")),
            (NodeId(6), node(Role::Group, covered, &[7])),
            (NodeId(7), node(Role::ListBox, "tree", &[8])),
            (NodeId(8), text(Role::ListBoxOption, "tree-item 2", "a.txt")),
            (NodeId(11), node(Role::Unknown, "", &[])),
        ];
        nodes[7].1.push_child(NodeId(11));
        if asking {
            nodes[0].1.push_child(NodeId(9));
            nodes.push((NodeId(9), node(Role::Region, "dialog", &[10])));
            nodes.push((NodeId(10), text(Role::Label, "heading 2", "Password")));
        }
        let mut update = TreeUpdate {
            nodes,
            tree: Some(TreeInfo::new(NodeId(1))),
            tree_id: TreeId::ROOT,
            focus: NodeId(1),
        };
        for (_, node) in &mut update.nodes {
            revise_node(node, true);
            assert_eq!(node.author_id(), None);
        }
        let tree = Tree::new(update, true);
        let mut lines = Vec::new();
        read(&tree.state().root(), 0, &mut lines);
        lines
    }

    #[test]
    fn the_window_is_read_without_the_groups_that_carry_marks() {
        assert_eq!(
            window(false),
            [
                "Window ",
                " Heading trip.zip",
                " Label ZIP, 2 files",
                " Button Cancel",
                " Tree ",
                "  TreeItem a.txt",
            ]
        );
    }

    #[test]
    fn what_a_sheet_covers_is_not_read_and_cancel_is() {
        assert_eq!(
            window(true),
            [
                "Window ",
                " Button Cancel",
                " Dialog ",
                "  Heading Password"
            ]
        );
    }

    #[test]
    fn levels_and_the_sheet_that_must_be_answered_are_told() {
        let mut row = text(Role::ListBoxOption, "tree-item 3", "a.txt");
        revise_node(&mut row, true);
        assert_eq!((row.role(), row.level()), (Role::TreeItem, Some(3)));
        let mut row = text(Role::ListBoxOption, "tree-item 3", "a.txt");
        revise_node(&mut row, false);
        assert_eq!(row.role(), Role::ListBoxOption);
        let mut sheet = node(Role::Region, "dialog", &[]);
        revise_node(&mut sheet, true);
        assert!(sheet.is_modal());
    }
}
