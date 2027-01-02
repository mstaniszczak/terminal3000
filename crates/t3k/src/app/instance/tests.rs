use std::cell::RefCell;
use std::thread;
use std::time::{Duration, Instant};

use t3k_core::control::{Action, ErrorCode, Request};

use super::*;
use crate::app::preferences::{Editor, Preferences};
use crate::frame::recovery::DeviceKind;
use crate::platform::types::ServerLimits;

/// What a bare start did, step by step, against claims and answers that are
/// given in order.
fn decided(
    claims: &[Result<(), ServerError>],
    answers: &[Asked],
) -> (Decided<String>, Vec<String>) {
    let steps = RefCell::new(Vec::new());
    let (mut claims, mut answers) = (claims.iter(), answers.iter());
    let decided = decide(
        "pipe",
        7,
        |name| {
            steps.borrow_mut().push(format!("claim {name}"));
            let claim = claims.next().expect("a claim").clone();
            claim.map(|()| name.to_owned())
        },
        |_| {
            steps.borrow_mut().push("ask".to_owned());
            answers.next().expect("an answer").clone()
        },
        |_| {},
    );
    (decided, steps.into_inner())
}

const TAKEN: Result<(), ServerError> = Err(ServerError::NameTaken);

#[test]
fn the_first_program_serves_and_the_next_hands_over() {
    let (first, steps) = decided(&[Ok(())], &[]);
    assert_eq!(first, Decided::Serve("pipe".to_owned()));
    assert_eq!(steps, ["claim pipe"]);
    let (second, _) = decided(&[TAKEN], &[Asked::Opened]);
    assert_eq!(second, Decided::HandedOver);
}

#[test]
fn a_program_that_does_not_take_the_request_is_not_asked_again() {
    let claims = [TAKEN, Ok(())];
    let (alone, steps) = decided(&claims, &[Asked::Unready]);
    assert_eq!(alone, Decided::Alone(Some("pipe.7".to_owned()), None));
    assert_eq!(steps, ["claim pipe", "ask", "claim pipe.7"]);
}

fn unique(tag: &str) -> String {
    format!(r"\\.\pipe\t3k-instance-{}-{tag}", std::process::id())
}

/// A server that nothing takes requests from stands for a program whose window
/// loop hangs.
#[test]
fn a_program_that_hangs_does_not_keep_a_start_from_its_window() {
    let name = unique("hung");
    let _hung = Claim::new(&name).expect("the name");
    let started = Instant::now();
    let bare = bare_start(Ok(name.clone()), false).expect("a window");
    let taken = started.elapsed();
    assert!(
        taken < ServerLimits::default().answer + Duration::from_secs(3),
        "{taken:?}"
    );
    let Bare::Run(Serve::Claimed(claim, None)) = bare else {
        panic!("not a program of its own");
    };
    assert_eq!(claim.name, format!("{name}.{}", std::process::id()));
}

#[test]
fn what_waits_at_a_program_that_is_refused_is_told_to_try_again() {
    let name = unique("refused");
    let claim = Claim::new(&name).expect("the name");
    let ask = |action| {
        let request = Request {
            id: "c1".to_owned(),
            from: None,
            cwd: None,
            action,
        };
        let (name, line) = (name.clone(), request.to_line());
        let asking = thread::spawn(move || client::request(&name, &line, Limits::default()));
        // In the queue before the next one, which nothing can tell from here.
        thread::sleep(Duration::from_millis(300));
        asking
    };
    let mut unknown = pane(true);
    unknown.shell = Some(ShellRef::Profile("project-a".to_owned()));
    let refused = ask(Action::NewWindow { pane: unknown });
    let waiting = ask(Action::NewWindow { pane: pane(true) });
    let shell = ShellCommand::new(r"C:\Windows\System32\cmd.exe", [""; 0]);
    let resolve = |_: &ShellRef| {
        Err(ResolveError::Unknown {
            name: "project-a".to_owned(),
            known: Vec::new(),
        })
    };
    let settings = Settings::default();
    let begin = wait_for_start(claim, &settings, &shell, resolve, FIRST_REQUEST);
    assert!(matches!(begin, Ok(Begin::Ended("refused"))));
    let outcome = |asking: thread::JoinHandle<Result<String, ClientError>>| {
        let line = asking.join().expect("the client").expect("a reply");
        let reply = Reply::parse(&line).expect("a reply");
        // Also of a request that is told of the end without being read.
        assert_eq!(reply.id, "c1");
        reply.outcome
    };
    let code = |asking| outcome(asking).map_err(|failure| failure.code).err();
    assert_eq!(code(refused), Some(ErrorCode::UnknownShell));
    assert_eq!(code(waiting), Some(ErrorCode::Closing));
}

