use super::*;

use EventKind::{
    Failed, InputNotice, Interrupted, PermissionNotice, PermissionRequested, PromptSubmitted,
    QuestionAnswered, QuestionAsked, SessionEnded, Stopped,
};

const KINDS: [EventKind; 13] = [
    PromptSubmitted,
    QuestionAsked,
    QuestionAnswered,
    PermissionRequested,
    Stopped(Verdict::Marker),
    Stopped(Verdict::Question),
    Stopped(Verdict::Background),
    Stopped(Verdict::Done),
    Failed,
    Interrupted,
    SessionEnded,
    PermissionNotice,
    InputNotice,
];

const WHYS: [Why; 6] = [
    Why::Question,
    Why::Permission,
    Why::Marker,
    Why::Text,
    Why::Input,
    Why::Signal,
];

fn event(kind: EventKind) -> Event {
    of("s-1", kind)
}

fn of(session: &str, kind: EventKind) -> Event {
    Event {
        kind,
        session: Some(session.to_owned()),
        from_agent: false,
    }
}

fn agents(kind: EventKind) -> Event {
    Event {
        from_agent: true,
        ..event(kind)
    }
}

/// The waits that a question of the session itself starts.
const ASKED: [Why; 3] = [Why::Question, Why::Marker, Why::Text];

fn waiting(why: Why, since: u64) -> Status {
    Status::Waiting { why, since }
}

fn failed(since: u64) -> Status {
    Status::Failed { since }
}

/// Every status, the waiting ones and the failed one since 10.
fn statuses() -> Vec<Status> {
    let mut all = vec![
        Status::Empty,
        Status::Idle,
        Status::Working,
        Status::Background,
        Status::Done,
        failed(10),
    ];
    all.extend(WHYS.map(|why| waiting(why, 10)));
    all
}

fn at_status(status: Status) -> Alert {
    Alert {
        status,
        changed: 10,
        typed: 0,
        session: Some("s-1".to_owned()),
        agent_wait: false,
        // Only a signal gets there without a hook.
        hooked: !matches!(
            status,
            Status::Empty
                | Status::Waiting {
                    why: Why::Signal,
                    ..
                }
        ),
    }
}

/// The status after an event at 20.
fn expected(from: Status, kind: EventKind) -> Status {
    let wait = |why| match from {
        Status::Waiting { since, .. } => waiting(why, since),
        _ => waiting(why, 20),
    };
    match kind {
        PromptSubmitted | QuestionAnswered => Status::Working,
        QuestionAsked => wait(Why::Question),
        PermissionRequested => wait(Why::Permission),
        Stopped(Verdict::Marker) => wait(Why::Marker),
        Stopped(Verdict::Question) => wait(Why::Text),
        Stopped(Verdict::Background) => Status::Background,
        Stopped(Verdict::Done) => Status::Done,
        Failed if from == failed(10) => from,
        Failed => failed(20),
        Interrupted => Status::Idle,
        SessionEnded => Status::Empty,
        PermissionNotice => match from {
            Status::Empty | Status::Idle | Status::Working | Status::Background | Status::Done => {
                wait(Why::Permission)
            }
            Status::Waiting {
                why: Why::Signal | Why::Input,
                ..
            } => wait(Why::Permission),
            Status::Waiting { .. } | Status::Failed { .. } => from,
        },
        InputNotice => match from {
            Status::Empty | Status::Idle | Status::Working | Status::Background | Status::Done => {
                wait(Why::Input)
            }
            Status::Waiting {
                why: Why::Signal, ..
            } => wait(Why::Input),
            Status::Waiting { .. } | Status::Failed { .. } => from,
        },
    }
}

#[test]
fn every_event_from_every_status() {
    for from in statuses() {
        for kind in KINDS {
            let mut alert = at_status(from);
            let changed = alert.apply(&event(kind), 20);
            let to = expected(from, kind);
            assert_eq!(alert.status(), to, "{from:?} {kind:?}");
            assert_eq!(changed, from != to, "{from:?} {kind:?}");
        }
    }
}

