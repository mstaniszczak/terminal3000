//! Links as they arrive from a program through the pseudoconsole: the console
//! host has to pass the hyperlinks of OSC 8 on, and to keep a long line one.

#![forbid(unsafe_code)]

mod common;

use std::path::PathBuf;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use common::*;
use t3k_core::{Link, link_at};

/// The link at the first cell of the first row that starts with `text`, and at
/// the first cell of the row below it.
fn links_at(shell: &Shell, text: &str, column: usize) -> (Option<Link>, Option<Link>) {
    let row = shell
        .screen()
        .iter()
        .position(|row| row.starts_with(text))
        .expect("the row is there");
    let line = Line(i32::try_from(row).expect("a row"));
    shell
        .pane
        .read_term(|term| {
            assert!(line < term.bottommost_line());
            (
                link_at(term, Point::new(line, Column(column))),
                link_at(term, Point::new(line + 1, Column(0))),
            )
        })
        .expect("the terminal is readable")
}

#[test]
fn hyperlinks_and_wrapped_addresses_arrive() {
    let long = format!("https://example.com/{}", "abcdefghij".repeat(14));
    let text = format!(
        "\x1b]8;;https://target.example/page\x1b\\hyperlink-text\x1b]8;;\x1b\\\r\n\
         plain-row\r\n\
         wrapped {long}\r\n\
         links-done\r\n"
    );
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("links.txt");
    std::fs::write(&path, text).expect("the file is written");

    let shell = Shell::start(cmd());
    shell.until_prompt('>');
    shell.line(&format!("cls & type \"{}\"", path.display()));
    shell.until_row("links-done");
    assert_eq!(shell.pane.read_term(|term| term.columns()), Some(120));

    let (hyperlink, below) = links_at(&shell, "hyperlink-text", 3);
    let hyperlink = hyperlink.expect("the hyperlink arrives");
    assert_eq!(hyperlink.address, "https://target.example/page");
    assert_eq!(hyperlink.start.column, Column(0));
    assert_eq!(hyperlink.end.column, Column("hyperlink-text".len() - 1));
    assert_eq!(below, None);

    let (first, second) = links_at(&shell, "wrapped https://", 20);
    let first = first.expect("the address is found");
    assert_eq!(first.address, long);
    assert_eq!(second, Some(first));
}
