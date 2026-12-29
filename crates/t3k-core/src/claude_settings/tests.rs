//! The merging of hooks into settings files, case by case: the text before, the
//! operation and the exact text after. Most cases use a table of two events, so
//! that the whole result can be written out.

use super::*;

const COMMAND: &str = r"C:\t\t3k.exe";
const NAMES: &[&str] = &["t3k.exe"];
const INSTALL: Operation<'static> = Operation::Install { command: COMMAND };
const TABLE: &[HookEvent] = &[every("Stop"), only("PreToolUse", "AskUserQuestion")];

/// The hook of [`COMMAND`] as it is written.
const HANDLER: &str = r#"{
  "type": "command",
  "command": "C:\\t\\t3k.exe",
  "args": [
    "hook"
  ],
  "timeout": 5,
  "async": true
}"#;

/// `template` with every line that holds only `H` or `H,` replaced by
/// [`HANDLER`] at the indentation of that line.
fn fill(template: &str) -> String {
    let lines: Vec<String> = template
        .split('\n')
        .map(|line| {
            let word = line.trim_start_matches([' ', '\t']);
            let comma = match word {
                "H" => "",
                "H," => ",",
                _ => return line.to_owned(),
            };
            let indent = &line[..line.len() - word.len()];
            let block: Vec<String> = HANDLER
                .lines()
                .map(|line| format!("{indent}{line}"))
                .collect();
            block.join("\n") + comma
        })
        .collect();
    lines.join("\n")
}

/// What the hooks of [`TABLE`] make of `{}`.
fn installed() -> String {
    fill(
        r#"{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          H
        ]
      }
    ],
    "PreToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      }
    ]
  }
}"#,
    )
}

fn run(before: &str, operation: Operation<'_>) -> Option<String> {
    change_with(TABLE, Some(before.as_bytes()), operation, NAMES)
        .unwrap_or_else(|why| panic!("{why}: {before}"))
        .after
}

#[track_caller]
fn check(before: &str, operation: Operation<'_>, after: &str) {
    assert_eq!(run(before, operation).as_deref(), Some(after));
}

#[track_caller]
fn unchanged(before: &str, operation: Operation<'_>) {
    assert_eq!(run(before, operation), None);
}

/// Install makes `after` of `before`, a second install changes nothing, and an
/// uninstall gives `before` back.
#[track_caller]
fn there_and_back(before: &str, after: &str) {
    check(before, INSTALL, after);
    unchanged(after, INSTALL);
    check(after, Operation::Uninstall, before);
    unchanged(before, Operation::Uninstall);
}

#[test]
fn an_empty_object_gets_all_the_hooks() {
    there_and_back("{}", &installed());
    there_and_back("{}\n", &(installed() + "\n"));
}

#[test]
fn a_missing_file_is_written_by_install_only() {
    let change = change_with(TABLE, None, INSTALL, NAMES).expect("a new file");
    assert_eq!(change.after, Some(installed() + "\n"));
    let change = change_with(TABLE, None, Operation::Uninstall, NAMES).expect("nothing");
    assert_eq!(change.after, None);
}

#[test]
fn other_keys_stay_as_they_are() {
    let before = r#"{
  "model": "opus",
  "permissions": {
    "allow": ["Read", "Bash(git status:*)"]
  }
}
"#;
    let after = fill(
        r#"{
  "model": "opus",
  "permissions": {
    "allow": ["Read", "Bash(git status:*)"]
  },
  "hooks": {
    "Stop": [
      {
        "hooks": [
          H
        ]
      }
    ],
    "PreToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      }
    ]
  }
}
"#,
    );
    there_and_back(before, &after);
}

#[test]
fn hooks_of_other_events_stay_and_ours_follow_them() {
    let before = r#"{
  "hooks": {
    "SessionStart": [
      {
        "hooks": [
          {"type": "command", "command": "other.exe"}
        ]
      }
    ]
  },
  "model": "opus"
}
"#;
    let after = fill(
        r#"{
  "hooks": {
    "SessionStart": [
      {
        "hooks": [
          {"type": "command", "command": "other.exe"}
        ]
      }
    ],
    "Stop": [
      {
        "hooks": [
          H
        ]
      }
    ],
    "PreToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      }
    ]
  },
  "model": "opus"
}
"#,
    );
    there_and_back(before, &after);
}

#[test]
fn a_group_without_a_matcher_takes_the_hooks_that_have_none() {
    let before = r#"{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {"type": "command", "command": "other.exe"}
        ]
      }
    ],
    "PreToolUse": [
      {
        "hooks": [
          {"type": "command", "command": "other.exe"}
        ]
      }
    ]
  }
}"#;
    let after = fill(
        r#"{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {"type": "command", "command": "other.exe"},
          H
        ]
      }
    ],
    "PreToolUse": [
      {
        "hooks": [
          {"type": "command", "command": "other.exe"}
        ]
      },
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      }
    ]
  }
}"#,
    );
    there_and_back(before, &after);
}