#[test]
fn every_event_of_a_task_from_every_status() {
    for from in statuses() {
        for kind in KINDS {
            let asked = ASKED.iter().any(|&why| from == waiting(why, 10));
            let to = if asked && kind == PermissionRequested {
                from
            } else {
                expected(from, kind)
            };
            let mut alert = at_status(from);
            assert_eq!(
                alert.apply(&agents(kind), 20),
                from != to,
                "{from:?} {kind:?}"
            );
            assert_eq!(alert.status(), to, "{from:?} {kind:?}");
        }
    }
}

#[test]
fn a_tasks_permission_does_not_wipe_a_question() {
    for why in ASKED {
        for kind in [PermissionRequested, PermissionNotice] {
            let mut alert = at_status(waiting(why, 10));
            assert!(!alert.apply(&agents(kind), 20), "{why:?} {kind:?}");
            // The permission dialog is answered with a key.
            assert!(!alert.typed(30), "{why:?} {kind:?}");
            assert_eq!(alert.status(), waiting(why, 10));
            assert_eq!(
                alert,
                Alert {
                    typed: 30,
                    ..at_status(waiting(why, 10))
                }
            );
        }
    }
}

#[test]
fn the_sessions_own_permission_replaces_a_question_in_text() {
    for why in [Why::Marker, Why::Text] {
        let mut alert = at_status(waiting(why, 10));
        assert!(alert.apply(&event(PermissionRequested), 20));
        assert_eq!(alert.status(), waiting(Why::Permission, 10));
    }
}

/// A pane with the permission of a task open since 100.
fn asked_by_a_task() -> Alert {
    let mut alert = Alert::default();
    alert.apply(&event(PromptSubmitted), 50);
    alert.apply(&agents(PermissionRequested), 100);
    alert
}

#[test]
fn the_end_of_a_turn_does_not_close_a_tasks_permission() {
    for verdict in [Verdict::Done, Verdict::Background] {
        let mut alert = asked_by_a_task();
        assert!(!alert.apply(&event(Stopped(verdict)), 200), "{verdict:?}");
        assert_eq!(alert.status(), waiting(Why::Permission, 100));
        // It still dates the state.
        assert!(!alert.apply(&event(PromptSubmitted), 150));
        assert!(!alert.apply(&event(Stopped(verdict)), 300), "a second one");
        assert!(alert.typed(400));
        assert_eq!(alert.status(), Status::Working);
        assert!(alert.apply(&event(Stopped(Verdict::Done)), 500));

        // The session's own permission is over with its turn.
        let mut alert = at_status(waiting(Why::Permission, 10));
        assert!(alert.apply(&event(Stopped(verdict)), 20), "{verdict:?}");
    }
}

#[test]
fn a_question_at_the_end_of_a_turn_takes_over_a_tasks_permission() {
    for (verdict, why) in [
        (Verdict::Marker, Why::Marker),
        (Verdict::Question, Why::Text),
    ] {
        let mut alert = asked_by_a_task();
        assert!(alert.apply(&event(Stopped(verdict)), 200));
        assert_eq!(alert.status(), waiting(why, 100));
        assert!(!alert.typed(300), "answering the dialog keeps the question");
        assert_eq!(alert.status(), waiting(why, 100));
    }
}

#[test]
fn a_wait_stays_a_tasks_when_the_session_asks_too() {
    let mut alert = asked_by_a_task();
    alert.apply(&event(PermissionRequested), 200);
    assert!(!alert.apply(&event(Stopped(Verdict::Done)), 300));

    // Once answered it is forgotten.
    alert.typed(400);
    alert.apply(&event(PermissionRequested), 500);
    assert!(alert.apply(&event(Stopped(Verdict::Done)), 600));
}

