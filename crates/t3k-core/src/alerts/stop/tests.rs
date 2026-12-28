use super::Verdict::{Background, Done, Marker, Question};
use super::*;

const QUIET: bool = false;
const BUSY: bool = true;

#[test]
fn the_last_message_of_a_turn_is_classified() {
    #[rustfmt::skip]
    let rows: &[(&str, &str, bool, Verdict)] = &[
        // The wait marker.
        ("marker alone", "[CZEKAM]", QUIET, Marker),
        ("marker after text", "Zrobione.\n\n[CZEKAM]", QUIET, Marker),
        ("marker, blank lines and spaces after", "Gotowe.\n  [CZEKAM]  \n\n   \n", QUIET, Marker),
        ("marker in bold", "Which file?\n**[CZEKAM]**", QUIET, Marker),
        ("marker in code marks", "Done.\n`[CZEKAM]`", QUIET, Marker),
        ("marker in underscores, spaced", "Done.\n __ [CZEKAM] __ ", QUIET, Marker),
        ("marker with background tasks", "Czekam.\n[CZEKAM]", BUSY, Marker),
        ("marker not on the last line", "[CZEKAM]\nAll done.", QUIET, Done),
        ("marker not last, a question decides", "[CZEKAM]\n\nCzy tak?", QUIET, Question),
        ("marker within a line", "End with [CZEKAM]", QUIET, Done),
        ("marker in a closed block", "Example:\n```\n[CZEKAM]\n```", QUIET, Done),
        ("marker in an open block", "Example:\n```\n[CZEKAM]", QUIET, Done),
        ("marker before a stray fence", "[CZEKAM]\n```", QUIET, Done),
        ("marker after a block", "```\nls\n```\n[CZEKAM]", QUIET, Marker),
        ("marker quoted", "> [CZEKAM]", QUIET, Done),
        // Nothing to say.
        ("empty", "", QUIET, Done),
        ("empty with background tasks", "", BUSY, Background),
        ("white space only", " \n\t\n  ", QUIET, Done),
        ("plain statement", "I fixed the bug and ran the tests.", QUIET, Done),
        // Questions.
        ("Polish question", "Czy mam kontynuować?", QUIET, Question),
        ("Polish choice", "Mam dwie propozycje. Którą opcję wybierasz?", QUIET, Question),
        ("English question", "Should I commit this?", QUIET, Question),
        ("not the last sentence", "Done.\n\nShould I push? I can also wait.", QUIET, Question),
        ("only in an earlier paragraph", "Why did it fail? A typo.\n\nIt is fixed now.", QUIET, Done),
        ("question, then options", "Which one do you prefer?\n\n- the first\n- the second", QUIET, Question),
        ("question, then numbered options", "Co robimy?\n\n1. Scalamy\n2) Czekamy", QUIET, Question),
        ("question, then lettered options", "Wybierz, proszę. Która?\n\na) ta\nb) tamta", QUIET, Question),
        ("question, then bold options", "Which way?\n\n**A)** left\n**B)** right", QUIET, Question),
        ("question, then lettered with periods", "Which one?\n\nA. keep it\nB. drop it", QUIET, Question),
        ("question, then bold with periods", "Which one?\n\n**A.** keep it\n**B.** drop it", QUIET, Question),
        ("question, then marks before the period", "Which one?\n\n**A**. keep it\n_B_) drop it", QUIET, Question),
        ("question, then a table", "Który wariant wybierasz?\n\n| Wariant | Koszt |\n|---|---|\n| A | 1 |", QUIET, Question),
        ("question, table, then options", "Which?\n\n| a |\n|---|\n\n- one", QUIET, Question),
        ("table after a statement", "Results:\n\n| a | 1 |", QUIET, Done),
        ("table, then a statement", "Which?\n\n| a |\n\nI would take a.", QUIET, Done),
        ("small letter with a period", "Why? So.\n\ne. g. this", QUIET, Done),
        ("question, then a loose list", "Which?\n\n1. one\n\n   more on one\n\n2. two", QUIET, Question),
        ("list with its own question", "Notes:\n\n- tests pass\n- should I also release?", QUIET, Question),
        ("list in the question's paragraph", "Which?\n- a\n- b", QUIET, Question),
        ("list after a statement", "Why? Because.\n\nChanged:\n\n- one\n- two", QUIET, Done),
        ("options, then a statement", "Which?\n\n- a\n- b\n\nI would take a.", QUIET, Done),
        ("list alone", "- one\n- two", QUIET, Done),
        ("heading", "## Co dalej?", QUIET, Question),
        ("heading as the last line", "All built.\n\n## Ship it?", QUIET, Question),
        ("heading, then a rule", "## Ship it?\n\n---", QUIET, Question),
        ("heading over a list", "## Why did the build fail?\n\n- missing lib\n- added it", QUIET, Done),
        ("heading over its answer", "## Why did it fail?\nA typo.", QUIET, Done),
        ("heading over a block", "## What ran?\n\n```\nls\n```", QUIET, Done),
        ("heading over a table", "## Which failed?\n\n| a |", QUIET, Done),
        ("heading, then a question", "## Why?\nA typo. Commit?", QUIET, Question),
        ("hash that is no heading", "#1 is done, ok?\nYes.", QUIET, Question),
        ("block quote", "> Do you want me to go on?", QUIET, Question),
        ("block quote, then an empty quote line", "> Go on?\n>", QUIET, Question),
        ("table row", "| Step | Note |\n|---|---|\n| rename | really? |", QUIET, Question),
        ("horizontal rule at the end", "Czy tak?\n\n---", QUIET, Question),
        ("question, then a block", "Czy uruchomić to?\n\n```sh\nnpm test\n```", QUIET, Question),
        // Code.
        ("question in a block only", "```\nContinue?\n```", QUIET, Done),
        ("a block only, tildes", "~~~text\nreally?\n~~~", QUIET, Done),
        ("statement, then a block", "Here it is.\n\n```rust\nlet a = b? ;\n// why ?\n```", QUIET, Done),
        ("open block to the end", "Output:\n```\nProceed?", QUIET, Done),
        ("shorter fence does not close", "````\n```\nwhy?\n````", QUIET, Done),
        ("other fence does not close", "```\n~~~\nwhy?\n```", QUIET, Done),
        ("block in a list", "Run:\n\n- ```\n  why?\n  ```", QUIET, Done),
        ("block in a quote", "> ```\n> why?\n> ```", QUIET, Done),
        ("the end of a quote ends its block", "> ```\n> code\n\nGo on?", QUIET, Question),
        ("three backticks in a line are no fence", "```a?b```\n\nOk?", QUIET, Question),
        ("inline code", "The pattern is `a?` and `b ?`.", QUIET, Done),
        ("double backticks", "Use ``a ` ? `` here.", QUIET, Done),
        ("code over two lines", "The text `why\n? ` is kept.", QUIET, Done),
        ("unmatched backtick", "A ` stays. Ok?", QUIET, Question),
        ("question about code", "Czy usunąć `foo`?", QUIET, Question),
        ("Rust types in code", "It returns `Option<T>?` now.", QUIET, Done),
        ("Rust operator", "Added let x = f()?; and y?.len() there.", QUIET, Done),
        ("optional member", "The field name?: string is new.", QUIET, Done),
        ("ternary", "It is x ? y : z now.", QUIET, Done),
        ("spaced mark without a colon", "So what now ?", QUIET, Question),
        ("coalescing operator", "Falls back with value ?? default.", QUIET, Done),
        ("coalescing at a line end", "The operator is ??\nhere.", QUIET, Done),
        ("untracked files", "?? src/new.rs", QUIET, Done),
        ("spaced operators", "Use the ?. and ?: operators.", QUIET, Done),
        ("two marks", "Serio??", QUIET, Question),
        ("mark in a word", "Files match file?.txt and colou?r.", QUIET, Done),
        ("HTML", "<a href=\"page?x=1\">link</a> is <b>ready</b>.", QUIET, Done),
        ("HTML around a question", "<p>Continue?</p>", QUIET, Question),
        // URLs.
        ("URL with a query", "See https://example.com/s?q=rust&p=2 for details.", QUIET, Done),
        ("URL with a query, then a question", "See https://example.com/?q=1. Is that right?", QUIET, Question),
        ("question ending in a URL", "Czy otworzyć https://example.com?", QUIET, Question),
        ("URL without a scheme", "It is at www.example.com/a?b=c now.", QUIET, Done),
        ("file URL", "Written to file:///tmp/a?b now.", QUIET, Done),
        ("markdown link", "Read [the docs](https://example.com/a?lang=pl).", QUIET, Done),
        ("URL with an empty query inside", "https://example.com/a?#top is the link.", QUIET, Done),
        // What may follow the mark.
        ("before a parenthesis", "I can do it (shall I?)", QUIET, Question),
        ("before a quote", "He asked \"why?\"", QUIET, Question),
        ("in Polish quotes", "Pytanie brzmi: „czy już?”", QUIET, Question),
        ("before emphasis", "**Czy tak?**", QUIET, Question),
        ("before an emoji", "Czy mam kontynuować?🙂", QUIET, Question),
        ("before a space and an emoji", "Gotowe do scalenia? 🚀", QUIET, Question),
        ("several marks", "Naprawdę???", QUIET, Question),
        ("with an exclamation mark", "Serio?!", QUIET, Question),
        ("full-width mark", "続けますか？はい。", QUIET, Question),
        // Line ends and tabs.
        ("hard break", "Czy tak?\\", QUIET, Question),
        ("hard break inside", "Czy tak?\\\nDaj znać.", QUIET, Question),
        ("hard break after a URL", "Open https://example.com?\\", QUIET, Question),
        ("CRLF question", "Gotowe.\r\n\r\nCzy tak?\r\n", QUIET, Question),
        ("CRLF marker", "Gotowe.\r\n[CZEKAM]\r\n", QUIET, Marker),
        ("CRLF paragraphs", "Why? So.\r\n\r\nDone.\r\n", QUIET, Done),
        ("tabs", "Options?\n\n\t- one\n\t- two", QUIET, Question),
        // Background tasks.
        ("statement with background tasks", "The build runs.", BUSY, Background),
        ("question with background tasks", "The build runs. Should I wait?", BUSY, Question),
        ("waiting for other sessions", "Waiting for the other sessions to finish.", BUSY, Background),
        ("Polish wait for others", "Czekam, aż pozostałe sesje skończą.", BUSY, Background),
        ("the same without tasks", "Waiting for the other sessions to finish.", QUIET, Done),
    ];
    for &(name, message, background, expected) in rows {
        assert_eq!(
            classify(message, background, DEFAULT_WAIT_MARKER),
            expected,
            "{name}: {message:?}"
        );
    }
}

