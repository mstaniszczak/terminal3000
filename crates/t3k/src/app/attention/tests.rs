use t3k_core::alerts::{DEFAULT_WAIT_MARKER, Why};

use super::*;

const PROMPT: &str = r#"{"hook_event_name":"UserPromptSubmit"}"#;
const PERMISSION: &str = r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash"}"#;
const DONE: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"All is done."}"#;

fn pane(number: u32) -> PaneId {
    PaneId::new(number).expect("not zero")
}

fn event(line: &str) -> Event {
    Event::parse(line, DEFAULT_WAIT_MARKER).expect("an event")
}

fn waiting() -> Status {
    Status::Waiting {
        why: Why::Question,
        since: 1,
    }
}

#[test]
fn only_what_wants_the_user_or_waits_to_be_seen_is_marked() {
    for (status, mark) in [
        (Status::Empty, AlertMark::None),
        (Status::Idle, AlertMark::None),
        (Status::Working, AlertMark::None),
        (Status::Background, AlertMark::None),
        (Status::Done, AlertMark::Done),
        (waiting(), AlertMark::Waiting),
        (Status::Failed { since: 1 }, AlertMark::Failed),
    ] {
        assert_eq!(mark_of(status), mark, "{status:?}");
    }
}

#[test]
fn a_tab_shows_all_its_panes_and_blinks_for_those_not_looked_at() {
    let tab = |statuses: &[Status], watched: Option<u32>| {
        let panes = statuses
            .iter()
            .zip(1..)
            .map(|(&status, number)| (pane(number), status));
        tab_alert(panes, watched.map(pane))
    };
    let failed = Status::Failed { since: 2 };
    assert_eq!(tab(&[], None), (AlertMark::None, false));
    assert_eq!(
        tab(&[Status::Working, Status::Done], None),
        (AlertMark::Done, false)
    );
    assert_eq!(tab(&[waiting()], None), (AlertMark::Waiting, true));
    assert_eq!(tab(&[failed], None), (AlertMark::Failed, true));
    assert_eq!(tab(&[failed, waiting()], None), (AlertMark::Waiting, true));
    // The one looked at is marked and does not blink.
    assert_eq!(tab(&[waiting()], Some(1)), (AlertMark::Waiting, false));
    assert_eq!(
        tab(&[waiting(), Status::Done], Some(1)),
        (AlertMark::Waiting, false)
    );
    // Another one of the same tab still does, and in its own colour: what
    // blinks is what is not looked at.
    assert_eq!(
        tab(&[waiting(), failed], Some(1)),
        (AlertMark::Failed, true)
    );
    assert_eq!(
        tab(&[failed, waiting()], Some(1)),
        (AlertMark::Waiting, true)
    );
    // Where nothing else wants the user, the tab shows all of its panes.
    assert_eq!(
        tab(&[failed, Status::Done], Some(1)),
        (AlertMark::Failed, false)
    );
    // A pane of another tab being looked at changes nothing.
    assert_eq!(tab(&[waiting()], Some(9)), (AlertMark::Waiting, true));
}

#[test]
fn typing_takes_the_time_only_where_an_event_has_been() {
    let mut alert = PaneAlert::default();
    assert!(!alert.typed(|| panic!("no event has been taken")));
    assert!(!alert.seen());
    assert!(!alert.clear(1));
    assert!(alert.event(&event(PERMISSION), 10, false));
    assert!(alert.typed(|| 20));
    assert_eq!(alert.status(), Status::Working);
    // A change of status that shows nothing new says so.
    assert!(!alert.typed(|| 30));
}

#[test]
fn what_is_looked_at_as_it_ends_needs_no_dot() {
    let mut alert = PaneAlert::default();
    assert!(!alert.event(&event(PROMPT), 1, true));
    assert!(!alert.event(&event(DONE), 2, true));
    assert_eq!(alert.status(), Status::Idle);
    assert!(alert.event(&event(DONE), 3, false));
    assert!(alert.seen());
    assert_eq!(alert.status(), Status::Idle);
}

#[test]
fn a_new_prompt_keeps_a_notification_in_either_order() {
    let signal = |since| Status::Waiting {
        why: Why::Signal,
        since,
    };
    let mut alert = PaneAlert::default();
    assert!(alert.notice(5, false));
    assert!(!alert.prompt(6));
    assert_eq!(alert.status(), signal(5));
    let mut alert = PaneAlert::default();
    assert!(!alert.prompt(6));
    assert!(alert.notice(7, false));
    assert_eq!(alert.status(), signal(7));
    // More of them change nothing, and typing ends it.
    assert!(!alert.notice(8, false));
    assert_eq!(alert.status(), signal(7));
    assert!(alert.typed(|| 9));
    assert_eq!(alert.status(), Status::Empty);
    // One that is looked at as it arrives shows nothing.
    assert!(!alert.notice(10, true));
    assert_eq!(alert.status(), Status::Empty);
    // What hooks report is still cleared by a prompt.
    assert!(alert.event(&event(PERMISSION), 11, false));
    assert!(!alert.notice(12, false));
    assert!(alert.prompt(13));
    assert_eq!(alert.status(), Status::Empty);
}

#[test]
fn blinking_starts_lit_keeps_its_rhythm_and_ends_lit() {
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let mut blink = Blink::default();
    assert!(!blink.step(false, at(0)));
    assert_eq!(blink.deadline(), None);

    assert!(!blink.step(true, at(0)));
    assert_eq!((blink.deadline(), blink.dimmed()), (Some(at(600)), false));
    assert!(!blink.step(true, at(599)));
    assert!(blink.step(true, at(610)));
    assert_eq!((blink.deadline(), blink.dimmed()), (Some(at(1200)), true));
    assert!(blink.step(true, at(1200)));
    assert!(!blink.dimmed());
    // A loop that was held up does not hurry to catch up.
    assert!(blink.step(true, at(5000)));
    assert_eq!(blink.deadline(), Some(at(5600)));

    // Ending while dimmed is a change to draw, ending while lit is none.
    assert!(blink.dimmed());
    assert!(blink.step(false, at(5100)));
    assert_eq!((blink.deadline(), blink.dimmed()), (None, false));
    assert!(!blink.step(false, at(5200)));
    assert!(!blink.step(true, at(6000)));
    assert!(!blink.step(false, at(6100)));
}
