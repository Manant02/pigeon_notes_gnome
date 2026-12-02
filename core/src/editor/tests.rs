//! Ported from the Android app's `DocumentModelTest` and `EditorFuzzTest`.

use super::*;
use crate::markdown::blocks::BlockKind::*;
use std::cell::Cell;
use std::rc::Rc;

fn model(text: &str) -> Document {
    Document::new(text)
}

fn kinds(m: &Document) -> Vec<BlockKind> {
    m.blocks().iter().map(|b| b.kind).collect()
}

fn text(m: &Document) -> String {
    m.active().unwrap().text.clone()
}

fn active(m: &Document) -> &Active {
    m.active().unwrap()
}

/// Activates the block at `index` (tests address blocks by position, the editor by id).
fn activate(m: &mut Document, index: usize, offset: usize) {
    let id = m.blocks()[index].id;
    m.activate(id, offset);
}

fn toggle(m: &mut Document, index: usize, offset: usize) {
    let id = m.blocks()[index].id;
    m.toggle_checkbox(id, offset);
}

/// Replaces what the active block's field holds, the cursor at its end.
fn set(m: &mut Document, t: &str) {
    m.set_active_text(t, (t.len(), t.len()));
}

/// Activates the block at `index` and types `t` over its content.
fn type_in(m: &mut Document, index: usize, t: &str, cursor_at_end: bool) {
    activate(m, index, 0);
    let c = if cursor_at_end { t.len() } else { 0 };
    m.set_active_text(t, (c, c));
}

fn first(m: &Document, kind: BlockKind) -> usize {
    m.blocks().iter().position(|b| b.kind == kind).unwrap()
}

#[test]
fn enter_at_the_start_of_a_block_inserts_an_empty_line_above() {
    let mut m = model("One\n\nTwo\n");
    activate(&mut m, 1, 0);
    m.split_active(0);
    assert_eq!(m.doc(), "One\n\n\nTwo\n");
    assert_eq!(kinds(&m), vec![Paragraph, Empty, Paragraph]);
    // The cursor stays with the text that moved down.
    assert_eq!(text(&m), "Two");
}

#[test]
fn enter_at_the_end_opens_an_empty_line_below() {
    let mut m = model("One\n\nTwo\n");
    activate(&mut m, 0, 3);
    m.split_active(3);
    assert_eq!(active(&m).kind, Empty);
    set(&mut m, "Mid");
    m.commit();
    assert_eq!(m.doc(), "One\n\nMid\n\nTwo\n");
}

#[test]
fn enter_in_the_middle_splits_the_block() {
    let mut m = model("Hello world\n");
    activate(&mut m, 0, 5);
    m.split_active(5);
    assert_eq!(m.doc(), "Hello\n\nworld\n");
    assert_eq!(text(&m), "world");
}

#[test]
fn repeated_enter_on_empty_lines_stacks_whitespace() {
    let mut m = model("One\n");
    activate(&mut m, 0, 3);
    m.split_active(3);
    m.split_active(0);
    m.split_active(0);
    set(&mut m, "End");
    m.commit();
    assert_eq!(m.doc(), "One\n\n\n\nEnd\n");
}

#[test]
fn typing_in_an_empty_line_keeps_the_surrounding_whitespace() {
    let mut m = model("A\n\n\n\nB\n");
    assert_eq!(m.blocks().iter().filter(|b| b.kind == Empty).count(), 2);
    let e = first(&m, Empty);
    type_in(&mut m, e, "Mid", true);
    m.commit();
    assert_eq!(m.doc(), "A\n\nMid\n\n\nB\n");
}

#[test]
fn backspace_on_an_empty_line_removes_it_and_moves_up() {
    let mut m = model("One\n\n\n\nTwo\n");
    let e = first(&m, Empty);
    activate(&mut m, e, 0);
    m.delete_empty_active();
    assert_eq!(m.doc(), "One\n\n\nTwo\n");
    assert_eq!(text(&m), "One");
}

#[test]
fn backspace_steps_through_consecutive_blank_lines_before_reaching_text() {
    let mut m = model("One\n\n\n\n\nTwo\n");
    assert_eq!(m.blocks().iter().filter(|b| b.kind == Empty).count(), 3);
    let last = m.blocks().iter().rposition(|b| b.kind == Empty).unwrap();
    activate(&mut m, last, 0);
    m.delete_empty_active();
    assert_eq!(m.doc(), "One\n\n\n\nTwo\n");
    assert_eq!(active(&m).kind, Empty, "lands on the blank line above, not on the text");
    m.delete_empty_active();
    assert_eq!(m.doc(), "One\n\n\nTwo\n");
    assert_eq!(active(&m).kind, Empty);
    m.delete_empty_active();
    assert_eq!(m.doc(), "One\n\nTwo\n");
    assert_eq!(text(&m), "One");
}

