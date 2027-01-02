//! `read-statement`: the server's program reading one PDF and stopping.
//!
//! Without a file it serves [`super::isolated`]. With one it is a tool for people:
//!
//! ```text
//! master-of-coin-backend read-statement <file.pdf> [--bank <name>] [--text | --masked]
//! ```
//!
//! It prints what MOC reads from the file, as JSON, with `accounts` when it holds several. `--text` prints the lines the layout
//! readers see, and `--masked` prints them with every digit as 9 and every word that isn't a
//! usual statement word as x, to share a layout without sharing the statement. A password is
//! taken from `STATEMENT_PASSWORD`.

use rlimit::{Resource, setrlimit};
use std::ffi::OsString;
use std::io::{self, BufRead, Read, Write};

use super::{Statement, StatementBank, StatementError, isolated, text};

const MEGABYTE: u64 = 1024 * 1024;
/// What a reader may put in memory. The server itself runs in 128 MB.
const MEMORY: u64 = 72 * MEGABYTE;
const CPU_SECONDS: u64 = 10;

/// Runs the command if the program was started with it, and gives the exit code.
/// To be called first thing, before the program reads settings or starts threads.
pub fn run_if_asked() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != isolated::COMMAND {
        return None;
    }
    // A limit that can't be set (they differ by system) leaves the time limit of the caller.
    let _ = setrlimit(Resource::DATA, MEMORY, MEMORY);
    let _ = setrlimit(Resource::CPU, CPU_SECONDS, CPU_SECONDS);
    let rest: Vec<OsString> = args.collect();
    let done = if rest.is_empty() {
        serve()
    } else {
        by_hand(&rest)
    };
    Some(match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    })
}

/// One request on stdin, one answer on stdout.
fn serve() -> io::Result<()> {
    // A panic could carry a piece of the file.
    std::panic::set_hook(Box::new(|_| {}));
    let mut input = io::stdin().lock();
    let mut head = Vec::new();
    input.read_until(b'\n', &mut head)?;
    let isolated::Request { password, bank } = serde_json::from_slice(&head)?;
    let mut pdf = Vec::new();
    input.read_to_end(&mut pdf)?;
    let answer: Result<Vec<Statement>, StatementError> =
        super::read(pdf, password.as_deref(), bank);
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &answer)?;
    out.flush()
}

fn by_hand(args: &[OsString]) -> io::Result<()> {
    let wrong = |what: String| io::Error::new(io::ErrorKind::InvalidInput, what);
    let mut file = None;
    let mut bank = None;
    let mut show = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--bank") => {
                let name = args.next().and_then(|n| n.to_str()).unwrap_or_default();
                let known = serde_json::from_value::<StatementBank>(name.into());
                bank = Some(known.map_err(|_| {
                    let names = StatementBank::ALL.map(|b| serde_json::json!(b).to_string());
                    wrong(format!("Banks: {}", names.join(", ")))
                })?);
            }
            Some("--text") => show = Some(false),
            Some("--masked") => show = Some(true),
            _ => file = Some(arg),
        }
    }
    let file = file.ok_or_else(|| wrong("Which file?".to_string()))?;
    let pdf = std::fs::read(file)?;
    let password = std::env::var("STATEMENT_PASSWORD").ok();

    let mut out = io::stdout().lock();
    if let Some(masked) = show {
        let text = text::extract(pdf, password.as_deref()).map_err(io::Error::other)?;
        for (n, page) in text.pages.iter().enumerate() {
            writeln!(out, "--- page {}", n + 1)?;
            for line in page {
                let line = &line.text;
                writeln!(out, "{}", if masked { mask(line) } else { line.clone() })?;
            }
        }
        return Ok(());
    }
    let statements = super::read(pdf, password.as_deref(), bank).map_err(io::Error::other)?;
    let mut shown: Vec<_> = statements
        .iter()
        .map(|s| serde_json::json!({ "statement": s, "check": s.check() }))
        .collect();
    let shown = match shown.len() {
        1 => shown.remove(0),
        _ => serde_json::json!({ "accounts": shown }),
    };
    serde_json::to_writer_pretty(&mut out, &shown)?;
    writeln!(out)
}

/// The shape of a line: what kind of thing is where, and nothing of what it says.
pub fn mask(line: &str) -> String {
    const USUAL: &str = " account amount at and available axis b f balance bank bill billed c card cash \
        category charges cheque chq closing cr credit credits currency current customer d date day debit deposit deposits \
        debits description details domestic dr due end express fee fees finance foreign for from \
        gst igst cgst sgst in information inr interest international last limit merchant minimum mode narration \
        new no number of on opening other outstanding overlimit page particulars payment payments period \
        points previous purchase purchases received ref reference reward rewards rs savings serial \
        spending statement summary tax terms the time to total transaction transactions txn value withdrawal withdrawals your \
        january february march april may june july august september october november december \
        jan feb mar apr jun jul aug sep oct nov dec american hdfc icici indusind sbi yes ";
    let mut out = String::with_capacity(line.len());
    let mut word = String::new();
    let end = |word: &mut String, out: &mut String| {
        if USUAL.contains(&format!(" {} ", word.to_lowercase())) {
            out.push_str(word);
        } else {
            out.extend(word.chars().map(|_| 'x'));
        }
        word.clear();
    };
    for c in line.chars() {
        if c.is_alphabetic() {
            word.push(c);
            continue;
        }
        end(&mut word, &mut out);
        out.push(if c.is_numeric() { '9' } else { c });
    }
    end(&mut word, &mut out);
    out
}
