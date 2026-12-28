use serde_json::json;

use super::super::stop::DEFAULT_WAIT_MARKER;
use super::*;

fn parse(text: &str) -> Option<Event> {
    Event::parse(text, DEFAULT_WAIT_MARKER)
}

/// The input of a hook as Claude Code writes it, with what it always has.
fn input(event: &str, more: Value) -> String {
    let mut object = json!({
        "session_id": "s-1",
        "transcript_path": "C:\\t\\s-1.jsonl",
        "cwd": "C:\\work\\project-a",
        "permission_mode": "default",
        "hook_event_name": event,
    });
    if let (Some(object), Value::Object(more)) = (object.as_object_mut(), more) {
        object.extend(more);
    }
    // Over several lines, as nothing says it comes on one.
    format!("{object:#}")
}

/// Every event that means something, with its kind.
fn events() -> Vec<(String, EventKind)> {
    use EventKind::*;
    let ask = json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": []}});
    let bash = json!({"tool_name": "Bash", "tool_input": {"command": "ls\n"}});
    let notice = |kind: &str| json!({"notification_type": kind, "message": "m"});
    let stop = |message: &str, tasks: Value| {
        json!({"stop_hook_active": false, "last_assistant_message": message,
               "background_tasks": tasks, "session_crons": []})
    };
    vec![
        (
            input("UserPromptSubmit", json!({"prompt": "go"})),
            PromptSubmitted,
        ),
        (input("PreToolUse", ask.clone()), QuestionAsked),
        (input("PostToolUse", ask.clone()), QuestionAnswered),
        (input("PermissionRequest", ask), QuestionAsked),
        (input("PermissionRequest", bash), PermissionRequested),
        (input("PermissionRequest", json!({})), PermissionRequested),
        (
            input("Stop", stop("ok\n[CZEKAM]", json!([]))),
            Stopped(Verdict::Marker),
        ),
        (
            input("Stop", stop("Go on?", json!([]))),
            Stopped(Verdict::Question),
        ),
        (
            input("Stop", stop("Wait.", json!([{"id": "a"}]))),
            Stopped(Verdict::Background),
        ),
        (
            input("Stop", stop("Done.", json!([]))),
            Stopped(Verdict::Done),
        ),
        (input("Stop", json!({})), Stopped(Verdict::Done)),
        (
            input(
                "StopFailure",
                json!({"error": "rate_limit", "error_details": "429",
                  "last_assistant_message": "API Error?"}),
            ),
            Failed,
        ),
        (
            input("Interrupt", json!({"source": "user", "reason": "escape"})),
            Interrupted,
        ),
        (
            input("SessionEnd", json!({"reason": "clear"})),
            SessionEnded,
        ),
        (
            input("Notification", notice("permission_prompt")),
            PermissionNotice,
        ),
        (
            input("Notification", notice("agent_needs_input")),
            InputNotice,
        ),
    ]
}

#[test]
fn every_event_is_read_from_the_input_and_from_its_line() {
    for (raw, kind) in events() {
        let expected = Some(Event {
            kind,
            session: Some("s-1".into()),
            from_agent: false,
        });
        assert_eq!(parse(&raw), expected, "{raw}");
        let line = reduce(&raw).expect("an event");
        assert!(!line.contains(['\n', '\r']), "{line}");
        assert_eq!(parse(&line), expected, "{line}");
        assert_eq!(reduce(&line).as_deref(), Some(line.as_str()));
    }
}

#[test]
fn the_line_holds_only_what_is_needed() {
    let line = |raw: String| -> Value {
        serde_json::from_str(&reduce(&raw).expect("an event")).expect("JSON")
    };
    assert_eq!(
        line(input(
            "PermissionRequest",
            json!({"tool_name": "Bash", "tool_input": {"command": "secret"}})
        )),
        json!({"hook_event_name": "PermissionRequest", "session_id": "s-1"})
    );
    assert_eq!(
        line(input(
            "Stop",
            json!({"last_assistant_message": "a\nb",
                   "background_tasks": [{"id": "x", "command": "secret"}, 7]})
        )),
        json!({"hook_event_name": "Stop", "session_id": "s-1",
               "last_assistant_message": "a\nb", "background_tasks": [{}, {}]})
    );
    assert_eq!(
        line(input(
            "StopFailure",
            json!({"last_assistant_message": "long", "error": "x"})
        )),
        json!({"hook_event_name": "StopFailure", "session_id": "s-1"})
    );
}