#[test]
fn a_group_with_the_same_matcher_takes_the_hook() {
    let before = r#"{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          {
            "type": "command",
            "command": "other.exe"
          }
        ]
      }
    ]
  }
}"#;
    let after = fill(
        r#"{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          {
            "type": "command",
            "command": "other.exe"
          },
          H
        ]
      }
    ],
    "Stop": [
      {
        "hooks": [
          H
        ]
      }
    ]
  }
}"#,
    );
    there_and_back(before, &after);
}

#[test]
fn a_group_with_another_matcher_is_left_alone() {
    // `""` and `"*"` match all, and are still not the same as no matcher.
    let before = r#"{
  "hooks": {
    "Stop": [
      {"matcher": "*", "hooks": []},
      {"matcher": "", "hooks": []}
    ],
    "PreToolUse": [
      {"matcher": "Bash", "hooks": [{"type": "command", "command": "other.exe"}]}
    ]
  }
}"#;
    let after = fill(
        r#"{
  "hooks": {
    "Stop": [
      {"matcher": "*", "hooks": []},
      {"matcher": "", "hooks": []},
      {
        "hooks": [
          H
        ]
      }
    ],
    "PreToolUse": [
      {"matcher": "Bash", "hooks": [{"type": "command", "command": "other.exe"}]},
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      }
    ]
  }
}"#,
    );
    there_and_back(before, &after);
}

#[test]
fn a_list_on_one_line_grows_on_that_line() {
    let before = r#"{
  "hooks": {
    "Stop": [{"hooks": [{"type": "command", "command": "other.exe"}]}]
  }
}"#;
    let after = fill(
        r#"{
  "hooks": {
    "Stop": [{"hooks": [{"type": "command", "command": "other.exe"}, {"type": "command", "command": "C:\\t\\t3k.exe", "args": ["hook"], "timeout": 5, "async": true}]}],
    "PreToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      }
    ]
  }
}"#,
    );
    there_and_back(before, &after);
}

#[test]
fn hooks_that_are_there_already_are_not_written_again() {
    unchanged(&installed(), INSTALL);
    // Nor when something else wrote the file anew in another form.
    unchanged(
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"async":true,"args":["hook"],"command":"C:\\t\\t3k.exe","timeout":5,"type":"command"}],"matcher":"AskUserQuestion"}],"Stop":[{"hooks":[{"type":"command","command":"C:\\t\\t3k.exe","args":["hook"],"timeout":5,"async":true}]}]}}"#,
        INSTALL,
    );
}

#[test]
fn hooks_of_a_program_that_moved_are_replaced_where_they_stand() {
    let old = installed().replace(r"C:\\t\\t3k.exe", r"D:\\old folder\\T3K.EXE");
    check(&old, INSTALL, &installed());
    check(&old, Operation::Uninstall, "{}");
    // From Linux, as it is installed in a distribution.
    let linux = installed().replace(r"C:\\t\\t3k.exe", "/mnt/c/Program Files/t/t3k.exe");
    check(&linux, INSTALL, &installed());
    check(&linux, Operation::Uninstall, "{}");
    let command = "/mnt/c/t/t3k.exe";
    check(
        &installed(),
        Operation::Install { command },
        &installed().replace(r"C:\\t\\t3k.exe", command),
    );
}

#[test]
fn a_moved_hook_goes_behind_the_others_of_its_group() {
    let before = fill(
        r#"{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {"type": "command", "command": "D:\\t3k.exe", "args": ["hook"]},
          {"type": "command", "command": "other.exe"}
        ]
      }
    ]
  }
}"#,
    );
    let after = fill(
        r#"{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {"type": "command", "command": "other.exe"},
          H
        ]
      }
    ],
    "PreToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      }
    ]
  }
}"#,
    );
    check(&before, INSTALL, &after);
}

#[test]
fn a_hook_with_keys_of_its_own_is_still_ours() {
    let edited = installed().replace(
        "\"async\": true",
        "\"async\": true,\n            \"statusMessage\": \"busy\"",
    );
    check(&edited, INSTALL, &installed());
    check(&edited, Operation::Uninstall, "{}");
}

#[test]
fn hooks_that_only_look_like_ours_are_not_touched() {
    let before = r#"{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {"type": "command", "command": "C:\\t\\t3k.exe", "args": ["hook", "x"]},
          {"type": "command", "command": "C:\\t\\t3k.exe"},
          {"type": "command", "command": "C:\\t\\t3k.exe hook"},
          {"type": "command", "command": "C:\\t\\t3k.exe", "args": "hook"},
          {"type": "command", "command": "C:\\t\\t3k.exe", "args": ["Hook"]},
          {"type": "command", "command": "C:\\t\\not-t3k.exe", "args": ["hook"]},
          {"type": "command", "command": "C:\\t\\t3k.exe.bak", "args": ["hook"]},
          {"type": "command", "command": "C:\\t3k.exe\\other.exe", "args": ["hook"]},
          {"type": "command", "command": "t3k", "args": ["hook"]},
          {"type": "prompt", "command": "C:\\t\\t3k.exe", "args": ["hook"]},
          {"command": "C:\\t\\t3k.exe", "args": ["hook"]},
          "C:\\t\\t3k.exe"
        ]
      },
      {"hooks": {"type": "command", "command": "t3k.exe", "args": ["hook"]}},
      {"type": "command", "command": "t3k.exe", "args": ["hook"]}
    ]
  }
}"#;
    unchanged(before, Operation::Uninstall);
    let after = run(before, INSTALL).expect("added");
    // Everything that was there, and ours behind it in the first group.
    let kept = before.find("\n        ]").expect("the end of the group");
    assert!(after.starts_with(&before[..kept]), "{after}");
    check(&after, Operation::Uninstall, before);
}

