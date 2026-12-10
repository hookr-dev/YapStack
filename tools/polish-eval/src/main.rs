//! Scores `yapstack-polish` against labelled dictations, and exports the
//! local dictation history for labelling.

mod export;
mod score;

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
usage:
  polish-eval score <file.jsonl>... [--split dev|test] [--mismatches]
  polish-eval export [--db <yapstack.db>] [--out <file.jsonl>] [--force]

score   reads rows of {\"raw\", \"expected\", \"capability\"?, \"split\"?} and reports,
        per capability, the words it changed that the label also changes (recall),
        the words it changed that the label keeps (false positives), and how many
        of the words the label keeps come out unchanged (preservation).
        Rows whose \"expected\" is null are unlabelled and only counted as fired.
        --mismatches also prints every labelled row polish gets wrong.
export  copies the raw text of every dictation in the local history, read-only,
        to a JSONL file outside the repository (default ~/.yapstack-eval/).
        Each row gets a stable dev or test split and \"expected\": null to fill in.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("score") => run_score(&args[1..]),
        Some("export") => run_export(&args[1..]),
        _ => Err(USAGE.to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn run_score(args: &[String]) -> Result<(), String> {
    let mut files = Vec::new();
    let mut split = None;
    let mut show_mismatches = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--split" => split = Some(args.next().ok_or(USAGE)?.clone()),
            "--mismatches" => show_mismatches = true,
            _ => files.push(PathBuf::from(arg)),
        }
    }
    if files.is_empty() {
        return Err(USAGE.to_owned());
    }
    let mut rows = Vec::new();
    for file in &files {
        rows.extend(score::read_rows(file)?);
    }
    if let Some(split) = &split {
        rows.retain(|row| row.split.as_deref() == Some(split.as_str()));
    }
    print!("{}", score::score(&rows, show_mismatches));
    Ok(())
}

fn run_export(args: &[String]) -> Result<(), String> {
    let mut db = None;
    let mut out = None;
    let mut force = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" => db = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            "--out" => out = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            "--force" => force = true,
            _ => return Err(USAGE.to_owned()),
        }
    }
    let db = db.map_or_else(export::default_db_path, Ok)?;
    let out = out.map_or_else(export::default_out_path, Ok)?;
    let count = export::export(&db, &out, force)?;
    println!("wrote {count} dictations to {}", out.display());
    Ok(())
}