#[test]
fn an_older_event_changes_nothing() {
    for from in statuses() {
        for kind in KINDS {
            let mut alert = at_status(from);
            assert!(!alert.apply(&event(kind), 9), "{from:?} {kind:?}");
            assert_eq!(alert, at_status(from), "{from:?} {kind:?}");
        }
    }
}

#[test]
fn a_turn_from_prompt_to_answer() {
    let mut alert = Alert::default();
    assert_eq!(alert.status(), Status::Empty);
    assert!(alert.apply(&event(PromptSubmitted), 100));
    assert!(alert.apply(&event(QuestionAsked), 200));
    assert!(!alert.typed(250), "the answer is being typed");
    assert!(!alert.seen());
    assert_eq!(alert.status(), waiting(Why::Question, 200));
    assert!(alert.apply(&event(QuestionAnswered), 300));
    assert!(alert.apply(&event(PermissionRequested), 400));
    assert!(alert.typed(500));
    assert_eq!(alert.status(), Status::Working);
    assert!(alert.apply(&event(Stopped(Verdict::Question)), 600));
    assert!(!alert.typed(700));
    assert!(!alert.seen());
    assert_eq!(alert.status(), waiting(Why::Text, 600));
    assert!(alert.apply(&event(PromptSubmitted), 800));
    assert!(alert.apply(&event(Stopped(Verdict::Done)), 900));
    assert!(alert.seen());
    assert_eq!(alert.status(), Status::Idle);
    assert!(alert.apply(&event(SessionEnded), 1000));
    assert_eq!(alert.status(), Status::Empty);
}

#[test]
fn a_permission_request_after_the_stop_that_followed_it_is_ignored() {
    let mut alert = Alert::default();
    alert.apply(&event(Stopped(Verdict::Done)), 200);
    assert!(!alert.apply(&event(PermissionRequested), 100));
    assert_eq!(alert.status(), Status::Done);
}

#[test]
fn a_prompt_after_the_stop_of_its_turn_is_ignored() {
    let mut alert = Alert::default();
    alert.apply(&event(Stopped(Verdict::Question)), 200);
    assert!(!alert.apply(&event(PromptSubmitted), 100));
    assert_eq!(alert.status(), waiting(Why::Text, 200));
}

#[test]
fn an_event_without_a_visible_change_still_dates_the_state() {
    let mut alert = Alert::default();
    alert.apply(&event(PromptSubmitted), 100);
    assert!(!alert.apply(&event(PromptSubmitted), 300));
    assert!(!alert.apply(&event(PermissionRequested), 200));
    assert_eq!(alert.status(), Status::Working);
}

#[test]
fn a_late_notification_does_not_undo_an_answer() {
    // The request and the answer by typing, then the notification.
    let mut alert = Alert::default();
    alert.apply(&event(PermissionRequested), 1000);
    assert!(alert.typed(3000));
    assert!(!alert.apply(&event(PermissionNotice), 2000));
    assert_eq!(alert.status(), Status::Working);

    // The event of the request is lost or later than the key.
    for kind in [PermissionRequested, PermissionNotice, InputNotice] {
        let mut alert = Alert::default();
        alert.apply(&event(PromptSubmitted), 1000);
        assert!(!alert.typed(3000));
        assert!(!alert.apply(&event(kind), 2000), "{kind:?}");
        assert_eq!(alert.status(), Status::Working);
        assert!(alert.apply(&event(kind), 3000), "{kind:?}");
    }
}

#[test]
fn typing_does_not_make_a_delayed_stop_stale() {
    let mut alert = Alert::default();
    alert.apply(&event(PermissionRequested), 100);
    alert.typed(300);
    assert!(alert.apply(&event(Stopped(Verdict::Question)), 200));
    assert_eq!(alert.status(), waiting(Why::Text, 200));
}