#[test]
fn backspace_at_the_end_of_the_note_eats_trailing_blank_lines_one_at_a_time() {
    let mut m = model("One\n");
    activate(&mut m, 0, 3);
    m.split_active(3);
    m.split_active(0);
    assert_eq!(m.doc(), "One\n\n\n");
    m.delete_empty_active();
    assert_eq!(m.doc(), "One\n\n");
    assert!(active(&m).at_end, "stays at the end rather than jumping into the text");
    m.delete_empty_active();
    assert_eq!(text(&m), "One");
}

#[test]
fn emptying_a_block_leaves_a_single_empty_line() {
    let mut m = model("One\n\nTwo\n\nThree\n");
    type_in(&mut m, 1, "", true);
    m.commit();
    assert_eq!(m.doc(), "One\n\n\nThree\n");
    assert_eq!(kinds(&m), vec![Paragraph, Empty, Paragraph]);
}

#[test]
fn leaving_a_list_on_an_empty_item_continues_below_it() {
    let mut m = model("- one\n- two\n\nAfter\n");
    activate(&mut m, 0, 0);
    set(&mut m, "- one\n- two\n- ");
    let src = text(&m);
    m.leave_list_active(src.find("- two").unwrap() + 6, src.len());
    assert_eq!(m.doc(), "- one\n- two\n\n\nAfter\n");
    assert_eq!(active(&m).kind, Empty);
    set(&mut m, "Next");
    m.commit();
    assert_eq!(m.doc(), "- one\n- two\n\nNext\n\nAfter\n");
}

#[test]
fn checkbox_toggles_without_opening_the_block() {
    let mut m = model("- [ ] todo\n- [x] done\n");
    let at = m.blocks()[0].source.find("[ ]").unwrap();
    toggle(&mut m, 0, at);
    assert_eq!(m.doc(), "- [x] todo\n- [x] done\n");
    assert!(m.active().is_none());
    let at = m.blocks()[0].source.find("[x]").unwrap();
    toggle(&mut m, 0, at);
    assert_eq!(m.doc(), "- [ ] todo\n- [x] done\n");
}

#[test]
fn appending_at_the_end_of_an_empty_note() {
    let mut m = model("");
    m.activate_at_end();
    assert!(m.active().is_some());
    set(&mut m, "# Title");
    m.commit();
    assert_eq!(m.current_text(), "# Title\n");
    assert_eq!(kinds(&m), vec![Heading]);
}

#[test]
fn current_text_includes_the_block_being_typed() {
    let mut m = model("One\n");
    activate(&mut m, 0, 3);
    set(&mut m, "One more");
    assert_eq!(m.current_text(), "One more\n");
    assert_eq!(m.doc(), "One\n", "doc only changes on commit");
}

#[test]
fn backspace_at_the_start_after_a_formula_removes_the_blank_line_and_lands_on_the_formula() {
    let mut m = model("$$\nx\n$$\n\n\nText\n");
    assert_eq!(kinds(&m), vec![Math, Empty, Paragraph]);
    activate(&mut m, 2, 0);
    m.join_with_previous();
    assert_eq!(m.doc(), "$$\nx\n$$\n\nText\n");
    assert_eq!(text(&m), "Text");
    assert_eq!(active(&m).selection.0, 0);
    m.join_with_previous();
    assert_eq!(m.doc(), "$$\nx\n$$\n\nText\n");
    assert_eq!(active(&m).kind, Math);
    assert_eq!(active(&m).selection.0, "$$\nx\n$$".len());
}

#[test]
fn backspace_at_the_start_of_a_paragraph_joins_it_to_the_list_above() {
    let mut m = model("- a\n- b\n\ntext\n");
    activate(&mut m, 1, 0);
    m.join_with_previous();
    assert_eq!(m.doc(), "- a\n- btext\n");
    assert_eq!(active(&m).kind, List);
    assert_eq!(active(&m).selection.0, "- a\n- b".len());
}

