//! Keeps Windows user names out of the log files, so a log is safe to share.

use std::borrow::Cow;
use std::io::{self, Write};

const USERS_DIR: &[u8] = b"users";
const PLACEHOLDER: &str = "<user>";

fn is_separator(byte: u8) -> bool {
    matches!(byte, b'\\' | b'/')
}

/// `line` with the folder name after every `\Users\` replaced. That folder is named after the
/// user. Debug output doubles the backslashes, so any number of separators counts.
///
/// A name may contain spaces, so it ends only at a character that can't be in one. A path that
/// stops at the name can therefore take some of the text after it along.
pub fn without_user_names(line: &str) -> Cow<'_, str> {
    let bytes = line.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut at = 1;
    while at + USERS_DIR.len() < bytes.len() {
        let after = at + USERS_DIR.len();
        if !is_separator(bytes[at - 1])
            || !bytes[at..after].eq_ignore_ascii_case(USERS_DIR)
            || !is_separator(bytes[after])
        {
            at += 1;
            continue;
        }
        let rest = &bytes[after..];
        let name = after + rest.iter().take_while(|b| is_separator(**b)).count();
        let end = bytes[name..]
            .iter()
            .position(|b| b.is_ascii_control() || br#"\/"<>|:*?"#.contains(b))
            .map_or(bytes.len(), |n| name + n);
        if end > name {
            // Both ends sit next to an ASCII character or the end, so they are char boundaries.
            out.push_str(&line[copied..name]);
            out.push_str(PLACEHOLDER);
            copied = end;
        }
        // Step over the separator that ends the name: it can start the next match.
        at = end.max(name) + 1;
    }
    if copied == 0 {
        return Cow::Borrowed(line);
    }
    out.push_str(&line[copied..]);
    Cow::Owned(out)
}

/// Log writer that applies [`without_user_names`]. `tracing-subscriber` hands over each event as
/// one complete buffer, so a path is never split between two writes.
pub struct LogWriter<W>(pub W);

impl<W: Write> Write for LogWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let line = String::from_utf8_lossy(buf);
        self.0.write_all(without_user_names(&line).as_bytes())?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Keep the latest panic location even when asynchronous logging cannot flush.
/// Do not record user input, full paths, panic payloads or process arguments.
pub fn install_panic_log(program: &'static str) {
    let Some(base) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let dir = std::path::PathBuf::from(base)
        .join("Millivolt")
        .join("logs");
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(location) = info.location() {
            let source = location
                .file()
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("unknown");
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(
                dir.join(format!("{program}-panic.log")),
                format!(
                    "{program} {} panicked at {source}:{}\n",
                    crate::APP_VERSION,
                    location.line()
                ),
            );
        }
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_names_are_left_out_of_paths() {
        for (line, expected) in [
            // As the service logs a client (debug output, doubled backslashes).
            (
                r#"client_image="C:\\Users\\Jane\\AppData\\python.exe" pid=1"#,
                r#"client_image="C:\\Users\\<user>\\AppData\\python.exe" pid=1"#,
            ),
            (r"C:\Users\Jane Doe\a.json", r"C:\Users\<user>\a.json"),
            (r"\\?\c:\USERS\Jörgen\a", r"\\?\c:\USERS\<user>\a"),
            (
                "C:/Users/jane/a and D:/Users/joe/b",
                "C:/Users/<user>/a and D:/Users/<user>/b",
            ),
            // The path stops at the name.
            (r"C:\Users\Jane", r"C:\Users\<user>"),
            ("C:\\Users\\Åsa\n", "C:\\Users\\<user>\n"),
            (r"C:\Users\Jane: denied", r"C:\Users\<user>: denied"),
            // Two in a row, where one separator ends the first and starts the second.
            (
                r"C:\Users\Jane\Users\Joe\a",
                r"C:\Users\<user>\Users\<user>\a",
            ),
        ] {
            assert_eq!(without_user_names(line), expected);
        }
    }

    #[test]
    fn other_lines_stay_as_they_are() {
        for line in [
            "",
            "users",
            r"\Users\",
            r"C:\Program Files\Millivolt\millivolt.exe",
            r"C:\ProgramData\Millivolt\superusers\a",
            "2 users signed in",
        ] {
            assert!(matches!(without_user_names(line), Cow::Borrowed(l) if l == line));
        }
    }

    #[test]
    fn the_writer_reports_the_original_length() {
        let mut out = LogWriter(Vec::new());
        out.write_all(b"C:\\Users\\Bartholomew\\a\n").unwrap();
        out.write_all(b"C:\\Users\\Al\\a\n").unwrap();
        assert_eq!(out.0, b"C:\\Users\\<user>\\a\nC:\\Users\\<user>\\a\n");
    }
}