#[test]
fn events_of_the_same_millisecond_apply_as_they_arrive() {
    let mut alert = Alert::default();
    assert!(alert.apply(&event(PromptSubmitted), 100));
    assert!(alert.apply(&event(Stopped(Verdict::Done)), 100));
    assert!(alert.apply(&event(PromptSubmitted), 100));
    assert_eq!(alert.status(), Status::Working);
}

#[test]
fn an_event_that_is_late_by_seconds_is_ignored_and_a_clock_set_back_is_not() {
    let newest = 10 * CLOCK_STEP_MS;
    for (at, applies) in [
        (newest - 5_000, false),
        (newest - CLOCK_STEP_MS, false),
        (newest - CLOCK_STEP_MS - 1, true),
        (newest - 3_600_000.min(newest), true),
    ] {
        let mut alert = Alert::default();
        alert.apply(&event(Stopped(Verdict::Done)), newest);
        assert_eq!(alert.apply(&event(PromptSubmitted), at), applies, "{at}");

        // The same against the last input.
        let mut alert = Alert::default();
        alert.typed(newest);
        assert_eq!(
            alert.apply(&event(PermissionRequested), at),
            applies,
            "{at}"
        );
    }

    // After the step the new times order the events again.
    let mut alert = Alert::default();
    alert.apply(&event(PromptSubmitted), newest);
    alert.typed(newest);
    assert!(alert.apply(&event(Stopped(Verdict::Done)), 1_000_000 - 500_000));
    assert!(!alert.apply(&event(PromptSubmitted), 500_000 - 1));
    alert.typed(600_000);
    assert!(!alert.apply(&event(PermissionRequested), 599_000));

    // The last input counts, not the latest time there ever was one.
    let mut alert = Alert::default();
    alert.typed(100_000);
    alert.typed(70_000);
    assert!(alert.apply(&event(PermissionRequested), 71_000));
}

#[test]
fn a_time_ahead_of_the_clock_is_accepted() {
    let mut alert = Alert::default();
    alert.typed(1_000);
    assert!(alert.apply(&event(PermissionRequested), 6_000));
    assert!(alert.typed(2_000), "the key still answers");
    assert!(alert.apply(&event(Stopped(Verdict::Done)), u64::MAX));
}

#[test]
fn a_notification_keeps_the_start_of_a_wait() {
    let mut alert = Alert::default();
    assert!(alert.signal(100));
    assert!(alert.apply(&event(InputNotice), 200));
    assert_eq!(alert.status(), waiting(Why::Input, 100));
    assert!(alert.apply(&event(PermissionNotice), 300));
    assert_eq!(alert.status(), waiting(Why::Permission, 100));
    assert!(!alert.apply(&event(InputNotice), 400));
    assert!(!alert.seen(), "a hook reported it now");
}

#[test]
fn an_ignored_notification_does_not_date_the_state() {
    let mut alert = Alert::default();
    alert.apply(&event(QuestionAsked), 100);
    assert!(!alert.apply(&event(PermissionNotice), 300));
    assert!(alert.apply(&event(QuestionAnswered), 200));
}

#[test]
fn typing_answers_a_permission_an_input_request_an_error_and_a_signal() {
    for from in statuses() {
        let to = match from {
            Status::Waiting {
                why: Why::Permission | Why::Input,
                ..
            } => Status::Working,
            Status::Waiting {
                why: Why::Signal, ..
            } => Status::Empty,
            Status::Done | Status::Failed { .. } => Status::Idle,
            _ => from,
        };
        let mut alert = at_status(from);
        assert_eq!(alert.typed(20), from != to, "{from:?}");
        assert_eq!(alert.status(), to, "{from:?}");
    }
}

#[test]
fn looking_clears_a_result_and_a_signal_only() {
    for from in statuses() {
        let to = match from {
            Status::Done => Status::Idle,
            Status::Waiting {
                why: Why::Signal, ..
            } => Status::Empty,
            _ => from,
        };
        let mut alert = at_status(from);
        assert_eq!(alert.seen(), from != to, "{from:?}");
        assert_eq!(alert.status(), to, "{from:?}");
    }
}

