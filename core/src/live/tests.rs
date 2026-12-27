//! `‸` marks the cursor; two of them mark a selection.

use super::*;

fn read(marked: &str) -> (String, (usize, usize)) {
    let a = marked.find('‸').expect("a cursor");
    let rest = marked.replacen('‸', "", 1);
    let b = rest.find('‸').unwrap_or(a);
    (rest.replacen('‸', "", 1), (a, b))
}

fn show(text: &str, s: (usize, usize)) -> String {
    if s.0 == s.1 {
        format!("{}‸{}", &text[..s.0], &text[s.0..])
    } else {
        format!("{}‸{}‸{}", &text[..s.0], &text[s.0..s.1], &text[s.1..])
    }
}

fn after(text: &str, e: &Edit) -> String {
    show(&e.apply(text), e.selection)
}

fn enters(marked: &str) -> String {
    let (t, s) = read(marked);
    after(&t, &enter(&t, s))
}

fn soft(marked: &str) -> String {
    let (t, s) = read(marked);
    after(&t, &soft_break(&t, s))
}

/// Backspace, doing what the text view does when there is no special rule.
fn back(marked: &str) -> String {
    let (t, s) = read(marked);
    match backspace(&t, s.0) {
        Some(e) => after(&t, &e),
        None => {
            let n = t[..s.0].chars().next_back().map_or(0, char::len_utf8);
            after(&t, &Edit::replace(s.0 - n, s.0, "", s.0 - n))
        }
    }
}

fn del(marked: &str) -> String {
    let (t, s) = read(marked);
    match delete_forward(&t, s.0) {
        Some(e) => after(&t, &e),
        None => {
            let n = t[s.0..].chars().next().map_or(0, char::len_utf8);
            after(&t, &Edit::replace(s.0, s.0 + n, "", s.0))
        }
    }
}

fn cut(marked: &str) -> String {
    let (t, s) = read(marked);
    after(&t, &delete_selection(&t, s))
}

fn types(marked: &str, c: char) -> Option<String> {
    let (t, s) = read(marked);
    typed(&t, s, c).map(|e| after(&t, &e))
}

#[test]
fn enter_splits_paragraphs_and_headings() {
    assert_eq!(enters("One two‸"), "One two\n\n‸");
    assert_eq!(enters("One‸ two"), "One\n\n‸two");
    assert_eq!(enters("One\n\n‸Two"), "One\n\n\n‸Two");
    assert_eq!(enters("One‸\n\nTwo"), "One\n\n‸\nTwo");
    assert_eq!(enters("One\n\n‸"), "One\n\n\n‸");
    assert_eq!(enters("# Title‸"), "# Title\n\n‸");
    assert_eq!(enters("# Ti‸tle\n\nText"), "# Ti\n\n‸tle\n\nText");
    assert_eq!(enters("‸"), "\n‸");
    assert_eq!(enters("a ‸b‸ c"), "a\n\n‸c");
}

#[test]
fn enter_continues_lists_and_quotes() {
    assert_eq!(enters("- a‸"), "- a\n- ‸");
    assert_eq!(enters("9. a‸\n10. b"), "9. a\n10. ‸\n10. b");
    assert_eq!(enters("- [x] a‸"), "- [x] a\n- [ ] ‸");
    assert_eq!(enters("- a\n  - b‸c"), "- a\n  - b\n  - ‸c");
    assert_eq!(enters("- ‸a"), "- \n- ‸a", "at the start the empty item goes above");
    assert_eq!(enters("> a‸"), "> a\n> ‸");
    assert_eq!(enters("> - a‸"), "> - a\n> - ‸");
    assert_eq!(enters("> [!NOTE]\n> a‸"), "> [!NOTE]\n> a\n> ‸");
}

#[test]
fn enter_on_an_empty_item_or_quote_line_leaves() {
    assert_eq!(enters("- a\n- ‸"), "- a\n\n‸");
    assert_eq!(enters("- a\n- ‸\n- b"), "- a\n\n‸\n- b");
    assert_eq!(enters("- ‸"), "‸");
    assert_eq!(enters("- a\n  - ‸"), "- a\n- ‸", "one level at a time");
    assert_eq!(enters("> a\n> ‸"), "> a\n\n‸");
    assert_eq!(enters("> a\n> ‸\n\nText"), "> a\n\n‸\nText");
}

