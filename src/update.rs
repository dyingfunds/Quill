//! Updates from the project's GitHub releases.
//!
//! Every release has a VERSION file, a program for each kind of computer, and a checksum for each
//! program. Nothing is installed until it is asked for, and nothing about you is sent.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, PartialEq, Debug)]
pub enum Status {
    Idle,
    Checking,
    UpToDate,
    Available(String),
    Installing(String),
    Installed(String),
    Failed(String),
}

impl Status {
    pub fn busy(&self) -> bool {
        matches!(self, Status::Checking | Status::Installing(_))
    }
}

/// `owner/name`, from a link or from just that. `typed` wins over what was built in.
pub fn repository(typed: &str) -> Option<String> {
    let text = if typed.trim().is_empty() { option_env!("QUILL_REPO").unwrap_or(env!("CARGO_PKG_REPOSITORY")) } else { typed };
    slug(text)
}

fn slug(text: &str) -> Option<String> {
    let mut t = text.trim();
    for prefix in ["https://", "http://", "ssh://", "git@", "www."] {
        t = t.strip_prefix(prefix).unwrap_or(t);
    }
    let linked = t.strip_prefix("github.com").and_then(|r| r.strip_prefix(['/', ':']));
    let t = linked.unwrap_or(t);
    let mut parts = t.split(['/', '?', '#']);
    let (owner, name) = (parts.next()?, parts.next()?);
    // Anything after owner/name only makes sense in a link to a page of the repository.
    if linked.is_none() && parts.next().is_some() {
        return None;
    }
    let name = name.strip_suffix(".git").unwrap_or(name);
    let ok = |s: &str, extra: &str| {
        !s.is_empty() && s.len() <= 100 && !s.starts_with(['.', '-']) && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    (ok(owner, "-") && ok(name, "-_.")).then(|| format!("{owner}/{name}"))
}

fn version(text: &str) -> Option<(u32, u32, u32)> {
    let mut n = text.split('.').map(|p| {
        let plain = !p.is_empty() && p.len() <= 6 && p.chars().all(|c| c.is_ascii_digit());
        plain.then(|| p.parse().ok()).flatten()
    });
    let v = (n.next()??, n.next()??, n.next()??);
    n.next().is_none().then_some(v)
}

/// Downloads a link. Only HTTPS is allowed, even after a redirect.
fn fetch(url: &str, seconds: u32, most: u32) -> Result<Vec<u8>, String> {
    let out = Command::new("curl")
        .args(["-q", "-fsSL", "--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"])
        .args(["--connect-timeout", "15", "--max-time", &seconds.to_string()])
        .args(["--max-filesize", &most.to_string(), "-A", "quill", "--", url])
        .stdin(std::process::Stdio::null())
        .output();
    match out {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err("Updates need a program called curl. Please install it.".into()),
        Err(e) => Err(format!("curl could not be started: {e}")),
        Ok(out) if out.status.success() && out.stdout.len() <= most as usize => Ok(out.stdout),
        Ok(out) => Err(match out.status.code() {
            Some(6 | 7) => "GitHub could not be reached. Are you online?".into(),
            Some(22) => "not found".into(),
            Some(28) => "GitHub took too long to answer.".into(),
            Some(35 | 60) => "A secure connection to GitHub could not be made.".into(),
            _ => "The download did not work.".into(),
        }),
    }
}

/// The newest version, if it is newer than this one.
pub fn check(repo: &str) -> Status {
    let url = format!("https://github.com/{repo}/releases/latest/download/VERSION");
    let text = match fetch(&url, 30, 4096) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).trim().to_string(),
        Err(e) if e == "not found" => return Status::Failed(format!("No release was found at github.com/{repo}.")),
        Err(e) => return Status::Failed(e),
    };
    match (version(&text), version(CURRENT)) {
        (Some(new), Some(now)) if new > now => Status::Available(text),
        (Some(_), Some(_)) => Status::UpToDate,
        _ => Status::Failed("The release's version number could not be read.".into()),
    }
}

/// Where this program is. Linux marks the path once the file has been replaced by an update.
fn program() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?;
    let text = path.to_str()?;
    Some(PathBuf::from(text.strip_suffix(" (deleted)").unwrap_or(text)))
}

pub fn install(repo: &str, new: &str) -> Status {
    match program().ok_or("Quill could not find its own file.".to_string()).and_then(|p| install_at(repo, new, &p)) {
        Ok(()) => Status::Installed(new.into()),
        Err(e) => Status::Failed(e),
    }
}