#[test]
fn background_tasks_are_counted_up_to_32() {
    for (count, kept) in [(0, 0), (1, 1), (32, 32), (33, 32), (1000, 32)] {
        let raw = input(
            "Stop",
            json!({"background_tasks": vec![json!({"id": "t"}); count]}),
        );
        let line: Value = serde_json::from_str(&reduce(&raw).expect("an event")).expect("JSON");
        let written = line["background_tasks"].as_array().map_or(0, Vec::len);
        assert_eq!(written, kept, "{count}");
    }
}

#[test]
fn what_cannot_change_a_pane_is_not_sent() {
    let raws = [
        input("SessionStart", json!({})),
        input("PreCompact", json!({"trigger": "auto"})),
        input("PreToolUse", json!({"tool_name": "Bash"})),
        input("PostToolUse", json!({"tool_name": "Read"})),
        input("PreToolUse", json!({})),
        input("Notification", json!({"notification_type": "idle_prompt"})),
        input(
            "Notification",
            json!({"notification_type": "agent_completed"}),
        ),
        input("Notification", json!({})),
        r#"{"session_id":"s"}"#.to_owned(),
        r#"{"hook_event_name":"stop"}"#.to_owned(),
    ];
    for raw in raws {
        assert_eq!(reduce(&raw), None, "{raw}");
        assert_eq!(parse(&raw), None, "{raw}");
    }
}

