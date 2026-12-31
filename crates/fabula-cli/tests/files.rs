//! The program reads each file by another of itself, which holds nothing.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use fabula_modules::files;

const FABULA: &str = env!("CARGO_BIN_EXE_fabula");

#[test]
fn a_file_is_read_apart_from_us_and_a_damaged_one_takes_nothing_down() {
    files::read_apart(PathBuf::from(FABULA));
    let list = files::read("list.csv", "", "lens,12\nZoë,40".as_bytes()).unwrap();
    assert_eq!((list.parts, list.why), (vec!["lens,12\nZoë,40".to_owned()], None));
    // More than a pipe holds, in both directions.
    let long = files::read("long.txt", "", "a line of words\n".repeat(20_000).as_bytes()).unwrap();
    assert!(long.parts.iter().map(String::len).sum::<usize>() > 300_000);
    for (name, data) in [("a.pdf", &b"%PDF-1.7\n1 0 obj\n["[..]), ("a.docx", b"PK\x03\x04"), ("a.xls", b"")] {
        let file = files::read(name, "", data).unwrap();
        assert!(file.why.as_ref().unwrap().starts_with("not read"), "{name}: {file:?}");
    }
}

#[test]
fn it_needs_no_config_and_is_not_among_the_commands() {
    let folder = tempfile::tempdir().unwrap();
    let mut child = Command::new(FABULA)
        .args([files::COMMAND, "txt"])
        .current_dir(folder.path())
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"Hello.").unwrap();
    let told = child.wait_with_output().unwrap();
    assert_eq!(
        (told.status.success(), String::from_utf8(told.stdout).unwrap()),
        (true, r#"{"Ok":["Hello."]}"#.to_owned())
    );
    let help = Command::new(FABULA).arg("--help").output().unwrap();
    assert!(!String::from_utf8(help.stdout).unwrap().contains(files::COMMAND));
}