fn install_at(repo: &str, new: &str, program: &Path) -> Result<(), String> {
    // Never go backwards, and never put anything but a plain version into a link.
    if version(new).zip(version(CURRENT)).is_none_or(|(new, now)| new <= now) {
        return Err("That version is not newer than this one.".into());
    }
    let asset = format!("quill-{}-linux", std::env::consts::ARCH);
    let base = format!("https://github.com/{repo}/releases/download/v{new}/{asset}");
    let missing = |e: String| match e.as_str() {
        "not found" => format!("Version {new} has no build for this kind of computer ({}).", std::env::consts::ARCH),
        _ => e,
    };
    let sum = fetch(&format!("{base}.sha256"), 30, 4096).map_err(missing)?;
    let bytes = fetch(&base, 600, 100_000_000).map_err(missing)?;

    // Next to the program, so that moving it into place is a single step.
    let temp = program.with_file_name(format!(".quill-update-{}", std::process::id()));
    let result = place(&temp, &bytes, &sum, new, program);
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn place(temp: &Path, bytes: &[u8], sum: &[u8], new: &str, program: &Path) -> Result<(), String> {
    let denied = |e: std::io::Error| format!("The update could not be saved where Quill is installed: {e}");
    let _ = fs::remove_file(temp);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(temp).map_err(denied)?;
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(denied)?;
    drop(file);

    let expected = String::from_utf8_lossy(sum).split_whitespace().next().unwrap_or("").to_lowercase();
    let out = Command::new("sha256sum").arg("--").arg(temp).output().map_err(|e| format!("The update could not be checked: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    // sha256sum puts a backslash first when the file's name needed escaping.
    let actual = text.split_whitespace().next().unwrap_or("").trim_start_matches('\\');
    if expected.len() != 64 || actual != expected {
        return Err("The download was damaged, so nothing was changed. Please try again.".into());
    }

    // Make sure it runs here, and is what it says it is, before it replaces anything.
    fs::set_permissions(temp, fs::Permissions::from_mode(0o755)).map_err(denied)?;
    let said = Command::new(temp).arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    if said.ok() != Some(format!("quill {new}")) {
        return Err("The new version does not run on this computer, so nothing was changed.".into());
    }
    fs::rename(temp, program).map_err(denied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories() {
        for good in [
            "me/quill", " me/quill ", "https://github.com/me/quill", "https://github.com/me/quill/", "github.com/me/quill.git",
            "http://www.github.com/me/quill/releases", "git@github.com:me/quill.git", "ssh://git@github.com/me/quill", "https://github.com/me/quill?tab=readme#x",
        ] {
            assert_eq!(slug(good).as_deref(), Some("me/quill"), "{good}");
        }
        for bad in ["", "quill", "me/", "/quill", "me/qu ill", "../quill", "me/..", "-o/quill", "me/quill/../x", "https://evil.com/me/quill", "github.com.evil.com/a/b", "a/b;rm", "me/é"] {
            assert_eq!(slug(bad), None, "{bad}");
        }
        assert_eq!(slug("a/b.c_d-e").as_deref(), Some("a/b.c_d-e"));
    }

    #[test]
    fn versions() {
        assert!(version("0.10.0") > version("0.9.9"));
        assert!(version(CURRENT).is_some());
        for bad in ["", "1", "1.2", "1.2.3.4", "v1.2.3", "1.2.x", "1.2.3-beta", "+1.2.3", "1.2.9999999", "1..3", "../../x"] {
            assert_eq!(version(bad), None, "{bad}");
        }
    }

    #[test]
    fn never_goes_backwards() {
        let target = std::env::temp_dir().join("quill-never-written");
        for v in ["0.0.1", CURRENT, "../evil", ""] {
            assert!(install_at("a/b", v, &target).is_err());
        }
        assert!(!target.exists());
    }

    #[test]
    fn only_a_good_download_replaces_anything() {
        let dir = std::env::temp_dir().join(format!("quill-update-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (program, temp) = (dir.join("quill"), dir.join("temp"));
        fs::write(&program, "old").unwrap();
        let script = b"#!/bin/sh\necho quill 9.9.9\n";
        let sum = |data: &[u8]| {
            fs::write(dir.join("sum"), data).unwrap();
            Command::new("sha256sum").arg(dir.join("sum")).output().unwrap().stdout
        };
        let good = sum(script);
        assert!(place(&temp, b"tampered", &good, "9.9.9", &program).unwrap_err().contains("damaged"));
        assert!(place(&temp, script, b"", "9.9.9", &program).unwrap_err().contains("damaged"));
        assert!(place(&temp, script, &good, "9.9.8", &program).unwrap_err().contains("does not run"));
        let junk = b"not a program";
        assert!(place(&temp, junk, &sum(junk), "9.9.9", &program).unwrap_err().contains("does not run"));
        assert_eq!(fs::read(&program).unwrap(), b"old");
        place(&temp, script, &good, "9.9.9", &program).unwrap();
        assert_eq!(fs::read(&program).unwrap(), script);
        assert_eq!(fs::metadata(&program).unwrap().permissions().mode() & 0o777, 0o755);
        fs::remove_dir_all(dir).unwrap();
    }
}