/// The request of a command and the program it started, taken as far as the
/// opening of the application.
fn started_with(
    tag: &str,
) -> (
    Claim,
    Accepted,
    thread::JoinHandle<Result<String, ClientError>>,
) {
    let name = unique(tag);
    let claim = Claim::new(&name).expect("the name");
    let asking = thread::spawn(move || client::request(&name, "{}", Limits::default()));
    let started = Instant::now();
    let caller = loop {
        if let Some((_, responder)) = claim.server.take() {
            break responder.accept().expect("a caller that waits");
        }
        assert!(started.elapsed() < Duration::from_secs(10), "no request");
        thread::sleep(Duration::from_millis(5));
    };
    (claim, caller, asking)
}

/// The application cannot be opened before there is any window: there is none
/// to open. The caller must hear why, and not just lose the connection.
#[test]
fn a_caller_is_told_why_the_program_could_not_open() {
    let (claim, caller, asking) = started_with("unopened");
    let content = Content {
        id: "c1".to_owned(),
        layout: Layout {
            windows: Vec::new(),
        },
        launches: Vec::new(),
        activate: false,
        whole: true,
    };
    let system = crate::platform::system_directory().expect("the system");
    let preferences = Preferences::built_in(Editor::Recorded(Vec::new()), &system);
    let shell = preferences.shell().clone();
    let settings = crate::app::Settings {
        shells: vec![shell.clone()],
        cells: crate::app::START_GRID,
        device: DeviceKind::Warp,
        activate: false,
        clipboard: crate::app::ClipboardChoice::Private(None),
        trace_input: false,
        preferences,
        serve: Serve::Claimed(claim, Some(Box::new(First { content, caller }))),
    };
    let opened = crate::app::start_tabs(settings, 1, 1, (1, 1), shell);
    let reason = opened.err().expect("nothing to open");
    let line = asking.join().expect("the client").expect("a reply");
    let failure = Reply::parse(&line)
        .expect("a reply")
        .outcome
        .expect_err("a refusal");
    assert_eq!(failure.code, ErrorCode::Internal);
    assert!(failure.message.ends_with(&reason), "{}", failure.message);
}

#[test]
fn a_failure_of_the_running_program_is_told_apart_from_one_of_its_start() {
    let error = || "why".to_owned();
    let start = opened_then_run(Err::<(), _>(error()), |()| Ok(()));
    assert_eq!(start, Err(InstanceError::Start(error())));
    let running = opened_then_run(Ok(()), |()| Err(error()));
    assert_eq!(running, Err(InstanceError::Running(error())));
    assert_eq!(opened_then_run(Ok(()), |()| Ok(())), Ok(()));
}

#[test]
fn a_program_that_is_closing_is_waited_out() {
    let (took_over, steps) = decided(&[TAKEN, Ok(())], &[Asked::NotThere]);
    assert_eq!(took_over, Decided::Serve("pipe".to_owned()));
    assert_eq!(steps, ["claim pipe", "ask", "claim pipe"]);
}

#[test]
fn after_three_new_starts_the_program_stands_alone() {
    let claims = [TAKEN, TAKEN, TAKEN, TAKEN, Ok(())];
    let answers = [const { Asked::NotThere }; 4];
    let (alone, steps) = decided(&claims, &answers);
    assert_eq!(alone, Decided::Alone(Some("pipe.7".to_owned()), None));
    assert_eq!(steps.iter().filter(|step| *step == "ask").count(), 4);
}

#[test]
fn a_name_of_somebody_else_is_left_alone_and_said() {
    let stranger = Asked::Stranger("not ours".to_owned());
    let (alone, steps) = decided(&[TAKEN], &[stranger]);
    assert_eq!(alone, Decided::Alone(None, Some("not ours".to_owned())));
    assert_eq!(steps, ["claim pipe", "ask"]);
    let untrusted = asked(Err(ClientError::Untrusted("another user".to_owned())));
    assert!(matches!(untrusted, Asked::Stranger(why) if why.contains("another user")));
}

