//! Both ends against each other, under names of their own. The UI thread is the
//! test thread, woken through a channel.

use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    DACL_SECURITY_INFORMATION, LABEL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
};
use windows::Win32::Storage::FileSystem::{FlushFileBuffers, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT, PeekNamedPipe,
};
use windows::core::{HSTRING, PWSTR};

use super::client::{Connection, request, request_to};
use super::security::{
    Identity, Refusal, Sid, check_label, check_owner, check_process, check_server,
};
use super::server::INSTANCES;
use super::*;

/// Longer than anything here takes on a busy machine.
const PATIENCE: Duration = Duration::from_secs(10);
/// A time limit that a test lets pass, when nothing else has to happen within
/// it.
const SHORT: Duration = Duration::from_millis(150);
/// A time limit that a test lets pass while other steps of it have to stay
/// within it, also on a busy machine.
const LIMIT: Duration = Duration::from_secs(1);

fn unique_name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    format!(r"\\.\pipe\t3k-test.{}.{number}", std::process::id())
}

fn options() -> ServerOptions {
    let replies = FixedReplies {
        too_large: "too large".to_owned(),
        not_text: "not text".to_owned(),
        busy: "busy".to_owned(),
        internal: "internal".to_owned(),
    };
    let mut options = ServerOptions::new(unique_name(), replies);
    // Only the test of a limit sets a short one.
    options.limits = ServerLimits {
        request: PATIENCE,
        reply: PATIENCE,
        answer: PATIENCE,
        stop: Duration::from_millis(300),
    };
    options
}

struct Served {
    name: String,
    server: Server,
    wakes: Receiver<()>,
}

impl Served {
    fn start(options: ServerOptions) -> Self {
        let name = options.name.clone();
        let (wake, wakes) = mpsc::channel();
        let server =
            Server::start(options, move || wake.send(()).is_ok()).expect("the server starts");
        Self {
            name,
            server,
            wakes,
        }
    }

    /// The next request, waited for.
    fn next(&self) -> (String, Responder) {
        let end = Instant::now() + PATIENCE;
        loop {
            if let Some(request) = self.server.take() {
                return request;
            }
            let left = end.saturating_duration_since(Instant::now());
            self.wakes.recv_timeout(left).expect("a request arrives");
        }
    }

    fn answer(&self, expected: &str, reply: &str) {
        let (line, responder) = self.next();
        assert_eq!(line, expected);
        send_reply(responder, reply);
    }

    /// Asks and answers once: the server is well.
    fn check_health(&self) {
        let client = ask(&self.name, "are you well");
        self.answer("are you well", "yes");
        assert_eq!(client.join().expect("client"), Ok("yes".to_owned()));
    }

    fn open(&self) -> Connection {
        Connection::open(&self.name, Instant::now() + PATIENCE).expect("a connection")
    }
}

fn limits() -> Limits {
    Limits {
        connect: PATIENCE,
        total: PATIENCE,
    }
}

fn ask(name: &str, line: &str) -> JoinHandle<Result<String, ClientError>> {
    let (name, line) = (name.to_owned(), line.to_owned());
    thread::spawn(move || request(&name, &line, limits()))
}

fn accept(responder: Responder) -> Accepted {
    responder.accept().expect("still wanted")
}

fn send_reply(responder: Responder, line: &str) {
    assert_eq!(accept(responder).reply(line.to_owned()), Ok(()));
}

/// Waits until the server has read all that was written.
fn flush(connection: &Connection) {
    // SAFETY: an open handle.
    unsafe { FlushFileBuffers(connection.handle()) }.expect("flushed");
}

/// Waits until the server has disconnected, without taking what it sent.
fn until_disconnected(connection: &Connection) {
    let end = Instant::now() + PATIENCE;
    // SAFETY: an open handle; nothing is asked to be copied.
    while unsafe { PeekNamedPipe(connection.handle(), None, 0, None, None, None) }.is_ok() {
        assert!(Instant::now() < end, "still connected");
        thread::sleep(Duration::from_millis(5));
    }
}

fn until_queued(server: &Server, requests: usize) {
    let end = Instant::now() + PATIENCE;
    while server.queued() < requests {
        assert!(Instant::now() < end, "the requests are not queued");
        thread::sleep(Duration::from_millis(1));
    }
}

fn soon() -> Instant {
    Instant::now() + PATIENCE
}