#[test]
fn backspace_at_the_start_of_an_empty_line_after_a_list_still_removes_the_line() {
    let mut m = model("- a\n\n\ntext\n");
    activate(&mut m, 1, 0);
    m.join_with_previous();
    assert_eq!(m.doc(), "- a\n\ntext\n");
    assert_eq!(active(&m).kind, List);
}

#[test]
fn backspace_at_the_start_of_the_first_block_does_nothing() {
    let mut m = model("One\n\nTwo\n");
    activate(&mut m, 0, 0);
    m.join_with_previous();
    assert_eq!(m.doc(), "One\n\nTwo\n");
    assert_eq!(active(&m).index, 0);
}

#[test]
fn enter_at_the_end_of_a_heading_directly_above_text_opens_a_line_right_below_it() {
    let mut m = model("# Title\nText\n\nMore\n");
    assert_eq!(kinds(&m), vec![Heading, Paragraph, Paragraph]);
    activate(&mut m, 0, 7);
    m.split_active(7);
    assert_eq!(active(&m).index, 1, "the cursor stays below the heading, not at the end of the note");
    assert_eq!(active(&m).kind, Empty);
    set(&mut m, "Mid");
    m.commit();
    assert_eq!(m.doc(), "# Title\n\nMid\n\nText\n\nMore\n");
}

#[test]
fn enter_at_the_end_of_a_paragraph_directly_above_a_code_block() {
    let mut m = model("Intro\n```\ncode\n```\n\nEnd\n");
    assert_eq!(m.blocks()[1].kind, Code);
    activate(&mut m, 0, 5);
    m.split_active(5);
    assert_eq!(active(&m).index, 1);
    assert_eq!(active(&m).kind, Empty);
    assert_eq!(m.blocks()[2].kind, Code);
}

#[test]
fn enter_at_the_start_of_text_directly_below_a_heading_opens_a_line_above_it() {
    let mut m = model("# Title\nText\n");
    activate(&mut m, 1, 0);
    m.split_active(0);
    assert_eq!(kinds(&m), vec![Heading, Empty, Paragraph]);
    assert_eq!(text(&m), "Text");
    assert_eq!(active(&m).selection.0, 0);
}

#[test]
fn enter_at_the_start_keeps_what_was_typed_in_the_block() {
    let mut m = model("One\n\nTwo\n");
    type_in(&mut m, 1, "Changed", false);
    m.split_active(0);
    assert_eq!(m.current_text(), "One\n\n\nChanged\n");
}

#[test]
fn enter_at_the_end_of_the_last_block_goes_to_the_line_below_it() {
    let mut m = model("One\n\nTwo\n");
    activate(&mut m, 1, 3);
    m.split_active(3);
    assert!(active(&m).at_end);
    set(&mut m, "Three");
    m.commit();
    assert_eq!(m.current_text(), "One\n\nTwo\n\nThree\n");
}

#[test]
fn enter_after_the_closing_fence_continues_below_the_code_block() {
    let mut m = model("```\ncode\n```\n\nAfter\n");
    activate(&mut m, 0, "```\ncode\n```".len());
    m.exit_active();
    assert_eq!(active(&m).kind, Empty);
    assert_eq!(active(&m).index, 1);
    set(&mut m, "Between");
    m.commit();
    assert_eq!(m.doc(), "```\ncode\n```\n\nBetween\n\nAfter\n");
}

#[test]
fn enter_after_the_closing_fence_of_the_last_block_starts_a_new_line_at_the_end() {
    let mut m = model("```\ncode\n```\n");
    activate(&mut m, 0, "```\ncode\n```".len());
    m.exit_active();
    assert!(active(&m).at_end);
    set(&mut m, "After");
    m.commit();
    assert_eq!(m.current_text(), "```\ncode\n```\n\nAfter\n");
}

#[test]
fn enter_after_typing_a_fence_opens_the_code_block_with_its_closing_fence() {
    let mut m = model("One\n\nTwo\n");
    activate(&mut m, 0, 3);
    m.split_active(3);
    set(&mut m, "```kotlin");
    let n = text(&m).len();
    m.split_active(n);
    assert_eq!(m.doc(), "One\n\n```kotlin\n\n```\n\nTwo\n");
    assert_eq!(active(&m).kind, Code);
    assert_eq!(active(&m).selection.0, "```kotlin\n".len(), "cursor on the line inside the fences");
    assert_eq!(m.blocks().last().unwrap().kind, Paragraph);
}