#[test]
fn any_of_the_names_of_the_program_is_ours() {
    let text = installed().replace("t3k.exe", "Zażółć.EXE");
    let names = ["t3k.exe", "zażółć.exe"];
    let change =
        change_with(TABLE, Some(text.as_bytes()), Operation::Uninstall, &names).expect("read");
    assert_eq!(change.after.as_deref(), Some("{}"));
    unchanged(&text, Operation::Uninstall);
}

/// A file with the hooks of two copies of the program, of [`COMMAND`] and of
/// `D:\portable\t3k.exe`, among what is not the program's.
fn two_copies() -> String {
    fill(
        r#"{
  "model": "opus",
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {"type": "command", "command": "first.exe"},
          H,
          {"type": "command", "command": "D:\\portable\\t3k.exe", "args": ["hook"]}
        ]
      }
    ],
    "PreToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      },
      {"hooks": [{"type": "command", "command": "D:\\portable\\t3k.exe", "args": ["hook"]}]}
    ]
  }
}"#,
    )
}

#[test]
fn the_hooks_of_one_copy_are_taken_out_and_those_of_another_stay() {
    let of_first = r#"{
  "model": "opus",
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {"type": "command", "command": "first.exe"},
          {"type": "command", "command": "D:\\portable\\t3k.exe", "args": ["hook"]}
        ]
      }
    ],
    "PreToolUse": [
      {"hooks": [{"type": "command", "command": "D:\\portable\\t3k.exe", "args": ["hook"]}]}
    ]
  }
}"#;
    let before = two_copies();
    let first = Operation::UninstallOf { command: COMMAND };
    check(&before, first, of_first);
    unchanged(of_first, first);

    let of_second = fill(
        r#"{
  "model": "opus",
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {"type": "command", "command": "first.exe"},
          H
        ]
      }
    ],
    "PreToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      }
    ]
  }
}"#,
    );
    let command = r"D:\portable\t3k.exe";
    check(&before, Operation::UninstallOf { command }, &of_second);

    // Without a command both copies go.
    check(
        &before,
        Operation::Uninstall,
        r#"{
  "model": "opus",
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {"type": "command", "command": "first.exe"}
        ]
      }
    ]
  }
}"#,
    );
}

#[test]
fn a_command_is_compared_without_case_and_kind_of_slash_only() {
    for command in [r"c:\T\T3K.EXE", "C:/t/t3k.exe", r"C:/T\t3k.Exe"] {
        check(&installed(), Operation::UninstallOf { command }, "{}");
    }
    let text = installed().replace(r"C:\\t\\t3k.exe", "/mnt/c/Zażółć/t3k.exe");
    let command = "/mnt/c/ZAŻÓŁĆ/t3k.exe";
    check(&text, Operation::UninstallOf { command }, "{}");
    for command in [
        r"D:\t\t3k.exe",
        r"C:\t\\t3k.exe",
        r"C:\t\.\t3k.exe",
        r"\\?\C:\t\t3k.exe",
        r"t\t3k.exe",
        "t3k.exe",
        "/mnt/c/t/t3k.exe",
    ] {
        unchanged(&installed(), Operation::UninstallOf { command });
    }
}

#[test]
fn only_a_hook_of_the_program_is_taken_out_for_its_command() {
    // The command alone does not make a hook the program's: the name and the
    // argument count as before.
    let others = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"C:\\t\\t3k.exe"},{"type":"command","command":"C:\\t\\other.exe","args":["hook"]}]}]}}"#;
    for command in [COMMAND, r"C:\t\other.exe"] {
        unchanged(others, Operation::UninstallOf { command });
    }
}

#[test]
fn a_file_without_hooks_of_that_copy_is_not_changed() {
    let command = r"E:\other\t3k.exe";
    let operation = Operation::UninstallOf { command };
    unchanged(&installed(), operation);
    unchanged(&two_copies(), operation);
    unchanged("{}", operation);
    let change = change_with(TABLE, None, operation, NAMES).expect("nothing");
    assert_eq!(change.after, None);
}

#[test]
fn uninstall_leaves_the_hooks_of_others_in_a_shared_group() {
    let before = fill(
        r#"{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {"type": "command", "command": "first.exe"},
          H,
          {"type": "command", "command": "last.exe"}
        ]
      }
    ],
    "Later": [
      {
        "hooks": [
          H,
          {"type": "command", "command": "last.exe"}
        ]
      }
    ]
  }
}"#,
    );
    let after = r#"{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {"type": "command", "command": "first.exe"},
          {"type": "command", "command": "last.exe"}
        ]
      }
    ],
    "Later": [
      {
        "hooks": [
          {"type": "command", "command": "last.exe"}
        ]
      }
    ]
  }
}"#;
    check(&before, Operation::Uninstall, after);
}

