//! Choosing the shell, and the small integration that hides its prompt.

use crate::settings::{data_dir, Id, Settings};
use alacritty_terminal::tty::{Options, Shell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

const FISH: &str = include_str!("../shell/quill.fish");
const BASH: &str = include_str!("../shell/quill.bash");

/// `~` and `~/folder` mean the home folder.
fn expand(path: &str) -> PathBuf {
    let home = PathBuf::from(env::var_os("HOME").unwrap_or_else(|| "/".into()));
    match path.strip_prefix('~') {
        Some("") => home,
        Some(rest) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => PathBuf::from(path),
    }
}

fn runnable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn find(name: &str) -> Option<PathBuf> {
    let path = expand(name);
    if path.components().count() > 1 {
        return Some(path).filter(|p| runnable(p));
    }
    env::split_paths(&env::var_os("PATH")?).map(|dir| dir.join(name)).find(|p| runnable(p))
}

fn login_shell() -> PathBuf {
    if let Some(shell) = env::var_os("SHELL").map(PathBuf::from).filter(|p| runnable(p)) {
        return shell;
    }
    ["/bin/bash", "/bin/sh"].map(PathBuf::from).into_iter().find(|p| runnable(p)).unwrap_or("/bin/sh".into())
}

/// Writes a file only when its contents would change.
fn install(path: &Path, text: &str) -> io::Result<()> {
    if fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))?;
    fs::write(path, text)
}

/// What to run. `command` is everything after `-e`.
pub fn options(settings: &Settings, command: &[String]) -> (Options, Option<String>) {
    let mut env: HashMap<String, String> =
        [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "quill")]
            .map(|(k, v)| (k.into(), v.into()))
            .into();
    if let [program, args @ ..] = command {
        let options = Options { shell: Some(Shell::new(program.clone(), args.to_vec())), env, ..Options::default() };
        return (options, None);
    }

    let mut problem = None;
    let (mut program, mut args) = (login_shell(), vec![]);
    let mut words = split_words(settings.text(Id::Shell)).into_iter();
    if let Some(name) = words.next() {
        match find(&name) {
            Some(path) => (program, args) = (path, words.collect()),
            None => problem = Some(format!("Shell \"{name}\" was not found, so your login shell was used.")),
        }
    }

    let mut wanted = vec![];
    if settings.int(Id::Prompt) == 0 {
        wanted.push("no-prompt");
    }
    if !settings.on(Id::Greeting) {
        wanted.push("no-greeting");
    }
    let dir = data_dir().join("shell");
    // fish reads vendor_conf.d from here even when another shell starts it, as login shells often do.
    let installed = install(&dir.join("fish/vendor_conf.d/quill.fish"), FISH)
        .and_then(|()| install(&dir.join("quill.bash"), BASH));
    if !wanted.is_empty() {
        match installed {
            Ok(()) => {
                let data = dir.to_string_lossy().into_owned();
                let dirs = env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty());
                if dirs.is_none() {
                    env.insert("QUILL_NO_XDG".into(), "1".into());
                }
                let dirs = dirs.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
                env.insert("XDG_DATA_DIRS".into(), format!("{data}:{dirs}"));
                env.insert("QUILL_DATA_DIR".into(), data);
                env.insert("QUILL_INTEGRATION".into(), wanted.join(","));
                if program.file_name().is_some_and(|n| n == "bash") && args.is_empty() {
                    args = vec!["--rcfile".into(), dir.join("quill.bash").to_string_lossy().into_owned()];
                }
            }
            Err(e) => problem = Some(format!("The cursor-only prompt could not be set up: {e}")),
        }
    }

    let start = settings.text(Id::StartDir).trim();
    let mut folder = expand(if start.is_empty() { "~" } else { start });
    if !folder.is_dir() {
        problem = Some(format!("Start folder \"{start}\" was not found, so your home folder was used."));
        folder = expand("~");
    }
    let shell = Shell::new(program.to_string_lossy().into_owned(), args);
    (Options { shell: Some(shell), working_directory: Some(folder), env, ..Options::default() }, problem)
}

/// Splits on spaces, keeping "quoted parts" together.
fn split_words(text: &str) -> Vec<String> {
    let (mut words, mut word, mut quoted, mut any) = (vec![], String::new(), false, false);
    for c in text.chars() {
        match c {
            '"' => (quoted, any) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if any {
                    words.push(std::mem::take(&mut word));
                }
                any = false;
            }
            c => {
                word.push(c);
                any = true;
            }
        }
    }
    if any {
        words.push(word);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        assert_eq!(split_words("  bash -l "), ["bash", "-l"]);
        assert_eq!(split_words("\"/a b/sh\" x"), ["/a b/sh", "x"]);
        assert!(split_words("   ").is_empty());
    }

    #[test]
    fn finds_programs() {
        assert!(find("sh").is_some());
        assert!(find("/bin/sh").is_some());
        assert!(find("/etc/passwd").is_none(), "not executable");
        assert!(find("surely-not-a-real-program").is_none());
    }
}
