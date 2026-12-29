use t3k_core::PaneSize;
use t3k_core::alacritty_terminal::event::VoidListener;
use t3k_core::alacritty_terminal::index::{Column, Point};
use t3k_core::alacritty_terminal::term::Config;
use t3k_core::alacritty_terminal::vte::ansi::Processor;
use t3k_core::input::Mods;

use super::*;

/// A terminal of 10 rows with 30 lines in its scrollback.
fn terminal() -> Term<VoidListener> {
    let mut term = Term::new(Config::default(), &PaneSize::new(20, 10), VoidListener);
    Processor::<t3k_core::alacritty_terminal::vte::ansi::StdSyncHandler>::new()
        .advance(&mut term, "x\r\n".repeat(39).as_bytes());
    assert_eq!(term.grid().history_size(), 30);
    term
}

fn on(line: i32) -> Found {
    let start = Point::new(Line(line), Column(0));
    Found {
        start,
        end: start,
        line: 0,
    }
}

#[test]
fn the_keys_are_the_bars_only_while_nothing_else_has_a_claim_on_them() {
    assert!(keys_are_free(false, false, Gate::Open));
    assert!(!keys_are_free(true, false, Gate::Open));
    assert!(!keys_are_free(false, true, Gate::Open));
    for gate in [Gate::Looking, Gate::Sending] {
        assert!(!keys_are_free(false, false, gate), "{gate:?}");
    }
}

#[test]
fn a_match_in_view_does_not_move_the_view() {
    let mut term = terminal();
    for line in [2, 5, 9] {
        assert!(!reveal(&mut term, &on(line), 2), "{line}");
    }
    assert_eq!(term.grid().display_offset(), 0);
}

#[test]
fn a_match_out_of_view_is_brought_to_the_middle() {
    let mut term = terminal();
    assert!(reveal(&mut term, &on(-12), 2));
    assert_eq!(term.grid().display_offset(), 17);
    // And back down.
    assert!(reveal(&mut term, &on(8), 2));
    assert_eq!(term.grid().display_offset(), 0);
    // As far as the lines allow at the old end.
    assert!(reveal(&mut term, &on(-30), 2));
    assert_eq!(term.grid().display_offset(), 30);
}

#[test]
fn a_match_under_the_bar_is_moved_out_from_under_it() {
    let mut term = terminal();
    assert!(reveal(&mut term, &on(1), 2));
    assert_eq!(term.grid().display_offset(), 4);
    // At the oldest line there is nowhere to go: the bar has to give way.
    assert!(reveal(&mut term, &on(-30), 2));
    assert!(!reveal(&mut term, &on(-30), 2));
}

#[test]
fn a_bar_higher_than_the_pane_does_not_scroll_at_every_move() {
    let mut term = terminal();
    assert!(!reveal(&mut term, &on(9), 40));
    assert_eq!(term.grid().display_offset(), 0);
}

#[test]
fn the_bar_takes_enter_f3_and_escape_without_ctrl_or_alt() {
    let stroke = |vk, ctrl, alt| KeyStroke {
        vk,
        mods: Mods {
            ctrl,
            alt,
            ..Mods::default()
        },
        ..KeyStroke::default()
    };
    for key in [vk::RETURN, vk::F3, vk::ESCAPE] {
        assert!(is_bar_key(&stroke(key, false, false)));
        assert!(!is_bar_key(&stroke(key, true, false)));
        assert!(!is_bar_key(&stroke(key, false, true)));
    }
    assert!(!is_bar_key(&stroke(vk::BACK, false, false)));
}