#[test]
fn enter_opens_code_formulas_and_tables() {
    assert_eq!(enters("```rust‸"), "```rust\n‸\n```");
    assert_eq!(enters("a\n\n```‸\n\nText below"), "a\n\n```\n‸\n```\n\nText below", "what is below stays outside");
    assert_eq!(enters("$$‸"), "$$\n‸\n$$");
    assert_eq!(enters("$$‸\n\ntext\n\n$$\nx\n$$"), "$$\n‸\n$$\n\ntext\n\n$$\nx\n$$");
    assert_eq!(enters("| a | b |‸\n\nx"), "| a   | b   |\n| --- | --- |\n‸|     |     |\n\nx");
    assert_eq!(enters("```\n  let a;‸\n```"), "```\n  let a;\n  ‸\n```", "code keeps its indentation");
    assert_eq!(enters("---‸"), "---\n\n‸");
}

#[test]
fn a_fence_being_typed_does_not_swallow_the_note() {
    let (t, s) = read("a\n\n```‸\n\n# Below\n\n- x");
    let kinds: Vec<_> = pieces(&t, Some(s.0)).iter().map(|p| p.block.kind).collect();
    use BlockKind::*;
    assert_eq!(kinds, vec![Paragraph, Paragraph, Heading, List]);
    for text in ["a\n\n```\n\n# B\n\n\n- x", "```\nx", "$$\n\n$$\nx\n$$", "```"] {
        for cursor in 0..=text.len() {
            let ps = pieces(text, Some(cursor));
            for p in &ps {
                assert_eq!(&text[p.start..p.end()], p.block.source, "{text:?} at {cursor}");
            }
        }
    }
}

#[test]
fn soft_breaks_stay_in_the_block() {
    assert_eq!(soft("One‸ two"), "One\n‸ two");
    assert_eq!(soft("- a‸"), "- a\n  ‸");
    assert_eq!(soft("12. a‸"), "12. a\n    ‸");
    assert_eq!(soft("- [ ] a‸"), "- [ ] a\n  ‸");
    assert_eq!(soft("> a‸"), "> a\n> ‸");
    assert_eq!(soft("# T‸"), "# T\n\n‸");
}

#[test]
fn backspace_takes_the_hidden_syntax_away_first() {
    assert_eq!(back("## ‸Title"), "‸Title");
    assert_eq!(back("a\n\n## ‸Title"), "a\n\n‸Title");
    assert_eq!(back("- ‸a"), "‸a");
    assert_eq!(back("- a\n- ‸b\n- c"), "- a\n\n‸b\n\n- c");
    assert_eq!(back("- a\n- [ ] ‸b"), "- a\n\n‸b");
    assert_eq!(back("- a\n  - ‸b"), "- a\n- ‸b");
    assert_eq!(back("- a\n- ‸"), "- a\n\n‸");
    assert_eq!(back("> ‸a\n> b"), "‸a\n\n> b");
    assert_eq!(back("> a\n> ‸b"), "> a‸b");
    assert_eq!(back("> [!TIP]\n> ‸b"), "> ‸b");
}

#[test]
fn backspace_joins_blocks_like_the_phone() {
    assert_eq!(back("One\n\n‸Two"), "One‸Two");
    assert_eq!(back("- a\n\n‸b"), "- a‸b");
    assert_eq!(back("# One\n\n‸Two\n\nThree"), "# One‸Two\n\nThree");
    assert_eq!(back("One\n\n\n‸Two"), "One\n\n‸Two");
    assert_eq!(back("One\n\n‸"), "One‸");
    assert_eq!(back("One\n\n\n‸"), "One\n\n‸");
    assert_eq!(back("‸One"), "‸One");
    assert_eq!(back("One\n‸two"), "One‸two", "a line break in a paragraph");
    assert_eq!(back("ab‸"), "a‸");
    assert_eq!(back("(‸)"), "‸");
    assert_eq!(back("```\nx\n```\n\n‸b"), "```\nx\n```‸\n\nb");
}

#[test]
fn backspace_in_code_never_breaks_the_fences() {
    assert_eq!(back("```\n‸x\n```"), "```\n‸x\n```");
    assert_eq!(back("```\nx\n‸y\n```"), "```\nx‸y\n```");
    assert_eq!(back("a\n\n```\n‸\n```\n\nb"), "a\n\n‸\nb");
    assert_eq!(back("$$\n‸\n$$"), "‸");
}