#[test]
fn dismissing_ends_whatever_wants_attention() {
    for from in statuses() {
        let to = match from {
            Status::Done | Status::Failed { .. } | Status::Waiting { .. } => Status::Idle,
            _ => from,
        };
        let mut alert = at_status(from);
        assert_eq!(alert.dismiss(), from != to, "{from:?}");
        // Nothing else changes: the state is dated as it was.
        assert_eq!(
            alert,
            Alert {
                status: to,
                ..at_status(from)
            },
            "{from:?}"
        );
    }
    let mut alert = Alert::default();
    alert.apply(&event(Stopped(Verdict::Question)), 100);
    alert.dismiss();
    assert!(alert.apply(&event(Stopped(Verdict::Question)), 101));
}

#[test]
fn a_signal_counts_where_no_hook_reports() {
    for from in statuses() {
        let to = match from {
            Status::Empty => waiting(Why::Signal, 20),
            _ => from,
        };
        let mut alert = at_status(from);
        assert_eq!(alert.signal(20), from != to, "{from:?}");
        assert_eq!(alert.status(), to, "{from:?}");
    }

    // Without hooks it counts again and again.
    let mut alert = Alert::default();
    assert!(alert.signal(100));
    assert!(!alert.signal(200));
    assert_eq!(alert.status(), waiting(Why::Signal, 100));
    assert!(alert.typed(300));
    assert!(alert.signal(400));
    assert!(alert.seen());
    assert!(alert.signal(500));
    assert!(alert.dismiss());
    assert!(alert.signal(600));
}

#[test]
fn signals_are_ignored_while_hooks_report_a_session() {
    for kind in KINDS {
        let mut alert = Alert::default();
        alert.apply(&event(kind), 100);
        alert.seen();
        alert.dismiss();
        assert_eq!(alert.signal(200), kind == SessionEnded, "{kind:?}");
    }

    // A finished session whose result was seen does not blink again.
    let mut alert = Alert::default();
    alert.apply(&event(Stopped(Verdict::Done)), 100);
    assert!(!alert.signal(200), "not over Done");
    alert.seen();
    assert!(!alert.signal(300), "nor after it was seen");
    // The end of another session does not count.
    alert.apply(&of("old", SessionEnded), 400);
    assert!(!alert.signal(500));
    alert.apply(&event(SessionEnded), 600);
    assert!(alert.signal(700));

    let mut alert = Alert::default();
    alert.apply(&event(Interrupted), 100);
    alert.clear(200);
    assert!(alert.signal(300));
}

#[test]
fn a_hook_started_before_a_signal_still_replaces_it() {
    let mut alert = Alert::default();
    assert!(alert.signal(300));
    assert!(alert.apply(&event(Stopped(Verdict::Done)), 200));
    assert_eq!(alert.status(), Status::Done);
}

#[test]
fn clearing_leaves_only_the_time() {
    for from in statuses() {
        let mut alert = at_status(from);
        alert.typed(30);
        let shown = alert.status() != Status::Empty;
        assert_eq!(alert.clear(40), shown);
        assert_eq!(
            alert,
            Alert {
                changed: 40,
                ..Alert::default()
            }
        );
    }
}

#[test]
fn a_late_event_of_a_cleared_session_stays_ignored() {
    let mut alert = Alert::default();
    alert.apply(&of("dead", PromptSubmitted), 1_000);
    alert.clear(2_000);
    for kind in KINDS {
        assert!(!alert.apply(&of("dead", kind), 1_999), "{kind:?}");
        assert_eq!(alert.status(), Status::Empty, "{kind:?}");
    }
    assert!(alert.apply(&of("new", PromptSubmitted), 2_000));
    assert!(alert.apply(&of("new", Stopped(Verdict::Question)), 3_000));
}

#[test]
fn the_state_of_a_pane_is_small() {
    assert!(size_of::<Alert>() <= 64, "{}", size_of::<Alert>());
}