#[test]
fn enter_after_a_fence_in_a_paragraph_opens_the_code_block() {
    let mut m = model("Two\n");
    type_in(&mut m, 0, "```", true);
    m.split_active(3);
    assert_eq!(m.doc(), "```\n\n```\n");
    assert_eq!(active(&m).kind, Code);
    assert_eq!(active(&m).selection.0, 4);
}

#[test]
fn a_fence_left_open_is_closed_so_it_cannot_swallow_the_note() {
    let mut m = model("One\n\nTwo\n");
    type_in(&mut m, 0, "```", true);
    m.commit();
    assert_eq!(m.doc(), "```\n```\n\nTwo\n");
    assert_eq!(kinds(&m), vec![Code, Paragraph]);
}

const SAMPLES: &[&str] = &[
    "---\ntitle: x\n---\n\n# Title\nText right below\n\n\n\nAfter blank lines\n",
    "* star bullets\n* second\n\n__bold__ and *it*\n\n1) one\n2) two\n",
    "Para  \nwith hard break\n\n```kotlin\nval a = 1\n\n\nval b = 2\n```\n| a | b |\n|---|---|\n| 1 | 2 |\n",
    "$$\nx^2\n$$\n\n> quote\n> more\n\n> [!NOTE]\n> alert\n\n---\n\n![img](a.assets/p.png)\n",
    "\n\nStarts with blank lines\n   \nand spaces\n\tIndented with tab\n",
    "Windows\r\nline endings\r\n\r\nSecond\r\n",
];

#[test]
fn opening_and_committing_every_block_without_edits_leaves_the_text_byte_identical() {
    for t in SAMPLES {
        let mut m = model(t);
        assert_eq!(&m.current_text(), t);
        for i in 0..m.blocks().len() {
            activate(&mut m, i, 0);
            m.commit();
            assert_eq!(&m.doc(), t, "block {i} of {t:?}");
        }
        assert!(!m.can_undo());
    }
}

#[test]
fn an_edit_changes_only_the_edited_block() {
    let t = SAMPLES[2];
    let mut m = model(t);
    let code = first(&m, Code);
    let src = m.blocks()[code].source.replace("val b = 2", "val b = 3");
    type_in(&mut m, code, &src, true);
    m.commit();
    assert_eq!(m.doc(), t.replace("val b = 2", "val b = 3"));
}

#[test]
fn an_untouched_note_is_returned_exactly_as_loaded_whatever_its_end() {
    for t in ["No final newline", "Blank lines at the end\n\n\n", "- item\n\n  \n"] {
        let mut m = model(t);
        for i in 0..m.blocks().len() {
            activate(&mut m, i, 0);
            m.commit();
        }
        m.activate_at_end();
        m.commit();
        assert_eq!(m.current_text(), t);
    }
}

#[test]
fn an_edited_note_is_saved_with_one_final_newline_and_no_blank_lines_at_the_end() {
    let mut m = model("One\n\n\n");
    type_in(&mut m, 0, "Uno", true);
    assert_eq!(m.current_text(), "Uno\n");
    let mut n = model("No final newline");
    type_in(&mut n, 0, "Edited", true);
    assert_eq!(n.current_text(), "Edited\n");
}

#[test]
fn whitespace_in_blank_lines_stays_as_it_is() {
    let mut m = model("A\n \nB\n\n\t\nC\n");
    assert_eq!(kinds(&m), vec![Paragraph, Paragraph, Empty, Paragraph]);
    activate(&mut m, 0, 1);
    m.split_active(1);
    assert_eq!(m.doc(), "A\n \n\nB\n\n\t\nC\n");
    let tab = m.blocks().iter().position(|b| b.source == "\t").unwrap();
    activate(&mut m, tab, 0);
    m.split_active(0);
    assert_eq!(m.doc(), "A\n \n\nB\n\n\t\n\nC\n");
}

#[test]
fn blocks_keep_their_identity_when_others_are_edited() {
    let mut m = model("Intro\n\n![img](a.png)\n\nText\n");
    let ids: Vec<u64> = m.blocks().iter().map(|b| b.id).collect();
    activate(&mut m, 0, 5);
    m.split_active(5);
    set(&mut m, "New");
    m.commit();
    let sources: Vec<&str> = m.blocks().iter().map(|b| b.source.as_str()).collect();
    assert_eq!(sources, vec!["Intro", "New", "![img](a.png)", "Text"]);
    assert_eq!(ids[0], m.blocks()[0].id);
    assert_eq!(ids[1], m.blocks()[2].id, "the image below keeps its widget, so it is not reloaded");
    assert_eq!(ids[2], m.blocks()[3].id);
}