#[test]
fn a_line_goes_there_and_back() {
    let served = Served::start(options());
    for text in ["zażółć gęślą jaźń 🦀👩‍💻", ""] {
        let client = ask(&served.name, text);
        served.answer(text, &format!("echo {text}"));
        assert_eq!(client.join().expect("client"), Ok(format!("echo {text}")));
    }
}

#[test]
fn long_lines_go_through_whole() {
    let served = Served::start(options());
    let question = "q".repeat(MAX_LINE);
    let reply = "r".repeat(MAX_LINE);
    let client = ask(&served.name, &question);
    served.answer(&question, &reply);
    assert_eq!(client.join().expect("client"), Ok(reply));
}

#[test]
fn two_clients_get_their_own_replies() {
    let served = Served::start(options());
    let clients = [ask(&served.name, "one"), ask(&served.name, "two")];
    let requests = [served.next(), served.next()];
    for (line, responder) in requests {
        send_reply(responder, &format!("re {line}"));
    }
    let [one, two] = clients.map(|client| client.join().expect("client"));
    assert_eq!(one, Ok("re one".to_owned()));
    assert_eq!(two, Ok("re two".to_owned()));
}

#[test]
fn one_client_more_than_there_are_instances_waits() {
    let served = Served::start(options());
    let clients: Vec<_> = (0..=INSTANCES)
        .map(|number| ask(&served.name, &number.to_string()))
        .collect();
    let held: Vec<_> = (0..INSTANCES).map(|_| served.next()).collect();
    thread::sleep(Duration::from_millis(100));
    assert!(
        served.server.take().is_none(),
        "the last one has no instance"
    );
    for (line, responder) in held {
        send_reply(responder, &line);
    }
    let (line, responder) = served.next();
    send_reply(responder, &line);
    for (number, client) in clients.into_iter().enumerate() {
        assert_eq!(client.join().expect("client"), Ok(number.to_string()));
    }
}

#[test]
fn a_client_without_a_whole_line_is_dropped() {
    let mut options = options();
    options.limits.request = LIMIT;
    let served = Served::start(options);
    let start = Instant::now();
    let silent = [&b""[..], b"half a li"].map(|sent| {
        let mut connection = served.open();
        connection.send(sent.to_vec(), soon()).expect("sent");
        connection
    });
    for mut connection in silent {
        assert_eq!(connection.receive(soon()), Err(ClientError::Dropped));
    }
    assert!(start.elapsed() >= LIMIT, "{:?}", start.elapsed());
    assert!(served.server.take().is_none());
    served.check_health();
}

#[test]
fn a_client_that_leaves_in_the_middle_of_a_line_is_forgotten() {
    let served = Served::start(options());
    for _ in 0..3 * INSTANCES {
        let mut connection = served.open();
        connection.send(b"half".to_vec(), soon()).expect("sent");
    }
    served.check_health();
    assert!(served.server.take().is_none());
}

#[test]
fn a_client_that_never_reads_is_dropped() {
    let mut options = options();
    options.limits.reply = LIMIT;
    let served = Served::start(options);
    let start = Instant::now();
    // One reply that fits the buffers of the system and one that does not.
    let deaf = [3, MAX_LINE].map(|size| {
        let mut connection = served.open();
        connection.send(b"big\n".to_vec(), soon()).expect("sent");
        served.answer("big", &"x".repeat(size));
        connection
    });
    for mut connection in deaf {
        until_disconnected(&connection);
        // What had not been read is gone with the connection.
        let read = connection.receive(soon()).map(|line| line.len());
        assert_eq!(read, Err(ClientError::Dropped));
    }
    assert!(start.elapsed() >= LIMIT, "{:?}", start.elapsed());
    served.check_health();
}

#[test]
fn a_request_that_is_too_long_is_told_so() {
    let served = Served::start(options());
    for size in [MAX_LINE + 1, 3 * MAX_LINE] {
        let client = ask(&served.name, &"x".repeat(size));
        assert_eq!(client.join().expect("client"), Ok("too large".to_owned()));
    }
    // The longest line that is allowed, with a carriage return.
    let longest = "y".repeat(MAX_LINE);
    let mut connection = served.open();
    connection
        .send(format!("{longest}\r\n").into_bytes(), soon())
        .expect("sent");
    served.answer(&longest, "fits");
    assert_eq!(connection.receive(soon()), Ok("fits".to_owned()));
}

