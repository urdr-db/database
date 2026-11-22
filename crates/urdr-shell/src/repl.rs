//! The interactive loop: line editing, history, completion.

use std::path::PathBuf;

use rustyline::completion::Completer;
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::history::DefaultHistory;
use rustyline::validate::{ValidationContext, ValidationResult, Validator};
use rustyline::{Config, Context, Editor, Helper};

use crate::commands::COMMANDS;
use crate::{Next, Shell, describe, split};

/// XQuery words offered by Tab completion.
const KEYWORDS: &[&str] = &[
    "ancestor",
    "ascending",
    "attribute",
    "child",
    "collation",
    "count",
    "declare",
    "default",
    "descendant",
    "descending",
    "document-node",
    "element",
    "else",
    "empty",
    "every",
    "except",
    "external",
    "following",
    "following-sibling",
    "for",
    "function",
    "group",
    "if",
    "import",
    "instance",
    "intersect",
    "let",
    "module",
    "namespace",
    "node",
    "order",
    "parent",
    "preceding",
    "preceding-sibling",
    "return",
    "satisfies",
    "self",
    "some",
    "stable",
    "switch",
    "text",
    "then",
    "treat",
    "typeswitch",
    "union",
    "variable",
    "version",
    "where",
    "xquery",
];

struct ShellHelper;

impl Completer for ShellHelper {
    type Candidate = String;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _ctx: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<String>)> {
        let before = &line[..pos];
        let start = before
            .rfind(|c: char| !(c.is_alphanumeric() || c == '-' || c == '\\'))
            .map_or(0, |i| i + 1);
        let word = &before[start..];
        if let Some(cmd) = word.strip_prefix('\\') {
            let found = COMMANDS
                .iter()
                .filter(|(n, ..)| n.starts_with(cmd))
                .map(|(n, ..)| format!("\\{n}"))
                .collect();
            return Ok((start, found));
        }
        if word.is_empty() {
            return Ok((start, Vec::new()));
        }
        let found = KEYWORDS
            .iter()
            .filter(|k| k.starts_with(word))
            .map(|k| (*k).to_owned())
            .collect();
        Ok((start, found))
    }
}

impl Hinter for ShellHelper {
    type Hint = String;
}

impl Highlighter for ShellHelper {}

impl Validator for ShellHelper {
    fn validate(&self, ctx: &mut ValidationContext<'_>) -> rustyline::Result<ValidationResult> {
        let input = ctx.input();
        let done = input.trim().is_empty()
            || input.trim_start().starts_with('\\')
            || split::complete_query(input).is_some();
        Ok(if done {
            ValidationResult::Valid(None)
        } else {
            ValidationResult::Incomplete
        })
    }
}

impl Helper for ShellHelper {}

fn history_file() -> Option<PathBuf> {
    if let Some(f) = std::env::var_os("URDR_HISTFILE") {
        return Some(f.into());
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".urdr_history"))
}

/// Reads and runs statements until `\quit` or end of input; returns the
/// exit code.
pub(crate) fn run(shell: &mut Shell) -> i32 {
    let config = Config::builder()
        .auto_add_history(false)
        .history_ignore_space(true)
        .max_history_size(5000)
        .map_or_else(|_| Config::default(), rustyline::config::Builder::build);
    let mut editor: Editor<ShellHelper, DefaultHistory> = match Editor::with_config(config) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("urdr shell: cannot start the line editor: {e}");
            return 2;
        }
    };
    editor.set_helper(Some(ShellHelper));
    let history = history_file();
    if let Some(h) = &history {
        let _ = editor.load_history(h);
    }
    let welcome = shell.client.welcome();
    println!(
        "Connected to {} {} as {}. Type \\help for commands; end queries with ';'.",
        welcome.server_name,
        welcome.server_version,
        shell.client.user()
    );
    let mut stdout = std::io::stdout();
    loop {
        let mut prompt = match &shell.settings.context {
            Some((db, path)) => format!("urdr {db}/{path}> "),
            None => "urdr> ".to_owned(),
        };
        if let Some((_, db)) = &shell.settings.txn {
            // Like psql's `*`: a transaction is open on this database.
            prompt.insert_str(prompt.len() - 2, &format!(" [txn {db}]"));
        }
        match editor.readline(&prompt) {
            Ok(line) => {
                if line.trim().is_empty() {
                    continue;
                }
                let _ = editor.add_history_entry(line.as_str());
                let statement = split::complete_query(&line).unwrap_or(&line).to_owned();
                match shell.run(&statement, &mut stdout) {
                    Ok(Next::Continue) => {}
                    Ok(Next::Quit) => break,
                    Err(e) => {
                        eprintln!("{}", describe(&e, &statement));
                        if matches!(
                            e,
                            urdr_client::ClientError::Closed | urdr_client::ClientError::Io(_)
                        ) {
                            break;
                        }
                    }
                }
            }
            Err(ReadlineError::Interrupted) => {}
            Err(ReadlineError::Eof) => break,
            Err(e) => {
                eprintln!("urdr shell: {e}");
                break;
            }
        }
    }
    if let Some(h) = &history {
        let _ = editor.save_history(h);
    }
    0
}
