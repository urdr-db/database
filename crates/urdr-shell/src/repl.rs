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
        Ok(completions(&line[..pos]))
    }
}

/// Tab completion for the text before the cursor: where the word being
/// completed starts, and the shell commands (after `\`) or XQuery words
/// it may become.
fn completions(before: &str) -> (usize, Vec<String>) {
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
        return (start, found);
    }
    if word.is_empty() {
        return (start, Vec::new());
    }
    let found = KEYWORDS
        .iter()
        .filter(|k| k.starts_with(word))
        .map(|k| (*k).to_owned())
        .collect();
    (start, found)
}

impl Hinter for ShellHelper {
    type Hint = String;
}

impl Highlighter for ShellHelper {}

impl Validator for ShellHelper {
    fn validate(&self, ctx: &mut ValidationContext<'_>) -> rustyline::Result<ValidationResult> {
        Ok(if statement_done(ctx.input()) {
            ValidationResult::Valid(None)
        } else {
            ValidationResult::Incomplete
        })
    }
}

/// Whether Enter runs what was typed, or starts another line of it: a
/// shell command or an empty line runs at once, a query once it ends
/// with `;` outside strings and comments.
fn statement_done(input: &str) -> bool {
    input.trim().is_empty()
        || input.trim_start().starts_with('\\')
        || split::complete_query(input).is_some()
}

impl Helper for ShellHelper {}

/// The prompt: the context document when one is set, and the database
/// of an open transaction, like psql's `*`.
fn prompt(context: Option<&(String, String)>, txn: Option<&str>) -> String {
    let mut prompt = match context {
        Some((db, path)) => format!("urdr {db}/{path}> "),
        None => "urdr> ".to_owned(),
    };
    if let Some(db) = txn {
        prompt.insert_str(prompt.len() - 2, &format!(" [txn {db}]"));
    }
    prompt
}

fn history_file() -> Option<PathBuf> {
    history_file_in(|name| std::env::var_os(name))
}

/// Where history is kept: `URDR_HISTFILE`, or `.urdr_history` in the home
/// folder (`HOME`, or `USERPROFILE` on Windows), with `var` reading the
/// environment.
fn history_file_in(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    if let Some(f) = var("URDR_HISTFILE") {
        return Some(f.into());
    }
    let home = var("HOME").or_else(|| var("USERPROFILE"))?;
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
        let txn = shell.settings.txn.as_ref().map(|(_, db)| db.as_str());
        match editor.readline(&prompt(shell.settings.context.as_ref(), txn)) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_shell_commands_after_a_backslash() {
        let (start, found) = completions("\\he");
        assert_eq!(start, 0);
        assert_eq!(found, vec!["\\help".to_owned()]);
        // Every command is offered after a bare backslash.
        let (_, all) = completions("\\");
        assert_eq!(all.len(), COMMANDS.len());
        assert!(all.iter().all(|c| c.starts_with('\\')));
        assert!(completions("\\nosuchcommand").1.is_empty());
    }

    #[test]
    fn completes_xquery_words_where_the_word_starts() {
        let (start, found) = completions("for $x in //letter ret");
        assert_eq!(start, "for $x in //letter ".len());
        assert_eq!(found, vec!["return".to_owned()]);
        let (_, found) = completions("x/following");
        assert_eq!(
            found,
            vec!["following".to_owned(), "following-sibling".to_owned()]
        );
        // Nothing is offered for an empty word or one no keyword starts.
        assert!(completions("count(").1.is_empty());
        assert!(completions("zzz").1.is_empty());
    }

    #[test]
    fn keywords_are_sorted_and_unique() {
        assert!(KEYWORDS.windows(2).all(|w| w[0] < w[1]), "{KEYWORDS:?}");
    }

    #[test]
    fn enter_runs_commands_and_finished_queries_only() {
        assert!(statement_done(""));
        assert!(statement_done("   "));
        assert!(statement_done("\\help"));
        assert!(statement_done("  \\use db"));
        assert!(statement_done("1 + 2;"));
        assert!(statement_done("for $x in (1, 2)\nreturn $x;"));
        // Without ';', or with it only inside a string or comment, the
        // query goes on on the next line.
        assert!(!statement_done("1 + 2"));
        assert!(!statement_done("for $x in (1, 2)\n"));
        assert!(!statement_done("\"a;b\""));
        assert!(!statement_done("1 (: done; :)"));
    }

    #[test]
    fn the_prompt_shows_the_context_and_an_open_transaction() {
        assert_eq!(prompt(None, None), "urdr> ");
        let context = ("letters".to_owned(), "haller/1.xml".to_owned());
        assert_eq!(prompt(Some(&context), None), "urdr letters/haller/1.xml> ");
        assert_eq!(prompt(None, Some("letters")), "urdr [txn letters]> ");
        assert_eq!(
            prompt(Some(&context), Some("letters")),
            "urdr letters/haller/1.xml [txn letters]> "
        );
    }

    #[test]
    fn history_lives_in_urdr_histfile_or_the_home_folder() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| std::ffi::OsString::from(v))
            }
        };
        assert_eq!(
            history_file_in(env(&[("URDR_HISTFILE", "/tmp/h"), ("HOME", "/home/ada")])),
            Some(PathBuf::from("/tmp/h"))
        );
        assert_eq!(
            history_file_in(env(&[("HOME", "/home/ada")])),
            Some(PathBuf::from("/home/ada").join(".urdr_history"))
        );
        assert_eq!(
            history_file_in(env(&[("USERPROFILE", "C:\\Users\\ada")])),
            Some(PathBuf::from("C:\\Users\\ada").join(".urdr_history"))
        );
        assert_eq!(history_file_in(env(&[])), None);
    }
}