#[test]
fn a_line_end_split_from_the_longest_line_still_fits() {
    let served = Served::start(options());
    let longest = "y".repeat(MAX_LINE);
    let mut connection = served.open();
    connection
        .send(format!("{longest}\r").into_bytes(), soon())
        .expect("sent");
    // The server has the carriage return before the line feed is written.
    flush(&connection);
    connection.send(b"\n".to_vec(), soon()).expect("sent");
    served.answer(&longest, "fits");
    assert_eq!(connection.receive(soon()), Ok("fits".to_owned()));

    // One byte that is no carriage return is one too many.
    let mut connection = served.open();
    connection
        .send(format!("{longest}y").into_bytes(), soon())
        .expect("sent");
    flush(&connection);
    connection.send(b"\n".to_vec(), soon()).expect("sent");
    assert_eq!(connection.receive(soon()), Ok("too large".to_owned()));
}

#[test]
fn a_request_that_is_not_utf_8_is_told_so() {
    let served = Served::start(options());
    let mut connection = served.open();
    connection
        .send(b"\xff\xfe\n".to_vec(), soon())
        .expect("sent");
    assert_eq!(connection.receive(soon()), Ok("not text".to_owned()));
    assert!(served.server.take().is_none());
}

#[test]
fn a_carriage_return_before_the_line_end_is_not_part_of_the_line() {
    let served = Served::start(options());
    let mut connection = served.open();
    // In two pieces, the second with more than the line.
    connection.send(b"win\r".to_vec(), soon()).expect("sent");
    connection
        .send(b"\nignored\n".to_vec(), soon())
        .expect("sent");
    served.answer("win", "ok");
    assert_eq!(connection.receive(soon()), Ok("ok".to_owned()));
}

#[test]
fn a_request_nobody_accepts_is_withdrawn() {
    let mut options = options();
    options.limits.answer = LIMIT;
    let served = Served::start(options);
    let client = ask(&served.name, "close everything");
    let (_, responder) = served.next();
    assert_eq!(client.join().expect("client"), Ok("busy".to_owned()));
    assert!(responder.accept().is_none(), "it must not be acted on");

    // One that was never taken is not handed out any more.
    let client = ask(&served.name, "forgotten");
    assert_eq!(client.join().expect("client"), Ok("busy".to_owned()));
    assert!(served.server.take().is_none());
}

#[test]
fn an_accepted_request_is_waited_for() {
    let mut options = options();
    options.limits.answer = LIMIT;
    let served = Served::start(options);
    let client = ask(&served.name, "slow");
    let accepted = accept(served.next().1);
    thread::sleep(LIMIT + LIMIT / 2);
    accepted.reply("done".to_owned()).expect("sent");
    assert_eq!(client.join().expect("client"), Ok("done".to_owned()));
}

/// Regression: a client that gave up while its request waited was not noticed,
/// and the request was acted on later. A start that had gone on to open its own
/// window then got a second one.
#[test]
fn a_request_whose_client_has_left_is_withdrawn() {
    // The limit of the server for an answer is far off, so that it cannot be
    // what withdraws the requests here.
    let mut options = options();
    options.limits.answer = 6 * PATIENCE;
    let served = Served::start(options);
    let left = |count| {
        let end = Instant::now() + PATIENCE;
        while served.server.left() < count {
            assert!(Instant::now() < end, "the client is not seen to leave");
            thread::sleep(Duration::from_millis(1));
        }
    };

    // Handed to the UI and not accepted yet.
    let mut gone = served.open();
    gone.send(b"open a window\n".to_vec(), soon())
        .expect("sent");
    let (_, responder) = served.next();
    drop(gone);
    left(1);
    assert!(responder.accept().is_none(), "it must not be acted on");

    // One that the UI has not even taken is not handed out.
    let mut gone = served.open();
    gone.send(b"another\n".to_vec(), soon()).expect("sent");
    until_queued(&served.server, 1);
    drop(gone);
    left(2);
    assert!(served.server.take().is_none());

    // What the UI has accepted stays so; its reply goes nowhere.
    let mut gone = served.open();
    gone.send(b"too late\n".to_vec(), soon()).expect("sent");
    let accepted = accept(served.next().1);
    drop(gone);
    left(3);
    assert_eq!(accepted.reply("done".to_owned()), Ok(()));

    // One that wrote on after its line is still watched.
    let mut gone = served.open();
    gone.send(b"first\n".to_vec(), soon()).expect("sent");
    let (_, responder) = served.next();
    gone.send(b"more".to_vec(), soon()).expect("sent");
    flush(&gone);
    drop(gone);
    left(4);
    assert!(responder.accept().is_none(), "it must not be acted on");

    served.check_health();
}