#[test]
fn uninstall_removes_what_it_empties_and_nothing_that_was_empty() {
    let before = fill(
        r#"{
  "hooks": {
    "SessionStart": [],
    "Stop": [
      {"hooks": []},
      {
        "hooks": [
          H
        ]
      },
      {"matcher": "x"}
    ],
    "PreToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      }
    ],
    "SessionEnd": []
  }
}"#,
    );
    let after = r#"{
  "hooks": {
    "SessionStart": [],
    "Stop": [
      {"hooks": []},
      {"matcher": "x"}
    ],
    "SessionEnd": []
  }
}"#;
    check(&before, Operation::Uninstall, after);
    for untouched in [
        r#"{"hooks": {}}"#,
        r#"{"hooks": {"Stop": []}}"#,
        r#"{"hooks": {"Stop": [{"hooks": []}]}}"#,
    ] {
        unchanged(untouched, Operation::Uninstall);
    }
    // The key itself goes when nothing is left in it, wherever it stands.
    let ours = r#"{"type":"command","command":"t3k.exe","args":["hook"]}"#;
    let hooks = format!(r#""hooks":{{"Stop":[{{"hooks":[{ours}]}}]}}"#);
    for (before, after) in [
        (format!("{{{hooks}}}"), "{}"),
        (format!(r#"{{"a":1,{hooks}}}"#), r#"{"a":1}"#),
        (format!(r#"{{{hooks},"b":2}}"#), r#"{"b":2}"#),
        (format!(r#"{{"a":1,{hooks},"b":2}}"#), r#"{"a":1,"b":2}"#),
    ] {
        check(&before, Operation::Uninstall, after);
    }
}

/// What a file held empty, and install then used, cannot be told from what
/// install made: uninstall removes it.
#[test]
fn what_was_empty_and_got_a_hook_goes_with_the_hook() {
    for before in [
        r#"{"hooks": {}}"#,
        r#"{"hooks": {"Stop": []}}"#,
        r#"{"hooks": {"Stop": [{"hooks": []}]}}"#,
    ] {
        let after = run(before, INSTALL).expect("added");
        check(&after, Operation::Uninstall, "{}");
    }
}

#[test]
fn the_form_of_the_file_is_kept() {
    let before = "{\n  \"model\": \"x\"\n}\n";
    let after = fill(
        r#"{
  "model": "x",
  "hooks": {
    "Stop": [
      {
        "hooks": [
          H
        ]
      }
    ],
    "PreToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      }
    ]
  }
}
"#,
    );
    there_and_back(before, &after);
    for unit in ["\t", "    "] {
        // The step of the hooks follows that of the file.
        let step = |text: &str| {
            let lines = text.split('\n').map(|line| {
                let rest = line.trim_start_matches(' ');
                unit.repeat((line.len() - rest.len()) / 2) + rest
            });
            lines.collect::<Vec<_>>().join("\n")
        };
        there_and_back(&step(before), &step(&after));
    }
    let windows = |text: &str| text.replace('\n', "\r\n");
    there_and_back(&windows(before), &windows(&after));
    let marked = |text: &str| format!("\u{feff}{text}");
    there_and_back(&marked(before), &marked(&after));
    there_and_back(&marked(&windows(before)), &marked(&windows(&after)));
    there_and_back(before.trim_end(), after.trim_end());
    there_and_back(&format!("{before}\n\n"), &format!("{after}\n\n"));
}

#[test]
fn a_file_on_one_line_stays_on_one_line() {
    let hook =
        r#"{"type":"command","command":"C:\\t\\t3k.exe","args":["hook"],"timeout":5,"async":true}"#;
    let group = format!(r#"{{"hooks":[{hook}]}}"#);
    let matched = format!(r#"{{"matcher":"AskUserQuestion","hooks":[{hook}]}}"#);
    let hooks = format!(r#""hooks":{{"Stop":[{group}],"PreToolUse":[{matched}]}}"#);
    for end in ["", "\n", "\r\n"] {
        there_and_back(
            &format!(r#"{{"model":"x","env":{{}}}}{end}"#),
            &format!(r#"{{"model":"x","env":{{}},{hooks}}}{end}"#),
        );
    }
    // Into what is empty, and into what is not.
    check(r#"{"hooks":{}}"#, INSTALL, &format!("{{{hooks}}}"));
    there_and_back(
        r#"{"hooks":{"Stop":[{"matcher":"x","hooks":[]}]}}"#,
        &format!(
            r#"{{"hooks":{{"Stop":[{{"matcher":"x","hooks":[]}},{group}],"PreToolUse":[{matched}]}}}}"#
        ),
    );
}

#[test]
fn values_of_others_stay_written_as_they_were() {
    let values = r#"
  "escapes": "\u00e9 \ud83d\ude00 \/ \" \\ \u0007",
  "plain": "zażółć 😀 { [ , : ] }",
  "numbers": [1e5, 1E+05, -0, -0.0, 1.50, 123456789012345678901234567890],
  "k\u00e9y": [ null,true ,false ] ,
  "odd"  :  {  }"#;
    let before = format!("{{{values}\n}}\n");
    let after = run(&before, INSTALL).expect("added");
    assert!(
        after.starts_with(&format!("{{{values},\n  \"hooks\": {{")),
        "{after}"
    );
    there_and_back(&before, &after);
}

/// Files without a hook of this program, in every form of the other cases:
/// install and then uninstall leave no trace.
#[test]
fn install_and_uninstall_give_every_file_back() {
    let handler = r#"{"type":"command","command":"other.exe"}"#;
    for before in [
        "{}".to_owned(),
        "{}\r\n".to_owned(),
        "\u{feff}{}".to_owned(),
        r#"{"a":[{}]}"#.to_owned(),
        "{ \"a\": 1 }".to_owned(),
        "{\n\n  \"a\": 1\n\n}".to_owned(),
        "{\"a\": 1,\n\"b\": 2}".to_owned(),
        format!("{{\n  \"hooks\": {{\n    \"Stop\": [{{\"hooks\": [{handler}]}}]\n  }}\n}}"),
        format!(
            "{{\"hooks\":{{\"PreToolUse\":[{{\"matcher\":\"Bash\",\"hooks\":[{handler}]}}]}}}}"
        ),
        format!(
            "{{\n\t\"hooks\": {{\n\t\t\"Stop\": [\n\t\t\t{{\n\t\t\t\t\"hooks\": [\n\t\t\t\t\t{handler}\n\t\t\t\t]\n\t\t\t}}\n\t\t]\n\t}}\n}}"
        ),
    ] {
        for events in [TABLE, HOOK_EVENTS] {
            let change = |text: &str, operation| {
                change_with(events, Some(text.as_bytes()), operation, NAMES)
                    .unwrap_or_else(|why| panic!("{why}: {text}"))
                    .after
            };
            let after = change(&before, INSTALL).expect("added");
            assert_eq!(change(&after, INSTALL), None, "{before}");
            let back = change(&after, Operation::Uninstall);
            assert_eq!(back.as_deref(), Some(before.as_str()), "{after}");
        }
    }
}

#[test]
fn the_table_of_events_is_what_is_written() {
    let change = change(None, INSTALL, NAMES).expect("a new file");
    let expected = fill(
        r#"{
  "hooks": {
    "UserPromptSubmit": [
      {
        "hooks": [
          H
        ]
      }
    ],
    "PreToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      }
    ],
    "PostToolUse": [
      {
        "matcher": "AskUserQuestion",
        "hooks": [
          H
        ]
      }
    ],
    "PermissionRequest": [
      {
        "hooks": [
          H
        ]
      }
    ],
    "Stop": [
      {
        "hooks": [
          H
        ]
      }
    ],
    "StopFailure": [
      {
        "hooks": [
          H
        ]
      }
    ],
    "Interrupt": [
      {
        "hooks": [
          H
        ]
      }
    ],
    "SessionEnd": [
      {
        "hooks": [
          H
        ]
      }
    ],
    "Notification": [
      {
        "matcher": "permission_prompt|agent_needs_input",
        "hooks": [
          H
        ]
      }
    ]
  }
}
"#,
    );
    assert_eq!(change.after, Some(expected));
}

#[test]
fn each_event_is_named_once() {
    let mut names: Vec<&str> = HOOK_EVENTS.iter().map(|event| event.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), HOOK_EVENTS.len());
}

#[test]
fn a_hook_that_is_missing_or_one_too_many_is_put_right() {
    let without_stop = installed().replace(
        &fill("    \"Stop\": [\n      {\n        \"hooks\": [\n          H\n        ]\n      }\n    ],\n"),
        "",
    );
    let after = run(&without_stop, INSTALL).expect("completed");
    assert_eq!(after.matches("t3k.exe").count(), 2, "{after}");
    unchanged(&after, INSTALL);
    // One more, at an event that gets none.
    let more = installed().replace(
        "\"Stop\": [",
        r#""Old": [{"hooks": [{"type": "command", "command": "t3k.exe", "args": ["hook"]}]}],
    "Stop": ["#,
    );
    check(&more, INSTALL, &installed());
    // And twice at the same one.
    let twice = installed().replace(
        "\"async\": true",
        "\"async\": true\n          },\n          {\n            \"type\": \"command\",\n            \"command\": \"t3k.exe\",\n            \"args\": [\"hook\"]",
    );
    check(&twice, INSTALL, &installed());
}

#[test]
fn hooks_that_are_switched_off_are_said_to_be() {
    for (text, off) in [
        (r#"{"disableAllHooks": true}"#, true),
        (r#"{"disableAllHooks": false}"#, false),
        (r#"{"disableAllHooks": "true"}"#, false),
        ("{}", false),
    ] {
        let change = change(Some(text.as_bytes()), INSTALL, NAMES).expect("read");
        assert_eq!(change.hooks_off, off, "{text}");
        assert!(change.after.is_some());
    }
}

#[track_caller]
fn refused(before: &[u8]) -> String {
    let install = change(Some(before), INSTALL, NAMES).expect_err("install");
    let uninstall = change(Some(before), Operation::Uninstall, NAMES).expect_err("uninstall");
    assert_eq!(install, uninstall);
    install.to_string()
}

#[test]
fn a_file_that_is_not_understood_is_left_alone() {
    for (text, why) in [
        ("", "the file is empty; write {} into it, or delete it"),
        (" \r\n", "the file is empty; write {} into it, or delete it"),
        (
            "\u{feff}",
            "the file is empty; write {} into it, or delete it",
        ),
        ("[]", "expected an object: { .. }"),
        ("null", "expected an object: { .. }"),
        ("{\n  \"a\": 1,\n}", "line 3, column 1: trailing comma"),
        ("{\n  // mine\n}", "line 2, column 3: key must be a string"),
        ("{} {}", "line 1, column 4: trailing characters"),
        (
            r#"{"hooks": []}"#,
            "line 1, column 11: hooks: expected an object",
        ),
        (
            "{\n  \"hooks\": null\n}",
            "line 2, column 12: hooks: expected an object",
        ),
        (
            "{\"hooks\": {\n  \"Stop\": {}\n}}",
            "line 2, column 11: hooks.Stop: expected an array of objects",
        ),
        (
            "{\"hooks\": {\"Stop\": [\n  {},\n  [] ]}}",
            "line 3, column 3: hooks.Stop[1]: expected an object",
        ),
        (
            r#"{"hooks": {"a b": 1}}"#,
            r#"line 1, column 19: hooks."a b": expected an array of objects"#,
        ),
        (
            r#"{"hooks": {"Stop": null}}"#,
            "line 1, column 20: hooks.Stop: expected an array of objects",
        ),
        // A number that no program can hold is not taken over unread.
        (r#"{"a": 1e400}"#, "line 1, column 11: number out of range"),
        (
            r#"{"a": 1, "a": 2}"#,
            "a: written twice in one object; remove one of the two",
        ),
        (
            r#"{"hooks": {"Stop": [], "St\u006fp": []}}"#,
            "hooks.Stop: written twice in one object; remove one of the two",
        ),
    ] {
        assert_eq!(refused(text.as_bytes()), why, "{text:?}");
    }
    assert_eq!(
        refused(b"\xFF\xFE{\0}\0"),
        "this is UTF-16; save the file as UTF-8"
    );
    assert_eq!(
        refused(b"{\"a\": \"\xbf\"}"),
        "line 1, column 8: not valid UTF-8; save the file as UTF-8"
    );
}

#[test]
fn a_file_too_deep_or_too_large_is_left_alone() {
    let deep = format!("{{\"a\":{}{}}}", "[".repeat(100_000), "]".repeat(100_000));
    let why = refused(deep.as_bytes());
    assert!(why.ends_with("nested too deeply to be edited"), "{why}");
    // As deep as is read at all, which the editing has to stand as well.
    let deepest = format!("{{\"a\":{}{}}}", "[".repeat(126), "]".repeat(126));
    let after = run(&deepest, INSTALL).expect("added");
    check(&after, Operation::Uninstall, &deepest);

    let filled = |length: usize| {
        let mut text = b"{}".to_vec();
        text.resize(length, b' ');
        text
    };
    assert_eq!(
        refused(&filled(MAX_BYTES + 1)),
        "larger than 4 MiB, more than is edited here"
    );
}

/// What install writes must be read again, by install and by uninstall.
#[test]
fn a_result_too_large_to_be_edited_is_not_written() {
    let filled = |length: usize, marked: bool| {
        let mut text = if marked { "\u{feff}{}" } else { "{}" }.as_bytes().to_vec();
        text.resize(length, b' ');
        text
    };
    let install = |text: &[u8]| change(Some(text), INSTALL, NAMES);
    for marked in [false, true] {
        let small = filled(100, marked);
        let after = install(&small).expect("added").after.expect("changed");
        let added = after.len() - small.len();
        let fits = install(&filled(MAX_BYTES - added, marked)).expect("it fits");
        let after = fits.after.expect("changed");
        assert_eq!(after.len(), MAX_BYTES);
        let back = change(Some(after.as_bytes()), Operation::Uninstall, NAMES).expect("read");
        assert!(back.after.is_some());
        for length in [MAX_BYTES - added + 1, MAX_BYTES] {
            let why = install(&filled(length, marked)).expect_err("too large");
            assert_eq!(
                why.to_string(),
                "with the hooks it would be larger than 4 MiB, more than is edited here"
            );
        }
    }
}

/// The hook of this program in its shortest form.
const OURS: &str = r#"{"type":"command","command":"t3k.exe","args":["hook"]}"#;

/// The hook of [`COMMAND`] on one line without spaces.
const TIGHT: &str =
    r#"{"type":"command","command":"C:\\t\\t3k.exe","args":["hook"],"timeout":5,"async":true}"#;

/// Regression: looking for the start of a line cut a character in two, when the
/// last member did not begin its line.
#[test]
fn a_last_member_behind_other_characters_on_its_line_is_no_trouble() {
    let before = "{\n    \"a\": \"\u{17c}\", \"b\": 1\n}\n";
    let after = fill(
        r#"{
    "a": "ż", "b": 1,
    "hooks": {
        "Stop": [
            {
                "hooks": [
                    {
                        "type": "command",
                        "command": "C:\\t\\t3k.exe",
                        "args": [
                            "hook"
                        ],
                        "timeout": 5,
                        "async": true
                    }
                ]
            }
        ],
        "PreToolUse": [
            {
                "matcher": "AskUserQuestion",
                "hooks": [
                    {
                        "type": "command",
                        "command": "C:\\t\\t3k.exe",
                        "args": [
                            "hook"
                        ],
                        "timeout": 5,
                        "async": true
                    }
                ]
            }
        ]
    }
}
"#,
    );
    there_and_back(before, &after);
}

/// Where a line may be broken in `text`, which is on one line: behind an
/// opening bracket or a comma, and before a closing bracket.
fn breaks(text: &str) -> Vec<usize> {
    let (mut inside, mut escaped) = (false, false);
    let mut found = Vec::new();
    for (at, c) in text.char_indices() {
        if inside {
            inside = escaped || c != '"';
            escaped = !escaped && c == '\\';
            continue;
        }
        match c {
            '"' => inside = true,
            '{' | '[' | ',' => found.push(at + 1),
            '}' | ']' => found.push(at),
            _ => {}
        }
    }
    found
}

/// `text` with `line_break` at each of the places.
fn broken(text: &str, places: &[usize], line_break: &str) -> String {
    let mut out = text.to_owned();
    for &at in places.iter().rev() {
        out.insert_str(at, line_break);
    }
    out
}

/// Install and uninstall over files with characters of several bytes in every
/// position, broken into lines in every single place, everywhere and nowhere.
#[test]
fn awkward_files_are_edited_whatever_their_lines_are() {
    // Whether uninstall must give the bytes back: not where the file holds
    // something of ours, or something empty that gets a hook.
    let files = [
        (r#"{"a": "ż", "b": 1}"#, true),
        (r#"{"ż": "ą", "😀": ["€", {"ł": "ź"}], "n": 1}"#, true),
        (
            r#"{"é": "€", "hooks": {"Stop": [{"matcher": "ż", "hooks": []}, {"hooks": [{"type": "command", "command": "ź.exe"}]}], "Zdarzenie ą": [{"x": "ł"}]}, "ę": "ę"}"#,
            true,
        ),
        (
            r#"{"hooks": {"PreToolUse": [{"ż": "ź", "matcher": "AskUserQuestion", "hooks": [{"type": "command", "command": "ź.exe", "args": ["ą"]}]}]}, "ę": "ę"}"#,
            true,
        ),
        (
            r#"{"ż": {}, "hooks": {"ą": [], "Stop": [{"hooks": []}]}, "😀": "€"}"#,
            false,
        ),
        (
            r#"{"x": "€", "hooks": {"Stop": [{"ż": "€", "hooks": [{"type": "command", "command": "ź"}, {"type": "command", "command": "Zażółć/t3k.exe", "args": ["hook"]}]}, {"matcher": "ą", "hooks": [{"type": "command", "command": "t3k.exe", "args": ["hook"]}]}]}, "y": "€"}"#,
            false,
        ),
    ];
    let mut shapes = 0;
    for (file, comes_back) in files {
        let places = breaks(file);
        let singles = places.iter().map(std::slice::from_ref);
        let chosen: Vec<&[usize]> = singles.chain([&places[..], &[]]).collect();
        for places in chosen {
            for line_break in ["\n", "\n    ", "\r\n\t", "\n\n  "] {
                let before = broken(file, places, line_break);
                for events in [TABLE, HOOK_EVENTS] {
                    let change = |text: &str, operation| {
                        change_with(events, Some(text.as_bytes()), operation, NAMES)
                            .unwrap_or_else(|why| panic!("{why}: {text:?}"))
                            .after
                    };
                    change(&before, Operation::Uninstall);
                    let after = change(&before, INSTALL).expect("added");
                    assert_eq!(change(&after, INSTALL), None, "{after:?}");
                    let back = change(&after, Operation::Uninstall).expect("removed");
                    if comes_back {
                        assert_eq!(back, before, "{after:?}");
                    }
                    shapes += 1;
                }
            }
        }
    }
    assert!(shapes > 500, "{shapes}");
}

#[test]
fn a_group_with_a_key_of_its_own_stays_without_its_hooks() {
    let file = |groups: &str| format!(r#"{{"hooks":{{"Stop":[{groups}]}}}}"#);
    let before = file(&format!(r#"{{"_note":"mine","hooks":[{OURS}]}}"#));
    check(
        &before,
        Operation::Uninstall,
        &file(r#"{"_note":"mine","hooks":[]}"#),
    );
    // Without a matcher it takes the hook of the event.
    let matched = format!(r#""PreToolUse":[{{"matcher":"AskUserQuestion","hooks":[{TIGHT}]}}]"#);
    check(
        &before,
        INSTALL,
        &format!(r#"{{"hooks":{{"Stop":[{{"_note":"mine","hooks":[{TIGHT}]}}],{matched}}}}}"#),
    );
    // With another matcher it only loses ours, and so does one with a key of
    // its own beside the matcher.
    let before = file(&format!(
        r#"{{"matcher":"Bash","_note":"mine","hooks":[{OURS}]}}"#
    ));
    let left = r#"{"matcher":"Bash","_note":"mine","hooks":[]}"#;
    check(&before, Operation::Uninstall, &file(left));
    check(
        &before,
        INSTALL,
        &format!(r#"{{"hooks":{{"Stop":[{left},{{"hooks":[{TIGHT}]}}],{matched}}}}}"#),
    );
    // With the matcher alone it goes, as it says nothing without its hooks.
    let before = file(&format!(r#"{{"matcher":"Bash","hooks":[{OURS}]}}"#));
    check(&before, Operation::Uninstall, "{}");
}

fn object(text: &str) -> Map<String, Value> {
    serde_json::from_str(text).expect("an object")
}

#[test]
fn the_check_refuses_an_edit_that_takes_more_than_hooks() {
    let ours = OurHooks::new(NAMES);
    let group = |index| Container::Group("Stop".to_owned(), index);
    let event = Container::Event("Stop".to_owned());
    let removal = |before: &str, after: &str, removed: &[Container]| {
        check_removal(&ours, &object(before), &object(after), removed)
    };

    // A group with a key of its own, taken out whole.
    let before = format!(r#"{{"hooks":{{"Stop":[{{"_note":"mine","hooks":[{OURS}]}}]}}}}"#);
    let kept = r#"{"hooks":{"Stop":[{"_note":"mine","hooks":[]}]}}"#;
    let all = [group(0), event.clone(), Container::Hooks];
    assert_eq!(removal(&before, "{}", &all), Err(internal()));
    assert_eq!(removal(&before, "{}", &[]), Err(internal()));
    assert_eq!(removal(&before, kept, &[]), Ok(()));
    let changed = kept.replace("mine", "theirs");
    assert_eq!(removal(&before, &changed, &[]), Err(internal()));

    // A group that was empty already, taken out along with ours.
    let before = format!(r#"{{"hooks":{{"Stop":[{{"hooks":[]}},{{"hooks":[{OURS}]}}]}}}}"#);
    let kept = r#"{"hooks":{"Stop":[{"hooks":[]}]}}"#;
    assert_eq!(removal(&before, kept, &[group(1)]), Ok(()));
    let all = [group(0), group(1), event.clone(), Container::Hooks];
    assert_eq!(removal(&before, "{}", &all), Err(internal()));
    let none = r#"{"hooks":{"Stop":[]}}"#;
    assert_eq!(removal(&before, none, &[group(1)]), Err(internal()));
    assert_eq!(
        removal(&before, none, &[group(0), group(1)]),
        Err(internal())
    );

    // An event and `hooks` that were empty already.
    for empty in [r#"{"hooks":{"Stop":[]}}"#, r#"{"hooks":{}}"#] {
        let listed = if empty.contains("Stop") {
            vec![event.clone(), Container::Hooks]
        } else {
            vec![Container::Hooks]
        };
        assert_eq!(removal(empty, "{}", &listed), Err(internal()), "{empty}");
    }

    // What is put in holds nothing but hooks of this program.
    let addition = |after: &str, added: &[Container]| {
        check_addition(&ours, &object("{}"), &object(after), added)
    };
    let all = [Container::Hooks, event, group(0)];
    let new = format!(r#"{{"hooks":{{"Stop":[{{"hooks":[{OURS}]}}]}}}}"#);
    assert_eq!(addition(&new, &all), Ok(()));
    assert_eq!(addition(&new, &all[..2]), Err(internal()));
    let extra = new.replace(r#"{"hooks":[{"#, r#"{"_note":1,"hooks":[{"#);
    assert_eq!(addition(&extra, &all), Err(internal()));
}

#[test]
fn hooks_below_other_keys_and_the_word_as_a_value_are_left_alone() {
    let others = format!(
        r#""env":{{"hooks":{{"Stop":[{{"hooks":[{OURS}]}}]}}}},"x":{{"hooks":null}},"a":"hooks","b":["hooks",{{"hooks":[]}}]"#
    );
    let before = format!("{{{others}}}");
    unchanged(&before, Operation::Uninstall);
    let after = run(&before, INSTALL).expect("added");
    assert!(
        after.starts_with(&format!(r#"{{{others},"hooks":{{"Stop":["#)),
        "{after}"
    );
    there_and_back(&before, &after);
}

#[test]
fn a_backslash_before_a_closing_quote_ends_the_string() {
    let others = r#""a":"C:\\","b\\":"\\\\","c":"\\\"","d":["\\",1]"#;
    let group = r#"{"matcher":"x\\","hooks":[]}"#;
    let before = format!(r#"{{{others},"hooks":{{"Stop":[{group}]}}}}"#);
    let after = run(&before, INSTALL).expect("added");
    assert!(
        after.starts_with(&format!(r#"{{{others},"hooks":{{"Stop":[{group},{{"#)),
        "{after}"
    );
    there_and_back(&before, &after);
}