#[test]
fn the_marker_is_the_users_and_may_be_off() {
    assert_eq!(classify("ok\nWAIT", false, "WAIT"), Marker);
    assert_eq!(classify("ok\nWAIT", false, " WAIT "), Marker);
    assert_eq!(classify("ok\n__WAIT__", false, "__WAIT__"), Marker);
    assert_eq!(classify("ok\n[CZEKAM]", false, "WAIT"), Done);
    for off in ["", "  "] {
        assert_eq!(classify("ok\n\n", false, off), Done);
        assert_eq!(classify("**", false, off), Done);
    }
}

#[test]
fn a_short_message_is_not_cut() {
    let message = "a".repeat(MESSAGE_TAIL_BYTES);
    assert!(matches!(tail(&message), Cow::Borrowed(t) if t == message));
}

#[test]
fn a_cut_starts_at_a_line_and_keeps_characters_whole() {
    let lines = "zażółć gęślą jaźń\n".repeat(3000);
    let cut = tail(&lines);
    assert!(cut.len() <= MESSAGE_TAIL_BYTES);
    assert!(cut.len() > MESSAGE_TAIL_BYTES - 100);
    assert!(cut.starts_with("zażółć"));
    assert!(lines.ends_with(&*cut));

    // One line without an end: cut within it.
    for shift in 0..4 {
        let line = format!("{}{}", "🚀".repeat(10_000), "a".repeat(shift));
        let cut = tail(&line);
        assert!(cut.len() <= MESSAGE_TAIL_BYTES && cut.len() > MESSAGE_TAIL_BYTES - 100);
        assert!(line.ends_with(&*cut));
    }

    // The only line break in reach is the last byte: the line stays.
    let line = format!("{}\n\n", "a".repeat(40_000));
    assert!(tail(&line).len() > MESSAGE_TAIL_BYTES - 100);
}