/// Bytes after the line do not count as leaving.
#[test]
fn a_client_that_writes_on_while_it_waits_still_gets_its_reply() {
    let served = Served::start(options());
    let mut client = served.open();
    client.send(b"first\n".to_vec(), soon()).expect("sent");
    let (_, responder) = served.next();
    client.send(b"more".to_vec(), soon()).expect("sent");
    flush(&client);
    send_reply(responder, "ok");
    assert_eq!(client.receive(soon()), Ok("ok".to_owned()));
}

#[test]
fn a_request_without_a_reply_gets_the_internal_line() {
    let served = Served::start(options());
    let client = ask(&served.name, "dropped");
    drop(served.next());
    assert_eq!(client.join().expect("client"), Ok("internal".to_owned()));

    let client = ask(&served.name, "accepted and dropped");
    drop(accept(served.next().1));
    assert_eq!(client.join().expect("client"), Ok("internal".to_owned()));

    for (reply, error) in [
        ("two\nlines".to_owned(), ReplyError::NotOneLine),
        ("x".repeat(MAX_LINE + 1), ReplyError::TooLong),
    ] {
        let client = ask(&served.name, "bad reply");
        assert_eq!(accept(served.next().1).reply(reply), Err(error));
        assert_eq!(client.join().expect("client"), Ok("internal".to_owned()));
    }
}

#[test]
fn requests_beyond_the_queue_are_answered_busy() {
    let mut options = options();
    options.queue = 1;
    let served = Served::start(options);
    let first = ask(&served.name, "first");
    served.wakes.recv_timeout(PATIENCE).expect("queued");
    let second = ask(&served.name, "second");
    assert_eq!(second.join().expect("client"), Ok("busy".to_owned()));
    served.answer("first", "ok");
    assert_eq!(first.join().expect("client"), Ok("ok".to_owned()));
}

#[test]
fn one_wake_is_on_its_way_at_a_time() {
    let served = Served::start(options());
    let clients = [ask(&served.name, "a"), ask(&served.name, "b")];
    until_queued(&served.server, 2);
    served.wakes.recv_timeout(PATIENCE).expect("a wake");
    // A second one would have been sent right after the second request.
    thread::sleep(Duration::from_millis(50));
    assert_eq!(served.wakes.try_iter().count(), 0);
    for (line, responder) in std::iter::from_fn(|| served.server.take()) {
        send_reply(responder, &line);
    }
    for client in clients {
        assert!(client.join().expect("client").is_ok());
    }
    let _client = ask(&served.name, "c");
    served
        .wakes
        .recv_timeout(PATIENCE)
        .expect("a wake after a drain");
    drop(served.next());
}

#[test]
fn the_name_has_one_server() {
    let served = Served::start(options());
    let mut second = options();
    second.name = served.name.clone();
    assert_eq!(
        Server::start(second, || true).err(),
        Some(ServerError::NameTaken)
    );
    served.check_health();

    // A name whose instances are not all in use by one server is taken as well.
    let mut lingering = options();
    lingering.limits.stop = PATIENCE;
    let mut lingering = Served::start(lingering);
    let silent = lingering.open();
    let client = ask(&lingering.name, "held");
    let accepted = accept(lingering.next().1);
    let name = lingering.name.clone();
    let stopping = thread::spawn(move || lingering.server.stop());
    // The stop has closed the instances without a reply to come.
    until_disconnected(&silent);
    let mut third = options();
    third.name = name;
    assert_eq!(
        Server::start(third, || true).err(),
        Some(ServerError::NameTaken)
    );
    accepted.reply("held no more".to_owned()).expect("sent");
    assert_eq!(
        client.join().expect("client"),
        Ok("held no more".to_owned())
    );
    stopping.join().expect("stopped");
}