#[test]
fn removing_a_block_between_two_others_keeps_them_apart() {
    let mut m = model("Para\n# Heading\n\nMore\n");
    assert_eq!(kinds(&m), vec![Paragraph, Heading, Paragraph]);
    type_in(&mut m, 1, "", true);
    m.delete_empty_active();
    assert_eq!(m.doc(), "Para\n\nMore\n");
    let sources: Vec<&str> = m.blocks().iter().map(|b| b.source.as_str()).collect();
    assert_eq!(sources, vec!["Para", "More"], "not merged into one paragraph");
    assert_eq!(text(&m), "Para");
}

#[test]
fn backspace_at_the_start_of_text_typed_at_the_end_joins_it_to_the_last_paragraph() {
    let mut m = model("One\n");
    m.activate_at_end();
    m.set_active_text("Two", (0, 0));
    m.join_with_previous();
    assert_eq!(m.current_text(), "OneTwo\n");
    assert_eq!(active(&m).selection.0, 3);
}

#[test]
fn clicking_a_block_after_an_edit_above_still_opens_that_block() {
    let mut m = model("One\n\nTwo\n\n- [ ] Three\n");
    let three = m.blocks()[2].id;
    activate(&mut m, 0, 3);
    m.split_active(3);
    m.toggle_checkbox(three, 2);
    assert_eq!(m.blocks().iter().find(|b| b.id == three).unwrap().source, "- [x] Three");
    m.activate(three, 0);
    assert_eq!(text(&m), "- [x] Three");
}

#[test]
fn enter_continues_lists_and_quotes() {
    assert_eq!(enter_action(List, "- a", 3), EnterAction::Continue("- ".into()));
    assert_eq!(enter_action(List, "1. a\n2. b", 9), EnterAction::Continue("3. ".into()));
    assert_eq!(enter_action(List, "- a\n  - [x] b", 13), EnterAction::Continue("  - [ ] ".into()));
    assert_eq!(enter_action(List, "- a\n- ", 6), EnterAction::LeaveList(4, 6));
    assert_eq!(enter_action(Quote, "> a", 3), EnterAction::Continue("> ".into()));
    assert_eq!(enter_action(Heading, "# a", 3), EnterAction::Split);
}

#[test]
fn enter_leaves_a_code_block_only_after_its_closing_fence() {
    let code = "```\ncode\n```";
    assert_eq!(enter_action(Code, code, code.len()), EnterAction::Exit);
    assert_eq!(enter_action(Code, code, 8), EnterAction::Newline);
    assert_eq!(enter_action(Code, "```\ncode", 8), EnterAction::Newline, "not closed yet");
    assert_eq!(enter_action(Math, "$$\nx\n$$", 7), EnterAction::Exit);
}

/// A clock the test moves by hand.
fn clocked(t: &str) -> (Document, Rc<Cell<u64>>) {
    let now = Rc::new(Cell::new(0));
    let n = now.clone();
    (Document::with_clock(t, Box::new(move || n.get())), now)
}

fn append(m: &mut Document, s: &str) {
    let t = text(m) + s;
    set(m, &t);
    m.on_typed();
}

#[test]
fn typing_undoes_in_groups_and_structural_edits_are_separate_steps() {
    let (mut m, now) = clocked("One\n\nTwo\n");
    activate(&mut m, 0, 3);
    for c in ["a", "b", "c"] {
        append(&mut m, c);
        now.set(now.get() + 100);
    }
    now.set(now.get() + 5_000);
    append(&mut m, "d");
    let n = text(&m).len();
    m.split_active(n);
    assert_eq!(m.doc(), "Oneabcd\n\n\nTwo\n");
    assert!(m.can_undo());

    m.undo();
    assert_eq!(m.current_text(), "Oneabcd\n\nTwo\n");
    m.undo();
    assert_eq!(m.current_text(), "Oneabc\n\nTwo\n");
    assert_eq!(active(&m).selection.0, 6, "cursor sits where the text differs");
    m.undo();
    assert_eq!(m.current_text(), "One\n\nTwo\n");
    assert!(!m.can_undo());
    assert!(m.can_redo());

    m.redo();
    assert_eq!(m.current_text(), "Oneabc\n\nTwo\n");
    m.redo();
    m.redo();
    assert_eq!(m.current_text(), "Oneabcd\n\n\nTwo\n");
    assert!(!m.can_redo());
}