/// A cut inside a code block gives the same verdict as the whole message.
#[test]
fn a_cut_inside_a_block_opens_it_again() {
    let code = "let value = maybe? ;\n".repeat(2000);
    let long_fence = "`".repeat(100);
    for (open, close) in [
        ("```rust", "```"),
        ("~~~~", "~~~~"),
        ("> ```", "> ```"),
        ("- ````", "  ````"),
        (long_fence.as_str(), long_fence.as_str()),
    ] {
        let body = if open.starts_with('>') {
            code.replace("let", "> let")
        } else {
            code.clone()
        };
        for (after, expected) in [("Shall I go on?", Question), ("All done.", Done)] {
            let message = format!("Before.\n{open}\n{body}{close}\n\n{after}");
            let cut = tail(&message);
            assert!(cut.len() <= MESSAGE_TAIL_BYTES);
            assert_eq!(tail(&cut), cut, "cutting again changes nothing");
            for text in [&*cut, message.as_str()] {
                assert_eq!(
                    classify(text, false, DEFAULT_WAIT_MARKER),
                    expected,
                    "{open}"
                );
            }
        }
        // Cut in a block that never ends.
        let message = format!("Before.\n{open}\n{body}");
        assert_eq!(classify(&tail(&message), false, DEFAULT_WAIT_MARKER), Done);
    }
}

/// Long runs of the characters that are searched for.
#[test]
fn hostile_messages_are_classified() {
    for piece in [
        "?", "`", "` ", "``` ", "?)", " ? ", "> ", "- ", "://", "www.",
    ] {
        let message = piece.repeat(MESSAGE_TAIL_BYTES / piece.len());
        classify(&message, false, DEFAULT_WAIT_MARKER);
        classify(&format!("{message}\n\n{message}"), true, "?");
    }
}