#[test]
fn what_is_no_local_pipe_is_refused() {
    let mut bad = options();
    bad.name = r"C:\not-a-pipe".to_owned();
    assert!(matches!(
        Server::start(bad, || true),
        Err(ServerError::Other(_))
    ));
    let too_long = format!(r"\\.\pipe\{}", "n".repeat(257));
    for name in [
        r"\\server\pipe\x",
        r"\\.\pipe\",
        "x",
        r"\\.\pipe\..\UNC\host\share\x",
        r"\\.\pipe\..\C:\x",
        r"\\.\pipe\a\b",
        r"\\.\pipe\a/b",
        r"\\.\pipe\../x",
        r"\\.\pipe\.",
        r"\\.\pipe\..",
        r"\\.\pipe\.. ",
        &too_long,
    ] {
        let result = request(name, "hello", limits());
        assert!(
            matches!(result, Err(ClientError::Other(_))),
            "{name}: {result:?}"
        );
        let mut bad = options();
        bad.name = name.to_owned();
        assert!(
            matches!(Server::start(bad, || true), Err(ServerError::Other(_))),
            "{name}"
        );
    }
    let longest = format!(r"\\.\pipe\{}", "n".repeat(256));
    assert!(check_name(&longest).is_ok());
    let mut bad = options();
    bad.replies.busy = "two\nlines".to_owned();
    assert!(matches!(
        Server::start(bad, || true),
        Err(ServerError::Other(_))
    ));
    assert!(matches!(
        request(&unique_name(), "two\nlines", limits()),
        Err(ClientError::Other(_))
    ));
}

#[test]
fn a_missing_server_is_known_at_once() {
    let name = unique_name();
    let start = Instant::now();
    let result = request(&name, "hello", Limits::default());
    let taken = start.elapsed();
    assert_eq!(result, Err(ClientError::NotRunning));
    // Far below the limit for the connection, which is not waited for.
    assert!(taken < Duration::from_secs(1), "{taken:?}");
}

#[test]
fn a_server_that_does_not_answer_does_not_hold_the_client() {
    let served = Served::start(options());
    let name = served.name.clone();
    let client = thread::spawn(move || {
        let limits = Limits {
            connect: PATIENCE,
            total: LIMIT,
        };
        let start = Instant::now();
        (request(&name, "hello", limits), start.elapsed())
    });
    let _accepted = accept(served.next().1);
    let (result, taken) = client.join().expect("client");
    assert_eq!(result, Err(ClientError::TimedOut));
    // A wait of the system may end a timer tick early.
    assert!(taken >= LIMIT / 2 && taken < PATIENCE / 2, "{taken:?}");
}

#[test]
fn a_client_gives_up_when_no_instance_becomes_free() {
    let served = Served::start(options());
    let _held: Vec<_> = (0..INSTANCES).map(|_| served.open()).collect();
    let limits = Limits {
        connect: SHORT,
        total: PATIENCE,
    };
    let start = Instant::now();
    assert_eq!(
        request(&served.name, "hello", limits),
        Err(ClientError::Busy)
    );
    assert!(start.elapsed() < PATIENCE / 2);
}

#[test]
fn a_server_of_another_user_is_told_nothing() {
    let served = Served::start(options());
    let other = Identity {
        sid: Sid::everyone(),
        elevated: false,
    };
    let result = request_to(&served.name, "secret", limits(), &other);
    assert!(
        matches!(result, Err(ClientError::Untrusted(_))),
        "{result:?}"
    );
    served.check_health();
    assert!(served.server.take().is_none(), "the secret arrived");
}

#[test]
fn stopping_drops_a_silent_client_and_frees_the_name() {
    let mut slow_stop = options();
    slow_stop.limits.stop = PATIENCE;
    let mut served = Served::start(slow_stop);
    let mut silent = served.open();
    let waiting = ask(&served.name, "waiting");
    let (_, responder) = served.next();
    let start = Instant::now();
    served.server.stop();
    // Neither of them is waited for.
    assert!(start.elapsed() < PATIENCE / 2);
    assert_eq!(silent.receive(soon()), Err(ClientError::Dropped));
    assert_eq!(waiting.join().expect("client"), Err(ClientError::Dropped));
    assert!(responder.accept().is_none(), "nobody would hear of it");
    assert_eq!(
        request(&served.name, "hello", limits()),
        Err(ClientError::NotRunning)
    );

    let mut again = options();
    again.name = served.name.clone();
    // The silent client still has its end open.
    let next = Served::start(again);
    next.check_health();
    drop(silent);
    served.server.stop();
}