#[test]
fn a_request_that_may_have_been_acted_on_is_not_repeated() {
    // The program is gone, and its window with it: this one takes over.
    let (took_over, _) = decided(&[TAKEN, Ok(())], &[Asked::Dropped]);
    assert_eq!(took_over, Decided::Serve("pipe".to_owned()));
    let (kept, steps) = decided(&[TAKEN, TAKEN], &[Asked::Dropped]);
    assert!(matches!(kept, Decided::Failed(_)));
    assert_eq!(steps, ["claim pipe", "ask", "claim pipe"]);
    let (failed, _) = decided(&[TAKEN], &[Asked::Failed("why".to_owned())]);
    assert_eq!(failed, Decided::Failed("why".to_owned()));
}

#[test]
fn replies_and_errors_are_told_apart() {
    let reply = |code| asked(Ok(Reply::failure("c1", code, "x").to_line()));
    assert_eq!(reply(ErrorCode::Closing), Asked::NotThere);
    assert_eq!(reply(ErrorCode::Busy), Asked::Unready);
    assert_eq!(reply(ErrorCode::Internal), Asked::Failed("x".to_owned()));
    for gone in [ClientError::NotRunning, ClientError::NotSent] {
        assert_eq!(asked(Err(gone)), Asked::NotThere);
    }
    // Never told to act: a window of its own is the only one.
    for hung in [ClientError::Busy, ClientError::Silent] {
        assert_eq!(asked(Err(hung)), Asked::Unready);
    }
    // Regression: a start that had given up on a program that then carried the
    // request out opened a second window.
    let late = asked(Err(ClientError::TimedOut));
    assert!(matches!(late, Asked::Failed(_)), "{late:?}");
}

fn first(action: Action, cwd: Option<&str>) -> FirstRequest {
    let request = Request {
        id: "c1".to_owned(),
        from: None,
        cwd: cwd.map(str::to_owned),
        action,
    };
    let shell = ShellCommand::new(r"C:\Windows\System32\cmd.exe", [""; 0]);
    let settings = Settings::default();
    let resolve = |_: &ShellRef| {
        Err(ResolveError::Unknown {
            name: "project-a".to_owned(),
            known: Vec::new(),
        })
    };
    first_request(&request.to_line(), &settings, &shell, resolve)
}

fn pane(focus: bool) -> Box<PaneSpec> {
    Box::new(PaneSpec {
        name: Some("tests".to_owned()),
        color: None,
        jump: None,
        focus,
        shell: None,
        cwd: None,
        run: None,
    })
}

fn content(request: FirstRequest) -> Box<Content> {
    match request {
        FirstRequest::Start(content) => content,
        other => panic!("not a start: {other:?}"),
    }
}

#[test]
fn a_new_window_or_tab_is_the_one_window_of_the_start() {
    let window = content(first(
        Action::NewWindow { pane: pane(false) },
        Some(r"D:\work\project-a"),
    ));
    assert_eq!(window.layout.windows.len(), 1);
    assert_eq!(window.launches.len(), 1);
    assert!(!window.activate && !window.whole);
    let folder = super::super::requests::Folder::TypedIn(r"D:\work\project-a".to_owned());
    assert_eq!(window.launches[0].folder, folder);
    let tab = content(first(
        Action::NewTab {
            window: None,
            tab_name: Some("work".to_owned()),
            tab_color: None,
            pane: pane(true),
        },
        None,
    ));
    let tabs = &tab.layout.windows[0].tabs;
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].name.as_deref(), Some("work"));
    assert!(tab.activate);
}

#[test]
fn a_layout_is_the_whole_start_and_a_refused_one_ends_it() {
    let text = r#"{"version":1,"windows":[{"tabs":[{"root":{"name":"a"}}]},
        {"tabs":[{"root":{"name":"b"}}]}]}"#;
    let open = |text: &str| Action::Open {
        text: text.to_owned(),
        layout: t3k_core::layout::parse(text.as_bytes(), &Settings::default())
            .ok()
            .map(Box::new),
        title: None,
    };
    let opened = content(first(open(text), Some(r"D:\work")));
    assert_eq!(opened.layout.windows.len(), 2);
    assert_eq!(opened.launches.len(), 2);
    assert!(opened.activate && opened.whole);
    assert!(matches!(first(open("{"), None), FirstRequest::Refused(_)));
    let mut unknown = pane(true);
    unknown.shell = Some(ShellRef::Profile("project-a".to_owned()));
    let refused = first(Action::NewWindow { pane: unknown }, None);
    assert!(matches!(refused, FirstRequest::Refused(_)));
}

#[test]
fn what_needs_something_open_does_not_start_the_program() {
    for action in [
        Action::SaveLayout { window: None },
        Action::Focus(t3k_core::control::FocusTarget::Jump(1)),
    ] {
        assert!(matches!(first(action, None), FirstRequest::NotYet(_)));
    }
}