#[test]
fn an_event_with_an_agent_id_counts_only_where_it_needs_the_user() {
    for (raw, kind) in events() {
        let mut object: Value = serde_json::from_str(&raw).expect("JSON");
        object["agent_id"] = "agent-7".into();
        object["agent_type"] = "general".into();
        let raw = object.to_string();
        let counts = matches!(
            kind,
            EventKind::QuestionAsked
                | EventKind::QuestionAnswered
                | EventKind::PermissionRequested
                | EventKind::PermissionNotice
                | EventKind::InputNotice
        );
        let read = parse(&raw).map(|e| (e.kind, e.from_agent));
        assert_eq!(read, counts.then_some((kind, true)), "{raw}");
        match reduce(&raw) {
            Some(line) => {
                assert!(line.contains(r#""agent_id":"agent-7""#), "{line}");
                assert_eq!(parse(&line), parse(&raw));
            }
            None => assert!(!counts, "{raw}"),
        }
    }
}

#[test]
fn missing_null_and_empty_fields_are_fine() {
    for raw in [
        r#"{"hook_event_name":"Stop"}"#,
        r#"{"hook_event_name":"Stop","session_id":null,"agent_id":"","last_assistant_message":null,"background_tasks":null}"#,
        r#"{"hook_event_name":"Stop","session_id":"","tool_name":5,"new_field":{"a":[1]}}"#,
        "\u{feff}{\"hook_event_name\":\"Stop\"}\r\n",
    ] {
        assert_eq!(
            parse(raw),
            Some(Event {
                kind: EventKind::Stopped(Verdict::Done),
                session: None,
                from_agent: false
            }),
            "{raw}"
        );
    }
}

#[test]
fn a_field_of_the_wrong_type_makes_no_event() {
    for raw in [
        r#"{"hook_event_name":5}"#,
        r#"{"hook_event_name":null}"#,
        r#"{"hook_event_name":"Stop","session_id":5}"#,
        r#"{"hook_event_name":"Stop","agent_id":{}}"#,
        r#"{"hook_event_name":"Stop","last_assistant_message":["?"]}"#,
        r#"{"hook_event_name":"Stop","background_tasks":1}"#,
        r#"{"hook_event_name":"Stop","background_tasks":{}}"#,
        r#"{"hook_event_name":"PreToolUse","tool_name":["AskUserQuestion"]}"#,
        r#"{"hook_event_name":"PermissionRequest","tool_name":1}"#,
        r#"{"hook_event_name":"Notification","notification_type":true}"#,
    ] {
        assert_eq!(reduce(raw), None, "{raw}");
        assert_eq!(parse(raw), None, "{raw}");
    }
}

#[test]
fn garbage_is_no_event() {
    let deep = format!(
        r#"{{"hook_event_name":"Stop","x":{}{}}}"#,
        "[".repeat(100_000),
        "]".repeat(100_000)
    );
    let open = "{\"a\":".repeat(100_000);
    let huge = "x".repeat(4 * 1024 * 1024);
    for raw in [
        "",
        " ",
        "\0",
        "not JSON",
        "{",
        "}",
        "null",
        "[]",
        "\"Stop\"",
        "7",
        r#"[{"hook_event_name":"Stop"}]"#,
        r#"{"hook_event_name":"Stop"} {}"#,
        r#"{"hook_event_name":"Stop","last_assistant_message":"\ud800"}"#,
        r#"{"hook_event_name":"Stop","last_assistant_message":"\udc00x"}"#,
        r#"{"hook_event_name":"Stop","session_id":"\ud800\ud800"}"#,
        r#"{"hook_event_name":"Stop","x":"\u12"}"#,
        r#"{"hook_event_name":"Stop","x":1e999999}"#,
        &deep,
        &open,
        &huge,
    ] {
        let start: String = raw.chars().take(80).collect();
        assert_eq!(reduce(raw), None, "{start}");
        assert_eq!(parse(raw), None, "{start}");
    }
}

#[test]
fn identifiers_are_cut() {
    let id = "ż".repeat(1000);
    let raw = json!({"hook_event_name": "PermissionRequest", "session_id": id, "agent_id": id});
    let line = reduce(&raw.to_string()).expect("an event");
    assert!(line.len() < 4 * MAX_ID_BYTES, "{}", line.len());
    let session = parse(&line).and_then(|e| e.session).expect("a session");
    assert_eq!(session, "ż".repeat(MAX_ID_BYTES / 2));
    assert_eq!(parse(&raw.to_string()), parse(&line));
}

#[test]
fn a_long_message_is_cut_and_means_the_same() {
    let filler = "Zażółć gęślą jaźń — 🚀 done.\n\n".repeat(6000);
    assert!(filler.len() > 200 * 1024);
    for (end, verdict) in [
        ("Czy mam kontynuować?", Verdict::Question),
        ("Gotowe.\n[CZEKAM]", Verdict::Marker),
        ("Gotowe.", Verdict::Done),
    ] {
        let raw = input(
            "Stop",
            json!({"last_assistant_message": format!("{filler}{end}")}),
        );
        let line = reduce(&raw).expect("an event");
        assert!(line.len() < 2 * MESSAGE_TAIL_BYTES, "{}", line.len());
        assert!(!line.contains('\n'));
        assert_eq!(parse(&line), parse(&raw));
        assert_eq!(
            parse(&line).map(|e| e.kind),
            Some(EventKind::Stopped(verdict))
        );
    }
}

#[test]
fn the_line_stays_within_its_bound() {
    // Every byte of the message and of the identifiers is escaped.
    let worst = "\u{1}".repeat(3 * MESSAGE_TAIL_BYTES);
    let raw = json!({
        "hook_event_name": "Stop",
        "session_id": worst,
        "last_assistant_message": worst,
        "background_tasks": vec![json!({}); 10_000],
    });
    let line = reduce(&raw.to_string()).expect("an event");
    assert!(line.len() <= MAX_REDUCED_BYTES, "{}", line.len());
    assert!(line.len() > 6 * (MESSAGE_TAIL_BYTES - 100));
    assert_eq!(parse(&line), parse(&raw.to_string()));
}