#[test]
fn delete_brings_up_what_is_below_without_its_syntax() {
    assert_eq!(del("One‸\n\nTwo"), "One‸Two");
    assert_eq!(del("One‸\n\n## Two"), "One‸Two");
    assert_eq!(del("- a‸\n- b"), "- a‸b");
    assert_eq!(del("- a‸\n\n- b"), "- a‸b");
    assert_eq!(del("> a‸\n> b"), "> a‸b");
    assert_eq!(del("One‸\n\n```\nx\n```"), "One‸\n\n```\nx\n```");
    assert_eq!(del("```\nx‸\n```\n\na"), "```\nx‸\n```\n\na");
    assert_eq!(del("One\n\n‸\nTwo"), "One\n\n‸Two");
    assert_eq!(del("One‸\n\n"), "One‸");
    assert_eq!(del("a‸b"), "a‸");
    assert_eq!(del("a‸"), "a‸");
}

#[test]
fn deleting_across_code_keeps_it_closed() {
    assert_eq!(cut("a ‸b\n\nc‸ d"), "a ‸ d");
    assert_eq!(cut("```\nab‸c\n```\n\nte‸xt"), "```\nab‸\n```\n\nxt");
    assert_eq!(cut("te‸xt\n\n```rs\na‸b\nc\n```"), "te‸\n\n```rs\nb\nc\n```");
    assert_eq!(cut("‸x\n\n```rs\na‸b\n```"), "‸```rs\nb\n```");
    assert_eq!(cut("te‸xt\n\n```\nab\n‸```\n\nend"), "te‸\n\nend");
    assert_eq!(cut("```\na‸b\n```\n\nx\n\n~~~\nc‸d\n~~~"), "```\na‸\n```\n\n~~~\nd\n~~~");
    assert_eq!(cut("```\na‸b‸\n```"), "```\na‸\n```");
}

#[test]
fn tab_moves_items_in_and_out() {
    let tab = |m: &str| {
        let (t, s) = read(m);
        indent(&t, s).map(|e| after(&t, &e))
    };
    let untab = |m: &str| {
        let (t, s) = read(m);
        outdent(&t, s).map(|e| after(&t, &e))
    };
    assert_eq!(tab("- a\n- b‸").as_deref(), Some("- a\n  - b‸"));
    assert_eq!(tab("1. a\n2. b‸").as_deref(), Some("1. a\n   2. b‸"));
    assert_eq!(tab("- a‸"), None, "nothing to move into");
    assert_eq!(tab("text‸"), None);
    assert_eq!(tab("- a\n- b‸\n  - c\n- d").as_deref(), Some("- a\n  - b‸\n    - c\n- d"));
    assert_eq!(tab("- a\n- ‸b\n- c‸").as_deref(), Some("- a\n  - ‸b\n  - c‸"));
    assert_eq!(tab("> - a\n> - b‸").as_deref(), Some("> - a\n>   - b‸"));
    assert_eq!(untab("- a\n  - b‸\n    - c").as_deref(), Some("- a\n- b‸\n  - c"));
    assert_eq!(untab("- a‸"), None);
}

#[test]
fn pairs_are_typed_whole() {
    assert_eq!(types("a ‸", '(').as_deref(), Some("a (‸)"));
    assert_eq!(types("a (‸)", ')').as_deref(), Some("a ()‸"));
    assert_eq!(types("a ‸word‸", '*').as_deref(), Some("a *‸word‸*"));
    assert_eq!(types("a ‸word‸", '`').as_deref(), Some("a `‸word‸`"));
    assert_eq!(types("a ‸", '*'), None);
    assert_eq!(types("don‸", '"'), None);
    assert_eq!(types("‸word", '('), None);
    assert_eq!(types("‸", '`'), None, "the start of a code fence");
    assert_eq!(types("- ‸", '['), None, "the start of a task");
    assert_eq!(types("```\n‸x‸\n```", '*'), None);
}

#[test]
fn text_typed_on_an_empty_line_stays_apart() {
    let (t, s) = read("One\n\nx‸\nTwo");
    assert_eq!(after(&t, &separate_below(&t, s.0).unwrap()), "One\n\nx‸\n\nTwo");
    let (t, s) = read("One\n\nx‸\n\nTwo");
    assert_eq!(separate_below(&t, s.0), None);
    let (t, s) = read("```\nx‸\n```");
    assert_eq!(separate_below(&t, s.0), None, "not in code");
}