#[test]
fn a_new_edit_after_undo_drops_the_redo_history() {
    let mut m = model("One\n");
    toggle(&mut m, 0, 0); // not a checkbox: nothing happens
    activate(&mut m, 0, 3);
    append(&mut m, "!");
    m.undo();
    assert!(m.can_redo());
    activate(&mut m, 0, 0);
    let t = format!("?{}", text(&m));
    m.set_active_text(&t, (1, 1));
    m.on_typed();
    assert!(!m.can_redo());
    assert_eq!(m.current_text(), "?One\n");
}

#[test]
fn checkbox_toggles_are_undoable_and_load_resets_the_history() {
    let mut m = model("- [ ] a\n");
    toggle(&mut m, 0, 2);
    assert_eq!(m.doc(), "- [x] a\n");
    m.undo();
    assert_eq!(m.doc(), "- [ ] a\n");
    m.load("fresh\n");
    assert!(!m.can_undo() && !m.can_redo());
}

#[test]
fn a_new_note_opens_with_its_title_selected_so_typing_replaces_it() {
    let mut m = model("# New Note\n");
    assert!(m.select_title());
    let a = active(&m).clone();
    assert_eq!(a.index, 0);
    assert_eq!(&a.text[a.selection.0..a.selection.1], "New Note");
    assert_eq!(m.current_text(), "# New Note\n", "untouched until typed");
    let mut t = a.text.clone();
    t.replace_range(a.selection.0..a.selection.1, "Groceries");
    m.set_active_text(&t, (t.len(), t.len()));
    m.commit();
    assert_eq!(m.doc(), "# Groceries\n");
}

#[test]
fn only_a_leading_one_line_h1_is_selected_as_title() {
    let mut shared = model("\n# Shared Note\n\nhttps://example.com\n");
    assert!(shared.select_title());
    let a = active(&shared).clone();
    assert_eq!(a.kind, Heading);
    assert_eq!(&a.text[a.selection.0..a.selection.1], "Shared Note");
    for t in ["Plain text\n", "## Section\n", "Intro\n\n# Later\n", ""] {
        let mut m = model(t);
        assert!(!m.select_title(), "{t:?}");
        assert!(m.active().is_none(), "{t:?}");
    }
}

#[test]
fn changes_are_reported_once() {
    let mut m = model("One\n");
    assert!(!m.take_changed());
    activate(&mut m, 0, 3);
    append(&mut m, "!");
    assert!(m.take_changed());
    assert!(!m.take_changed());
    m.commit();
    assert!(m.take_changed(), "the commit adopts the edit");
}

// ---- clicking into a rendered block ---------------------------------------------------------

#[test]
fn a_click_in_the_rendered_text_lands_on_the_same_letter_in_the_source() {
    let src = "Some **bold** and [a link](http://x) here";
    let shown = "Some bold and a link here";
    let at = |c: &str| locate(src, shown, shown.find(c).unwrap());
    assert_eq!(at("bold"), src.find("bold").unwrap());
    assert_eq!(at("link"), src.find("link").unwrap());
    assert_eq!(at("here"), src.find("here").unwrap());
    assert_eq!(locate(src, shown, shown.len()), src.len(), "after the last letter: the end");
}

#[test]
fn a_click_in_a_list_item_finds_that_item_not_an_earlier_one() {
    let src = "- one two\n- two\n- [ ] three two";
    assert_eq!(locate(src, "two", 0), src.find("- two").unwrap() + 2);
    assert_eq!(locate(src, "three two", 6), src.rfind("two").unwrap());
}

#[test]
fn a_click_on_a_space_lands_after_the_word_before_it() {
    let src = "# Hello  world";
    let shown = "Hello  world";
    assert_eq!(locate(src, shown, 6), src.find("o ").unwrap() + 1);
    assert_eq!(locate(src, shown, 0), 2, "the first letter, after the hashes");
}

#[test]
fn a_click_handles_letters_beyond_ascii() {
    let src = "**Université** Paris";
    let shown = "Université Paris";
    assert_eq!(locate(src, shown, shown.find("Paris").unwrap()), src.find("Paris").unwrap());
    assert_eq!(locate(src, shown, shown.find('é').unwrap()), src.find('é').unwrap());
}

// ---- random editing sessions ----------------------------------------------------------------

/// A small deterministic generator, so the fuzz test needs no crate.
struct Rng(u64);

impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.next(items.len())]
    }
}

const PIECES: &[&str] = &[
    "# Title",
    "## Sub heading",
    "Some text",
    "more *text* here",
    "Para\nwith two lines",
    "  indented text",
    "- a\n- b",
    "1. one\n2. two",
    "- [ ] todo\n- [x] done",
    "- loose\n\n- list",
    "```\ncode\n```",
    "```kt\nval x = 1\n\nval y = 2\n```",
    "```\nunclosed fence",
    "$$\nx^2\n$$",
    "> quote\n> more",
    "> [!NOTE]\n> alert",
    "![img](a.png)",
    "| a | b |\n|---|---|\n| 1 | 2 |",
    "---",
    "<div>\nhtml\n</div>",
    "text  ",
];
const GAPS: &[&str] = &["\n", "\n\n", "\n\n", "\n\n\n", "\n\n\n\n", "\n  \n", "\n\t\n\n"];
const SNIPPETS: &[&str] =
    &["x", "word ", "Ünïcödé", " ", "# ", "- ", "- [ ] ", "> ", "```", "~~~", "$$", "**", "[", "1. "];

fn random_note(r: &mut Rng) -> String {
    let mut s = String::new();
    if r.next(8) == 0 {
        s += "---\ntitle: t\n---\n";
    }
    if r.next(6) == 0 {
        s += "\n";
    }
    for i in 0..1 + r.next(7) {
        if i > 0 {
            s += r.pick(GAPS);
        }
        s += r.pick(PIECES);
    }
    s += r.pick(&["", "\n", "\n", "\n", "\n\n", "\n\n\n"]);
    s
}

/// The letters of `t`, which no Enter or join may lose.
fn letters(t: &str) -> String {
    t.chars().filter(|c| c.is_alphabetic()).collect()
}

/// A random character boundary of `t` at or after `from`, at most `max` characters further.
fn boundary(r: &mut Rng, t: &str, from: usize, max: usize) -> usize {
    let mut at = from;
    for _ in 0..r.next(max + 1) {
        match t[at..].chars().next() {
            Some(c) => at += c.len_utf8(),
            None => break,
        }
    }
    at
}

#[test]
fn random_editing_keeps_the_model_consistent_and_never_loses_text() {
    let mut r = Rng(20261019);
    for session in 0..600 {
        let note = random_note(&mut r);
        let mut m = Document::new(&note);
        let mut log = format!("session {session}, note {note:?}");
        assert_eq!(m.current_text(), note, "{log}");
        check(&m, &log);
        for _ in 0..30 {
            step(&mut m, &mut r, &mut log);
        }
    }
}