#[test]
fn stopping_lets_a_reply_under_way_arrive() {
    let mut patient = options();
    patient.limits.stop = PATIENCE;
    let mut served = Served::start(patient);
    let client = ask(&served.name, "quit");
    served.answer("quit", "bye");
    served.server.stop();
    assert_eq!(client.join().expect("client"), Ok("bye".to_owned()));
}

#[test]
fn a_server_that_left_before_the_request_was_written_allows_another_try() {
    let mut served = Served::start(options());
    let mut unchecked = served.open();
    let mut checked = served.open();
    let identity = Identity::current().expect("identity");
    checked.check(&identity).expect("our own server");
    served.server.stop();
    assert_eq!(unchecked.check(&identity), Err(ClientError::NotSent));
    assert_eq!(
        checked.send(b"hello\n".to_vec(), soon()),
        Err(ClientError::NotSent)
    );
    // No time left is the same: nothing was written.
    assert_eq!(
        unchecked.send(b"hello\n".to_vec(), Instant::now()),
        Err(ClientError::NotSent)
    );
}

#[test]
fn a_reply_that_cannot_be_used_is_a_failure_after_sending() {
    let mut long_winded = options();
    long_winded.replies.not_text = "x".repeat(MAX_LINE + 1);
    let served = Served::start(long_winded);
    let mut connection = served.open();
    connection.send(b"\xff\n".to_vec(), soon()).expect("sent");
    let result = connection.receive(soon()).map(|line| line.len());
    assert_eq!(
        result,
        Err(ClientError::Failed("the reply is too long".to_owned()))
    );
}

#[test]
fn only_errors_before_the_request_was_written_allow_another_try() {
    let text = String::new;
    for error in [
        ClientError::NotRunning,
        ClientError::Busy,
        ClientError::Untrusted(text()),
        ClientError::NotSent,
        ClientError::Other(text()),
    ] {
        assert!(error.nothing_was_sent(), "{error:?}");
    }
    for error in [
        ClientError::Dropped,
        ClientError::TimedOut,
        ClientError::Failed(text()),
    ] {
        assert!(!error.nothing_was_sent(), "{error:?}");
    }
}

#[test]
fn stopping_does_not_wait_for_a_stuck_client() {
    let limit = options().limits.stop;
    // A reply nobody reads, and an accepted request nobody answers.
    let served = Served::start(options());
    let mut deaf = served.open();
    deaf.send(b"deaf\n".to_vec(), soon()).expect("sent");
    served.answer("deaf", &"x".repeat(MAX_LINE));
    let mut mute = served.open();
    mute.send(b"mute\n".to_vec(), soon()).expect("sent");
    let accepted = accept(served.next().1);

    let start = Instant::now();
    drop(served.server);
    let taken = start.elapsed();
    assert!(taken >= limit && taken < PATIENCE / 2, "{taken:?}");
    // Answering a server that is gone does nothing.
    let _ = accepted.reply("late".to_owned());
    let mut again = options();
    again.name = served.name.clone();
    Served::start(again).check_health();
}

#[test]
fn an_idle_server_does_not_wake() {
    let served = Served::start(options());
    served.check_health();
    let end = Instant::now() + PATIENCE;
    while served.server.left() < 1 {
        assert!(Instant::now() < end, "the client is not seen to leave");
        thread::sleep(Duration::from_millis(1));
    }
    // For a signal that came while the thread was busy.
    thread::sleep(Duration::from_millis(100));
    let before = served.server.turns();
    thread::sleep(Duration::from_secs(1));
    assert_eq!(served.server.turns() - before, 0);
    assert_eq!(served.server.take_failure(), None);
}

#[test]
fn the_pipe_belongs_to_the_user_alone() {
    let served = Served::start(options());
    let connection = served.open();
    let identity = Identity::current().expect("identity");
    connection.check(&identity).expect("our own server");
    let text = descriptor_of(&connection);
    let sid = identity.sid.to_text().expect("text");
    let level = if identity.elevated { "HI" } else { "ME" };
    assert!(text.starts_with(&format!("O:{sid}")), "{text}");
    assert!(text.contains(&format!("D:P(A;;FA;;;{sid})")), "{text}");
    assert_eq!(text.matches("(A;").count(), 1, "{text}");
    assert!(text.contains(&format!("(ML;;NWNRNX;;;{level})")), "{text}");
}