#[test]
fn the_cursor_never_rests_on_hidden_syntax() {
    let rest = |m: &str, left: bool, up: bool| {
        let (t, s) = read(m);
        let at = rest_place(&t, s.0, left, up);
        show(&t, (at, at))
    };
    assert_eq!(rest("a\n\n#‸# T", false, false), "a\n\n## ‸T");
    assert_eq!(rest("a\n\n#‸# T", true, false), "a‸\n\n## T", "going left it goes on to the line above");
    assert_eq!(rest("‸# T", true, false), "# ‸T", "unless there is none");
    assert_eq!(rest("a\n‸\nb", false, false), "a\n\n‸b");
    assert_eq!(rest("a\n‸\nb", false, true), "a‸\n\nb");
    assert_eq!(rest("a\n\n`‸``\nx\n```", false, false), "a\n\n```\n‸x\n```");
    assert_eq!(rest("```\nx\n`‸``\n\nb", true, false), "```\nx‸\n```\n\nb");
    assert_eq!(rest("```\nx\n`‸``\n\nb", false, false), "```\nx\n```\n\n‸b");
    assert_eq!(rest("- a\n‸\n- b", false, false), "- a\n\n- ‸b");
    assert_eq!(rest("a\n\n‸", false, false), "a\n\n‸");
    assert_eq!(rest("te‸xt", true, true), "te‸xt");
}

#[test]
fn tasks_toggle() {
    let t = "- [ ] a";
    assert_eq!(toggle_task(t, 2).unwrap().apply(t), "- [x] a");
    assert_eq!(toggle_task("- [X] a", 2).unwrap().apply("- [X] a"), "- [ ] a");
    assert_eq!(toggle_task(t, 0), None);
}

/// Random keys on random notes: offsets stay valid, no text is lost by Enter, and nothing panics.
#[test]
fn random_editing_sessions_keep_the_note_sound() {
    let mut seed = 0x2545F491u64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n.max(1) as u64) as usize
    };
    let bits = [
        "# Head",
        "text ü 🐦",
        "- a",
        "  - b",
        "- [ ] t",
        "> q",
        "> > r",
        "```rs",
        "```",
        "$$",
        "x^2",
        "",
        "",
        "| a | b |",
        "|---|---|",
        "| 1 | 2 |",
        "---",
        "1. n",
        "2. m",
        "**b** *i*",
        "> [!NOTE]",
        "~~~",
        "    code",
        "\ttab",
        "<b>",
        "![p](q.png)",
        "-",
        "#",
        "===",
    ];
    let words = |t: &str| t.chars().filter(|c| c.is_alphabetic()).collect::<String>();
    for _ in 0..4000 {
        let mut text = (0..next(9)).map(|_| bits[next(bits.len())]).collect::<Vec<_>>().join("\n");
        let mut cursor = 0;
        for _ in 0..6 {
            let mut at = floor(&text, next(text.len() + 1));
            if next(3) == 0 {
                at = cursor;
            }
            let other = floor(&text, next(text.len() + 1));
            let s = (at.min(other), at.max(other));
            let before = text.clone();
            let edit = match next(9) {
                0 | 1 => Some(enter(&text, (at, at))),
                2 => backspace(&text, at),
                3 => delete_forward(&text, at),
                4 => Some(delete_selection(&text, s)),
                5 => indent(&text, s),
                6 => outdent(&text, s),
                7 => Some(soft_break(&text, (at, at))),
                _ => typed(&text, s, ['(', '*', '`', '"'][next(4)]),
            };
            let Some(e) = edit else { continue };
            assert!(e.start <= e.end && text.get(e.start..e.end).is_some(), "{before:?} {e:?}");
            text = e.apply(&text);
            assert!(text.get(e.selection.0..e.selection.1).is_some(), "{before:?} {e:?}");
            cursor = e.selection.0;
            for p in pieces(&text, Some(cursor)) {
                assert_eq!(&text[p.start..p.end()], p.block.source, "{before:?} → {text:?}");
            }
        }
        let (a, b) = (enter(&text, (cursor, cursor)).apply(&text), soft_break(&text, (cursor, cursor)).apply(&text));
        assert_eq!(words(&a), words(&text), "Enter in {text:?} at {cursor}");
        assert_eq!(words(&b), words(&text), "Shift+Enter in {text:?} at {cursor}");
    }
}