#[test]
fn the_late_end_of_an_old_session_leaves_the_new_one() {
    let mut alert = Alert::default();
    alert.apply(&of("old", PromptSubmitted), 100);
    assert!(alert.apply(&of("new", QuestionAsked), 200), "it takes over");
    assert!(!alert.apply(&of("old", SessionEnded), 300));
    assert_eq!(alert.status(), waiting(Why::Question, 200));
    // Nor did it date the state.
    assert!(alert.apply(&of("new", QuestionAnswered), 250));
    assert!(alert.apply(&of("new", SessionEnded), 400));
    assert_eq!(alert.status(), Status::Empty);
    // What started before the end does not bring it back.
    assert!(!alert.apply(&of("new", Stopped(Verdict::Question)), 350));
    assert_eq!(alert.status(), Status::Empty);
}

#[test]
fn an_end_without_a_session_to_compare_applies() {
    let nameless = Event {
        kind: SessionEnded,
        session: None,
        from_agent: false,
    };
    let mut alert = at_status(Status::Working);
    assert!(alert.apply(&nameless, 20));

    let mut alert = Alert::default();
    alert.apply(
        &Event {
            kind: PromptSubmitted,
            session: None,
            from_agent: false,
        },
        10,
    );
    assert!(alert.apply(&event(SessionEnded), 20));
}

/// A small generator, so that the runs are the same every time.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

#[test]
fn any_order_of_events_keeps_the_rules() {
    for seed in 1..=500 {
        let mut random = Random(0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(seed));
        let mut alert = Alert::default();
        let mut clock = 100_000_000;
        for _ in 0..200 {
            clock += random.below(5_000);
            if random.below(100) == 0 {
                clock -= 3_600_000;
            }
            // Mostly now, sometimes late or ahead.
            let at = clock + random.below(20_000) - random.below(20_000);
            let before = alert.clone();
            let mut applied = None;
            let changed = match random.below(12) {
                0 => alert.typed(at),
                1 => alert.seen(),
                2 => alert.signal(at),
                3 => alert.dismiss(),
                4 if random.below(10) == 0 => alert.clear(at),
                _ => {
                    let pick = usize::try_from(random.below(13)).unwrap_or_default();
                    let event = Event {
                        kind: KINDS[pick],
                        session: [Some("a"), Some("b"), None]
                            [usize::try_from(random.below(3)).unwrap_or_default()]
                        .map(str::to_owned),
                        from_agent: random.below(3) == 0,
                    };
                    let changed = alert.apply(&event, at);
                    applied = Some(event);
                    changed
                }
            };
            let context = format!("seed {seed}: {before:?} {applied:?} at {at} -> {alert:?}");
            assert_eq!(changed, before.status != alert.status, "{context}");
            if let (
                Status::Waiting { why, since },
                Status::Waiting {
                    why: new_why,
                    since: new_since,
                },
            ) = (before.status, alert.status)
                && why == new_why
            {
                assert_eq!(since, new_since, "{context}");
            }
            let signalled = matches!(
                alert.status,
                Status::Waiting {
                    why: Why::Signal,
                    ..
                }
            );
            assert!(!(alert.hooked && signalled), "{context}");
            let Some(event) = applied else { continue };
            let asked = ASKED
                .iter()
                .any(|&why| matches!(before.status, Status::Waiting { why: w, .. } if w == why));
            let ignored = is_late(at, before.changed)
                || (asked
                    && event.from_agent
                    && matches!(event.kind, PermissionRequested | PermissionNotice));
            if ignored {
                assert_eq!(alert, before, "{context}");
            } else if event.kind == SessionEnded {
                let other = matches!(
                    (&event.session, &before.session),
                    (Some(ended), Some(current)) if ended != current
                );
                if other {
                    assert_eq!(alert, before, "{context}");
                } else {
                    assert_eq!(alert.status, Status::Empty, "{context}");
                }
            }
        }
    }
}
