//! `‸` marks the cursor; two of them mark a selection.

use super::*;

fn read(marked: &str) -> (String, (usize, usize)) {
    let a = marked.find('‸').expect("a cursor");
    let rest = marked.replacen('‸', "", 1);
    let b = rest.find('‸').unwrap_or(a);
    (rest.replacen('‸', "", 1), (a, b))
}

fn run(marked: &str, f: impl Fn(&str, (usize, usize)) -> Edit) -> String {
    let (t, s) = read(marked);
    let e = f(&t, s);
    let (t, s) = (e.apply(&t), e.selection);
    if s.0 == s.1 {
        format!("{}‸{}", &t[..s.0], &t[s.0..])
    } else {
        format!("{}‸{}‸{}", &t[..s.0], &t[s.0..s.1], &t[s.1..])
    }
}

#[test]
fn bold_goes_on_and_off() {
    let bold = |m: &str| run(m, |t, s| toggle_inline(t, s, Inline::Bold));
    assert_eq!(bold("a ‸word‸ b"), "a **‸word‸** b");
    assert_eq!(bold("a **‸word‸** b"), "a ‸word‸ b");
    assert_eq!(bold("a wo‸rd b"), "a **wo‸rd** b", "the word at the cursor");
    assert_eq!(bold("a **wo‸rd** b"), "a wo‸rd b");
    assert_eq!(bold("a ‸"), "a **‸**");
    assert_eq!(bold("a **‸**"), "a ‸");
    assert_eq!(bold("a ‸word ‸b"), "a **‸word** ‸b", "not the space behind it");
    assert_eq!(bold("‸one\n\n- two‸"), "**‸one**\n\n- **two‸**", "each line on its own");
}

#[test]
fn other_styles() {
    assert_eq!(run("‸x‸", |t, s| toggle_inline(t, s, Inline::Italic)), "*‸x‸*");
    assert_eq!(run("**‸x‸**", |t, s| toggle_inline(t, s, Inline::Italic)), "***‸x‸***");
    assert_eq!(run("<u>‸x‸</u>", |t, s| toggle_inline(t, s, Inline::Underline)), "‸x‸");
    assert_eq!(run("`‸x‸`", |t, s| toggle_inline(t, s, Inline::Code)), "‸x‸");
    assert_eq!(run("$‸x‸$", |t, s| toggle_inline(t, s, Inline::Math)), "‸x‸");
    assert_eq!(run("‸a **b** *c* [d](e)‸", clear_format), "‸a b c d‸");
}

#[test]
fn links() {
    assert_eq!(run("see ‸this‸", |t, s| link(t, s, "")), "see [this](‸)");
    assert_eq!(run("see ‸this‸", |t, s| link(t, s, "http://x")), "see [this](http://x)‸");
    assert_eq!(run("see ‸", |t, s| link(t, s, "")), "see [‸]()");
}

#[test]
fn headings() {
    let h = |m: &str, n: u8| run(m, move |t, s| set_heading(t, s, n));
    assert_eq!(h("Ti‸tle", 2), "## Ti‸tle");
    assert_eq!(h("## Ti‸tle\n\nx", 3), "### Ti‸tle\n\nx");
    assert_eq!(h("## Ti‸tle", 0), "Ti‸tle");
    assert_eq!(h("Ti‸tle\n===\n\nx", 2), "## Ti‸tle\n\nx");
    assert_eq!(h("‸", 1), "# ‸");
    assert_eq!(h("- it‸em", 1), "- it‸em", "list items stay items");
    assert_eq!(run("## a‸", |t, s| shift_heading(t, s, -1)), "# a‸");
    assert_eq!(run("###### a‸", |t, s| shift_heading(t, s, 1)), "a‸");
}

#[test]
fn lists() {
    let l = |m: &str, k: ListKind| run(m, move |t, s| toggle_list(t, s, k));
    assert_eq!(l("a‸", ListKind::Bullet), "- a‸");
    assert_eq!(l("- a‸", ListKind::Bullet), "a‸");
    assert_eq!(l("- a‸", ListKind::Task), "- [ ] a‸");
    assert_eq!(l("- [x] a‸", ListKind::Number), "1. a‸");
    assert_eq!(l("‸a\n\nb‸", ListKind::Number), "1. ‸a\n\n2. b‸");
    assert_eq!(l("- a\n- b‸\n- c", ListKind::Bullet), "- a\n\nb‸\n\n- c");
    assert_eq!(l("## a‸", ListKind::Bullet), "- a‸");
    assert_eq!(l("‸", ListKind::Bullet), "- ‸");
}

#[test]
fn quotes() {
    assert_eq!(run("a‸\n\nb", toggle_quote), "> a‸\n\nb");
    assert_eq!(run("‸a\n\nb‸", toggle_quote), "> ‸a\n>\n> b‸");
    assert_eq!(run("> a‸\n> b", toggle_quote), "a‸\nb");
}

#[test]
fn blocks_are_inserted_apart_from_their_neighbours() {
    let hr = |m: &str| run(m, |t, s| insert_block(t, s.0, "---", 3));
    assert_eq!(hr("a‸\n\nb"), "a\n\n---‸\n\nb");
    assert_eq!(hr("a‸"), "a\n\n---‸");
    assert_eq!(hr("a\n\n‸\nb"), "a\n\n---‸\n\nb");
    assert_eq!(hr("a\n\n‸"), "a\n\n---‸");
    assert_eq!(hr("# a‸\nb"), "# a\n\n---‸\n\nb");
    assert_eq!(hr("‸"), "---‸");
    assert_eq!(run("a‸", code_block), "a\n\n```\n‸\n```");
    assert_eq!(run("x\n\n‸a\n\n```b‸", code_block), "x\n\n````\na\n\n```b‸\n````");
}

#[test]
fn the_language_of_a_code_block() {
    let set = |m: &str, l: &str| run(m, |t, s| set_language(t, s.0, l).unwrap());
    assert_eq!(set("```\nx‸\n```", "rust"), "```rust\nx‸\n```");
    assert_eq!(set("```js title=a\nx‸\n```", "ts"), "```ts title=a\nx‸\n```");
    assert_eq!(set("~~~ js\nx‸\n~~~", ""), "~~~\nx‸\n~~~");
    assert!(set_language("text", 1, "x").is_none());
}

#[test]
fn finding_ignores_case_and_special_characters() {
    assert_eq!(find_all("Über a.b über", "über", false), vec![(0, 5), (10, 15)]);
    assert_eq!(find_all("Über a.b über", "über", true), vec![(10, 15)]);
    assert_eq!(find_all("a.b axb", "a.b", false), vec![(0, 3)]);
    assert!(find_all("abc", "", false).is_empty());
}