/// Owner, access list and integrity label of the pipe, in the text form.
fn descriptor_of(connection: &Connection) -> String {
    let what = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION;
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let mut text = PWSTR::null();
    // SAFETY: an open handle and live out pointers. Both allocations are left
    // to the end of the test process.
    unsafe {
        GetSecurityInfo(
            connection.handle(),
            SE_KERNEL_OBJECT,
            what,
            None,
            None,
            None,
            None,
            Some(&mut descriptor),
        )
        .ok()
        .expect("read back");
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            what,
            &mut text,
            None,
        )
        .expect("as text");
        text.to_string().expect("UTF-16")
    }
}

#[test]
fn the_default_name_tells_session_user_and_elevation_apart() {
    let name = default_name().expect("name");
    let identity = Identity::current().expect("identity");
    let sid = identity.sid.to_text().expect("text");
    assert!(name.starts_with(r"\\.\pipe\"), "{name}");
    assert!(name.contains(&format!(".{sid}")), "{name}");
    assert_eq!(name.ends_with(".admin"), identity.elevated);
    assert_ne!(name_of(1, &sid, false), name_of(2, &sid, false));
    assert_ne!(name_of(1, &sid, false), name_of(1, &sid, true));
    assert!(check_name(&name).is_ok());
}

/// The hub is what wakes the UI thread of the application.
#[test]
fn the_server_wakes_the_hub_once_for_waiting_requests() {
    use crate::win32::hub::Hub;
    use crate::win32::window::{pump, wait};

    thread::spawn(|| {
        let hub = Hub::create().expect("hub");
        let waker = hub.request_waker();
        let options = options();
        let name = options.name.clone();
        let server = Server::start(options, move || waker.post()).expect("server");
        let clients = [ask(&name, "a"), ask(&name, "b")];
        until_queued(&server, 2);
        thread::sleep(Duration::from_millis(50));
        let mut messages = 0;
        wait(None, Some(PATIENCE)).expect("wait");
        assert!(pump(&mut messages));
        assert_eq!(messages, 1);
        for (line, responder) in std::iter::from_fn(|| server.take()) {
            send_reply(responder, &line);
        }
        for client in clients {
            assert!(client.join().expect("client").is_ok());
        }
    })
    .join()
    .expect("the UI thread");
}

#[test]
fn a_panic_of_the_server_thread_is_told_to_the_ui() {
    let options = options();
    let name = options.name.clone();
    let (wake, wakes) = mpsc::channel();
    let first = AtomicBool::new(true);
    let server = Server::start(options, move || {
        assert!(
            !first.swap(false, Ordering::SeqCst),
            "injected panic of the pipe thread"
        );
        wake.send(()).is_ok()
    })
    .expect("the server starts");
    assert_eq!(server.take_failure(), None);
    let client = ask(&name, "boom");
    wakes
        .recv_timeout(PATIENCE)
        .expect("a wake for the failure");
    let failure = server.take_failure().expect("recorded");
    assert!(failure.contains("control pipe"), "{failure}");
    assert_eq!(client.join().expect("client"), Err(ClientError::Dropped));
    assert!(server.take().is_none(), "it must not be acted on");
    drop(server);
    assert_eq!(
        request(&name, "hello", limits()),
        Err(ClientError::NotRunning)
    );
}

fn refused(result: Result<(), Refusal>, why: &str) {
    match result {
        Err(Refusal::Untrusted(reason)) => assert!(reason.contains(why), "{reason}"),
        Err(Refusal::Gone) => panic!("the server is gone, not refused: {why}"),
        Ok(()) => panic!("not refused: {why}"),
    }
}

#[test]
fn each_check_of_the_server_refuses_on_its_own() {
    let served = Served::start(options());
    let connection = served.open();
    let pipe = connection.handle();
    let me = Identity::current().expect("identity");
    let stranger = Identity {
        sid: Sid::everyone(),
        elevated: me.elevated,
    };
    assert!(check_owner(pipe, &me).is_ok());
    assert!(check_label(pipe, &me).is_ok());
    assert!(check_process(pipe, &me).is_ok());
    assert!(check_server(pipe, &me).is_ok());
    refused(check_owner(pipe, &stranger), "belongs to another user");
    refused(check_process(pipe, &stranger), "runs as another user");

    // An elevated caller asks more of the server than a test that is not
    // elevated can give it.
    if !me.elevated {
        let elevated = Identity {
            sid: Identity::current().expect("identity").sid,
            elevated: true,
        };
        assert!(check_owner(pipe, &elevated).is_ok());
        refused(check_process(pipe, &elevated), "is not elevated");
        refused(check_label(pipe, &elevated), "too low");
        refused(check_server(pipe, &elevated), "too low");
    }
}

/// The server end of one instance, with the security descriptor of `sddl`, or
/// with the default one.
fn bare_pipe(name: &str, sddl: Option<&str>) -> OwnedHandle {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    if let Some(sddl) = sddl {
        // SAFETY: a NUL-terminated string and a live out pointer. The
        // allocation is left to the end of the test process.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &HSTRING::from(sddl),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .expect("a descriptor");
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: a NUL-terminated name, and attributes alive for the call; a null
    // descriptor stands for the default one. The new handle has no other owner.
    unsafe {
        let handle = CreateNamedPipeW(
            &HSTRING::from(name),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            1,
            4096,
            4096,
            0,
            Some(&attributes),
        );
        assert!(
            !handle.is_invalid(),
            "{:?}",
            windows::core::Error::from_thread()
        );
        OwnedHandle::from_raw_handle(handle.0)
    }
}

/// A process of low integrity can make a pipe of this user, but only one whose
/// label is low.
#[test]
fn a_pipe_without_a_label_of_medium_integrity_is_not_trusted() {
    let me = Identity::current().expect("identity");
    let sid = me.sid.to_text().expect("text");
    let labelled = |level: &str| format!("D:(A;;GA;;;{sid})S:(ML;;NW;;;{level})");

    for (sddl, why) in [
        (None, "no integrity label"),
        (Some(labelled("LW")), "too low"),
    ] {
        let name = unique_name();
        let _server = bare_pipe(&name, sddl.as_deref());
        let connection = Connection::open(&name, soon()).expect("a connection");
        // Without a label there is not so much as an empty list of them.
        let text = descriptor_of(&connection);
        assert_eq!(text.contains("S:"), sddl.is_some(), "{text}");
        refused(check_label(connection.handle(), &me), why);
        assert!(
            matches!(connection.check(&me), Err(ClientError::Untrusted(_))),
            "{why}"
        );
    }
    // Only the label makes the difference.
    if !me.elevated {
        let name = unique_name();
        let _server = bare_pipe(&name, Some(&labelled("ME")));
        let connection = Connection::open(&name, soon()).expect("a connection");
        assert!(check_label(connection.handle(), &me).is_ok());
    }
}

/// Which name of the environment a process goes by, elevated or not.
#[test]
fn a_name_of_the_other_elevation_or_of_a_program_that_is_gone_is_left_out() {
    let own = |elevated| OwnNames::of(1, "S-1-5-21-7", elevated);
    let plain = own(false).default_name().to_owned();
    let admin = own(true).default_name().to_owned();
    assert_eq!(admin, format!("{plain}.admin"));
    let other = r"\\.\pipe\project-a";
    for elevated in [false, true] {
        let (mine, theirs) = if elevated {
            (&admin, &plain)
        } else {
            (&plain, &admin)
        };
        let uses = |name: &str, served| own(elevated).uses(name, |_| served);
        // Its own default and names of other making are taken as they are.
        for kept in [
            mine.as_str(),
            other,
            &format!("{other}.12"),
            &format!("{mine}.x"),
        ] {
            assert!(uses(kept, false), "{elevated} {kept}");
        }
        // Never a name of the other side, served or not, however spelled.
        for name in [
            theirs.clone(),
            format!("{theirs}.12"),
            theirs.to_uppercase(),
            format!("{theirs}."),
            format!("{theirs}.12. "),
        ] {
            assert!(!uses(&name, true), "{elevated} {name}");
        }
        // A second program of this side: only while it is there.
        let second = format!("{mine}.12");
        assert!(uses(&second, true));
        assert!(!uses(&second, false));
        assert!(!uses(&second.to_uppercase(), false));
        assert!(!uses(&format!("{second}."), false));
    }
}

#[test]
fn a_served_name_is_seen_without_a_connection() {
    let mut served = Served::start(options());
    assert!(client::is_served(&served.name));
    let _held: Vec<_> = (0..INSTANCES).map(|_| served.open()).collect();
    assert!(client::is_served(&served.name), "all instances in use");
    served.server.stop();
    assert!(!client::is_served(&served.name));
}