fn step(m: &mut Document, r: &mut Rng, log: &mut String) {
    let before = m.current_text();
    let mut keeps_text = true;
    let mut letter_dropped = String::new(); // leaving a list on an empty checked item drops its `[x]`
    let mut expect_line_below = None;
    let a = m.active().cloned();
    match r.next(12) {
        0 | 1 if !m.blocks().is_empty() => {
            let i = r.next(m.blocks().len());
            let offset = boundary(r, &m.blocks()[i].source.clone(), 0, m.blocks()[i].source.len());
            log.push_str(&format!("\n click block {i} at {offset}"));
            let id = m.blocks()[i].id;
            m.activate(id, offset);
        }
        2 => {
            log.push_str("\n click below");
            m.activate_at_end();
        }
        3 | 4 if a.is_some() => {
            let a = a.unwrap();
            let s = r.pick(SNIPPETS);
            log.push_str(&format!("\n type {s:?}"));
            let mut t = a.text.clone();
            t.replace_range(a.selection.0..a.selection.1, s);
            let c = a.selection.0 + s.len();
            m.set_active_text(&t, (c, c));
            m.on_typed();
            keeps_text = false;
        }
        5..=7 if a.is_some() => {
            let a = a.unwrap();
            let at = a.selection.0;
            let kind = if a.at_end { Paragraph } else { a.kind };
            let action = enter_action(kind, &a.text, at);
            log.push_str(&format!(
                "\n enter at {at} in {:?}{} {:?}: {action:?}",
                a.kind,
                if a.at_end { " (end)" } else { "" },
                a.text
            ));
            match action {
                EnterAction::Split => {
                    let last = a.index + 1 >= m.blocks().len();
                    let plain = matches!(a.kind, Paragraph | Heading)
                        && !a.at_end
                        && PLAIN.is_match(&a.text)
                        && is_blank(&a.text[at..]);
                    if plain && !last {
                        expect_line_below = Some(a.index + 1);
                    }
                    m.split_active(at);
                }
                EnterAction::LeaveList(s, e) => {
                    letter_dropped = letters(&a.text[s..e]);
                    m.leave_list_active(s, e);
                }
                EnterAction::Continue(prefix) => {
                    let mut t = a.text.clone();
                    t.insert_str(at, &format!("\n{prefix}"));
                    let c = at + 1 + prefix.len();
                    m.set_active_text(&t, (c, c));
                    m.on_typed();
                }
                EnterAction::Exit => m.exit_active(),
                EnterAction::Newline => {
                    let mut t = a.text.clone();
                    t.insert(at, '\n');
                    m.set_active_text(&t, (at + 1, at + 1));
                    m.on_typed();
                }
            }
        }
        8 if a.is_some() => {
            let a = a.unwrap();
            let (s, e) = a.selection;
            if s == e && s == 0 {
                log.push_str(&format!("\n backspace at the start of {:?} {:?}", a.kind, a.text));
                m.join_with_previous();
            } else {
                log.push_str("\n backspace in the text");
                let mut t = a.text.clone();
                let from = if s == e { a.text[..s].char_indices().last().map_or(0, |(i, _)| i) } else { s };
                t.replace_range(from..e, "");
                m.set_active_text(&t, (from, from));
                m.on_typed();
                keeps_text = false;
            }
        }
        9 => {
            log.push_str("\n done");
            m.commit();
        }
        10 => {
            keeps_text = false;
            match r.next(4) {
                0 => {
                    log.push_str("\n undo");
                    m.undo();
                }
                1 => {
                    log.push_str("\n redo");
                    m.redo();
                }
                2 => {
                    if let Some(i) =
                        m.blocks().iter().position(|b| b.source.contains("[ ]") || b.source.contains("[x]"))
                    {
                        log.push_str(&format!("\n toggle a checkbox in block {i}"));
                        let (id, at) = (m.blocks()[i].id, m.blocks()[i].source.find('[').unwrap());
                        m.toggle_checkbox(id, at);
                    }
                }
                _ => {
                    log.push_str("\n source mode and back");
                    m.commit();
                    let d = m.doc();
                    m.set_doc(&d);
                }
            }
        }
        11 if a.is_some() => {
            // Select a stretch of the field and type over it.
            let a = a.unwrap();
            let s = boundary(r, &a.text, 0, a.text.len());
            let e = boundary(r, &a.text, s, 3);
            log.push_str(&format!("\n replace {s}..{e}"));
            let mut t = a.text.clone();
            t.replace_range(s..e, "y");
            m.set_active_text(&t, (s + 1, s + 1));
            m.on_typed();
            keeps_text = false;
        }
        _ => {}
    }
    check(m, log);
    if keeps_text {
        let (b, n) = (letters(&before), letters(&m.current_text()));
        assert_eq!(b.chars().count() - letter_dropped.chars().count(), n.chars().count(), "lost text\n{log}");
        if letter_dropped.is_empty() {
            assert_eq!(b, n, "lost text\n{log}");
        }
    }
    if let Some(i) = expect_line_below {
        let now = m.active();
        assert!(now.is_some_and(|a| a.kind == Empty && a.index == i), "no empty line right below\n{log}");
    }
}

static PLAIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#{0,2} ?[\p{L} ]*\p{L}$").unwrap());

fn check(m: &Document, log: &str) {
    let parsed = md::parse(&m.doc());
    let same = parsed.len() == m.blocks().len() && parsed.iter().zip(m.blocks()).all(|(p, b)| p.same_as(b));
    assert!(
        same,
        "blocks are not what the text means\n{log}\n text {:?}\n blocks {:?}\n parsed {parsed:?}",
        m.doc(),
        m.blocks()
    );
    let mut ids: Vec<u64> = m.blocks().iter().map(|b| b.id).collect();
    assert!(!ids.contains(&0), "a block without id\n{log}");
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), m.blocks().len(), "ids not unique\n{log}");
    let Some(a) = m.active() else { return };
    if a.at_end {
        assert_eq!(a.index, m.blocks().len(), "new line not at the end\n{log}");
    } else {
        let b = m.blocks().get(a.index);
        assert!(b.is_some_and(|b| b.id == a.id && b.kind == a.kind), "active block out of sync\n{log}");
    }
}
