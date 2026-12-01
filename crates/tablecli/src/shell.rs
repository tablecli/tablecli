//! Running a command line the user wrote (`password_command`,
//! `before_connect`, `$VISUAL`) through the system's shell.

use std::process::Command;

/// A command that hands `line` to the shell as written: `sh -c` on Unix,
/// `cmd /C` on Windows.
pub(crate) fn command(line: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut command = Command::new("cmd");
        // `cmd` doesn't read its command line the way programs do. An
        // argument is normally written with `"` as `\"`, which `cmd`
        // passes on as it stands: a quoted path or argument in the line
        // arrived with the backslashes in it. So the line is given
        // unchanged (`raw_arg`), inside one pair of quotes that `/S`
        // makes `cmd` take off again whatever is in between.
        command.args(["/S", "/C"]).raw_arg(format!("\"{line}\""));
        command
    }
    #[cfg(not(windows))]
    {
        let mut command = Command::new("sh");
        command.arg("-c").arg(line);
        command
    }
}

#[cfg(test)]
mod tests {
    /// Quotes in the line reach the shell as written. `echo` shows it:
    /// `sh` takes the quotes for itself and prints the words, `cmd`'s
    /// `echo` prints its line as it got it, quotes included, and would
    /// show a backslash in front of each had the line been rewritten.
    #[test]
    fn quotes_reach_the_shell_as_written() {
        let out = super::command(r#"echo "a b" c"#).output().expect("runs");
        assert!(out.status.success(), "{out:?}");
        let said = String::from_utf8_lossy(&out.stdout);
        let want = if cfg!(windows) { r#""a b" c"# } else { "a b c" };
        assert_eq!(said.trim_end(), want);
    }

    /// Why the line isn't an ordinary argument on Windows: this is how
    /// `cmd` then gets it. Should this stop holding, [`super::command`]
    /// can go back to a plain argument.
    #[cfg(windows)]
    #[test]
    fn an_ordinary_argument_is_rewritten_before_cmd_sees_it() {
        let out = std::process::Command::new("cmd")
            .args(["/C", r#"echo "a b" c"#])
            .output()
            .expect("runs");
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(said.contains('\\'), "{said:?}");
    }
}
