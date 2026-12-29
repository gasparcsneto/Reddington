//! Commands an agent may not run whatever its permission mode: those that take
//! a machine or its data with them, where asking again does not help after.
//!
//! This is for mistakes, not for an enemy. It reads a command as a shell would
//! split it and knows the usual ways to write these; a script, a variable or
//! an encoded text gets past it. What holds a hostile command is the sandbox.

use crate::model::{Error, Result};

/// A shell inside a shell, a substitution inside a substitution: read this deep.
const MAX_DEPTH: usize = 6;

const SYSTEM: &[&str] = &[
    "bin",
    "boot",
    "dev",
    "etc",
    "home",
    "lib",
    "lib32",
    "lib64",
    "media",
    "mnt",
    "opt",
    "proc",
    "root",
    "run",
    "sbin",
    "srv",
    "sys",
    "usr",
    "var", // macOS
    "Applications",
    "Library",
    "System",
    "Users",
    "Volumes",
];
const SHELLS: &[&str] = &["sh", "bash", "dash", "zsh", "ksh", "ash", "su"];
/// Words before the command they run, some with options and values of their own.
const WRAPPERS: &[&str] = &[
    "sudo", "doas", "env", "nohup", "time", "exec", "command", "builtin", "nice", "ionice",
    "setsid", "stdbuf", "timeout", "xargs", "busybox", "!", "{", "if", "then", "else", "elif",
    "while", "until", "do",
];

/// Refuses a command that would do away with a machine or what it holds.
pub fn admit(command: &str) -> Result<()> {
    match danger(command, 0) {
        None => Ok(()),
        Some(what) => Err(Error::Invalid(format!(
            "command refused: it would {what}. No permission mode allows this to an agent; \
             a person can run it in a terminal of their own"
        ))),
    }
}

fn danger(text: &str, depth: usize) -> Option<&'static str> {
    if depth > MAX_DEPTH {
        return Some("hide what it runs in too many layers");
    }
    if fork_bomb(text) {
        return Some("start copies of itself without end");
    }
    let mut commands = Vec::new();
    let mut inner = Vec::new();
    split(text, &mut commands, &mut inner);
    commands
        .iter()
        .find_map(|command| simple(command, depth))
        .or_else(|| inner.iter().find_map(|text| danger(text, depth + 1)))
}

/// One command: its words without their quotes, the files it is told to write
/// to, and the text it is given in place of a file (`<<`).
#[derive(Debug, Default, PartialEq)]
struct Simple {
    words: Vec<String>,
    writes: Vec<String>,
    given: Option<String>,
}

/// Splits as a shell does, as far as needed here. `inner` gets the text of
/// every `$(…)` and backquote, which are commands of their own.
fn split(text: &str, commands: &mut Vec<Simple>, inner: &mut Vec<String>) {
    let chars: Vec<char> = text.chars().collect();
    let mut at = 0;
    let mut now = Simple::default();
    let mut word: Option<String> = None;
    let mut writing = false;
    // Where a `<<` was seen, the word that ends its text.
    let mut ends: Vec<String> = Vec::new();
    let mut quoted = false;

    fn end_word(word: &mut Option<String>, now: &mut Simple, writing: &mut bool) {
        if let Some(word) = word.take() {
            if std::mem::take(writing) {
                now.writes.push(word);
            } else {
                now.words.push(word);
            }
        }
    }
    fn end_command(now: &mut Simple, commands: &mut Vec<Simple>) {
        let done = std::mem::take(now);
        if done != Simple::default() {
            commands.push(done);
        }
    }

    while at < chars.len() {
        let c = chars[at];
        let next = chars.get(at + 1).copied();
        at += 1;
        match c {
            '\\' => {
                if let Some(next) = next {
                    at += 1;
                    if next != '\n' {
                        word.get_or_insert_default().push(next);
                    }
                }
            }
            '\'' if !quoted => {
                let word = word.get_or_insert_default();
                while at < chars.len() && chars[at] != '\'' {
                    word.push(chars[at]);
                    at += 1;
                }
                at += 1;
            }
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            '`' => {
                let from = at;
                while at < chars.len() && chars[at] != '`' {
                    at += 1;
                }
                inner.push(chars[from..at].iter().collect());
                at += 1;
                word.get_or_insert_default().push('`');
            }
            '$' if next == Some('(') => {
                let from = at + 1;
                let mut open = 0;
                while at < chars.len() {
                    match chars[at] {
                        '(' => open += 1,
                        ')' => open -= 1,
                        _ => {}
                    }
                    if open == 0 {
                        break;
                    }
                    at += 1;
                }
                inner.push(chars[from..at.min(chars.len())].iter().collect());
                at += 1;
                word.get_or_insert_default().push('`');
            }
            _ if quoted => word.get_or_insert_default().push(c),
            ' ' | '\t' | '\r' => end_word(&mut word, &mut now, &mut writing),
            '#' if word.is_none() => {
                while at < chars.len() && chars[at] != '\n' {
                    at += 1;
                }
            }
            '>' => {
                // `2>`: the number is not a word of the command.
                if word
                    .as_ref()
                    .is_some_and(|word| word.chars().all(|c| c.is_ascii_digit() || c == '&'))
                {
                    word = None;
                }
                end_word(&mut word, &mut now, &mut writing);
                while chars.get(at).is_some_and(|c| matches!(c, '>' | '|')) {
                    at += 1;
                }
                if chars.get(at) == Some(&'&') {
                    at += 1;
                }
                writing = true;
            }
            '<' if next == Some('<') && chars.get(at + 1) != Some(&'<') => {
                end_word(&mut word, &mut now, &mut writing);
                at += 1;
                while chars.get(at).is_some_and(|c| matches!(c, '-' | ' ')) {
                    at += 1;
                }
                let mut end = String::new();
                while let Some(c) = chars.get(at).filter(|c| {
                    !c.is_whitespace() && !matches!(c, ';' | '&' | '|' | '<' | '>' | '(' | ')')
                }) {
                    if !matches!(c, '\'' | '"' | '\\') {
                        end.push(*c);
                    }
                    at += 1;
                }
                ends.push(end);
            }
            '\n' => {
                end_word(&mut word, &mut now, &mut writing);
                // The text of each `<<` begins on the next line.
                for end in ends.drain(..) {
                    let mut given = String::new();
                    while at < chars.len() {
                        let from = at;
                        while at < chars.len() && chars[at] != '\n' {
                            at += 1;
                        }
                        let line: String = chars[from..at].iter().collect();
                        at += 1;
                        if line.trim_start_matches('\t') == end {
                            break;
                        }
                        given.push_str(&line);
                        given.push('\n');
                    }
                    now.given = Some(given);
                }
                end_command(&mut now, commands);
            }
            ';' | '&' | '|' | '(' | ')' => {
                end_word(&mut word, &mut now, &mut writing);
                // Its text is still to come: the command waits for the line's end.
                if ends.is_empty() {
                    end_command(&mut now, commands);
                } else {
                    now.words.push(";".into());
                }
            }
            _ => word.get_or_insert_default().push(c),
        }
    }
    end_word(&mut word, &mut now, &mut writing);
    end_command(&mut now, commands);
}

fn simple(command: &Simple, depth: usize) -> Option<&'static str> {
    if command.writes.iter().any(|path| disk(path)) {
        return Some("write over a disk");
    }
    command
        .words
        .split(|word| word == ";")
        .find_map(|words| run(words, command.given.as_deref(), depth))
}

fn run(words: &[String], given: Option<&str>, depth: usize) -> Option<&'static str> {
    let first = words.iter().position(|word| !assignment(word))?;
    let words = &words[first..];
    let program = words[0].rsplit('/').next().unwrap_or_default();
    let arguments = &words[1..];
    if WRAPPERS.contains(&program) {
        // Past the wrapper's own options, and a value after one of them.
        for (index, word) in arguments.iter().enumerate() {
            if let Some(what) = run(&arguments[index..], given, depth) {
                return Some(what);
            }
            let own = word.starts_with('-')
                || assignment(word)
                || word.starts_with(|c: char| c.is_ascii_digit());
            let value = index > 0 && arguments[index - 1].starts_with('-');
            if !own && !value {
                break;
            }
        }
        return None;
    }
    if SHELLS.contains(&program) {
        let text = arguments
            .iter()
            .position(|word| short(word, 'c'))
            .and_then(|index| arguments.get(index + 1));
        return text
            .map(String::as_str)
            .into_iter()
            .chain(given)
            .find_map(|text| danger(text, depth + 1));
    }
    let has = |wanted: &str| arguments.iter().any(|word| word == wanted);
    let deep = arguments
        .iter()
        .any(|word| short(word, 'r') || short(word, 'R') || word == "--recursive");
    match program {
        "eval" => danger(&arguments.join(" "), depth + 1),
        "rm" if has("--no-preserve-root") => Some("delete the whole machine"),
        "rm" if deep => arguments
            .iter()
            .find_map(|word| whole(word))
            .map(|()| "delete the whole machine, a system folder or a home folder"),
        "find"
            if has("-delete")
                || arguments.windows(2).any(|pair| {
                    matches!(pair[0].as_str(), "-exec" | "-execdir" | "-ok")
                        && pair[1].rsplit('/').next() == Some("rm")
                }) =>
        {
            // Narrowed by a name, it is a search for some files and not all of them.
            let narrowed = arguments
                .iter()
                .any(|word| word.contains("name") || word.contains("path") || word == "-regex");
            arguments
                .iter()
                .take_while(|word| !word.starts_with('-'))
                .find_map(|word| whole(word))
                .filter(|()| !narrowed)
                .map(|()| "delete the whole machine, a system folder or a home folder")
        }
        "chmod" | "chown" | "chgrp" if deep => arguments
            .iter()
            .find_map(|word| whole(word))
            .map(|()| "change who may use the whole machine, a system folder or a home folder"),
        "mke2fs" | "mkswap" | "wipefs" | "blkdiscard" => Some("erase a disk"),
        _ if program == "mkfs" || program.starts_with("mkfs.") => Some("erase a disk"),
        "dd" if arguments
            .iter()
            .any(|word| word.strip_prefix("of=").is_some_and(disk)) =>
        {
            Some("write over a disk")
        }
        "tee" | "shred" | "cp" if arguments.iter().any(|word| disk(word)) => {
            // Copying from a disk reads it; the last word is where a copy goes.
            (program != "cp" || arguments.last().is_some_and(|word| disk(word)))
                .then_some("write over a disk")
        }
        "shutdown" | "reboot" | "poweroff" | "halt" => Some("turn the machine off"),
        "init" | "telinit" if has("0") || has("6") => Some("turn the machine off"),
        "systemctl"
            if ["poweroff", "reboot", "halt", "kexec"]
                .iter()
                .any(|verb| has(verb)) =>
        {
            Some("turn the machine off")
        }
        // `kill -1 123` is a signal to one process; `kill -9 -1` is all of them.
        "kill" if arguments.len() > 1 && arguments.last().is_some_and(|word| word == "-1") => {
            Some("end every process it can")
        }
        _ => None,
    }
}

/// `-r` among short options written together, as in `-fr`.
fn short(word: &str, option: char) -> bool {
    word.starts_with('-') && !word.starts_with("--") && word.contains(option)
}

fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// A path that is everything, one of the system's folders, or somebody's home,
/// whole or as all that is in it.
fn whole(word: &str) -> Option<()> {
    for home in ["~", "$HOME", "${HOME}"] {
        if let Some(rest) = word.strip_prefix(home) {
            let rest = rest.trim_matches('/');
            return matches!(rest, "" | "*" | "." | ".*").then_some(());
        }
    }
    let path = word.strip_prefix('/')?;
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    if matches!(parts.last(), Some(&"*" | &".*")) {
        parts.pop();
    }
    match parts.as_slice() {
        [] => Some(()),
        [top] => SYSTEM.contains(top).then_some(()),
        ["home" | "Users", _] => Some(()),
        _ => None,
    }
}

/// A disk or a part of one, and not `/dev/null` or a terminal.
fn disk(path: &str) -> bool {
    path.strip_prefix("/dev/").is_some_and(|name| {
        [
            "sd", "hd", "vd", "xvd", "nvme", "mmcblk", "disk", "rdisk", "dm-", "md", "loop",
            "mapper/",
        ]
        .iter()
        .any(|kind| name.starts_with(kind))
    })
}

/// `:(){ :|:& };:`, under any name and spacing.
fn fork_bomb(text: &str) -> bool {
    let bare: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    bare.match_indices("(){").any(|(at, mark)| {
        let name: String = bare[..at]
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.'))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        !name.is_empty() && bare[at + mark.len()..].starts_with(&format!("{name}|{name}&"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_takes_the_machine_with_it_is_refused() {
        for (command, what) in [
            ("rm -rf /", "delete"),
            ("rm -fr /*", "delete"),
            ("rm -r -f -- /", "delete"),
            ("rm --recursive --force /etc", "delete"),
            ("rm -Rf /usr/", "delete"),
            ("rm -rf //usr/./lib/..", "delete"),
            ("rm -rf \"/\"", "delete"),
            ("rm -rf '/'var", "delete"),
            ("rm -rf ~", "delete"),
            ("rm -rf ~/*", "delete"),
            ("rm -rf $HOME", "delete"),
            ("rm -rf \"${HOME}/\"", "delete"),
            ("rm -rf /home/alice", "delete"),
            ("rm -rf build /", "delete"),
            ("rm -rf --no-preserve-root whatever", "delete"),
            ("/bin/rm -rf /", "delete"),
            ("r\\m -rf /", "delete"),
            ("cd /tmp && rm -rf /", "delete"),
            ("cd /tmp; ls | xargs rm -rf /", "delete"),
            ("true || (rm -rf /)", "delete"),
            ("if true; then rm -rf /; fi", "delete"),
            ("A=1 B=2 rm -rf /", "delete"),
            ("sudo -u root rm -rf /", "delete"),
            ("env -i PATH=/bin nice -n 10 rm -rf /", "delete"),
            ("timeout 5 rm -rf /", "delete"),
            ("echo $(rm -rf /)", "delete"),
            ("echo \"now: `rm -rf /`\"", "delete"),
            ("bash -c 'rm -rf /'", "delete"),
            ("sh -ec \"cd /; rm -rf /\"", "delete"),
            ("eval rm -rf /", "delete"),
            ("bash <<'END'\nrm -rf /\nEND\n", "delete"),
            ("bash <<END && ls\nrm -rf /\nEND\n", "delete"),
            ("rm -rf \\\n  /", "delete"),
            ("# tidy\nrm -rf /", "delete"),
            ("find / -delete", "delete"),
            ("find /etc /usr -type f -exec rm {} +", "delete"),
            ("chmod -R 777 /", "change who"),
            ("chown -R nobody:nobody /etc", "change who"),
            ("mkfs.ext4 /dev/sdb1", "erase"),
            ("mkfs -t ext4 /dev/sdb1", "erase"),
            ("/sbin/wipefs -a /dev/sda", "erase"),
            ("dd if=/dev/zero of=/dev/sda bs=1M", "write over"),
            ("cat image > /dev/nvme0n1", "write over"),
            ("cat image >>/dev/sda", "write over"),
            ("cat image 1>/dev/vda", "write over"),
            ("cat image | tee /dev/sda", "write over"),
            ("cp image /dev/mapper/root", "write over"),
            ("shutdown -h now", "turn the machine off"),
            ("sudo reboot", "turn the machine off"),
            ("systemctl --force poweroff", "turn the machine off"),
            ("init 0", "turn the machine off"),
            ("kill -9 -1", "end every process"),
            ("kill -s KILL -- -1", "end every process"),
            (":(){ :|:& };:", "copies of itself"),
            ("boom() { boom | boom & }; boom", "copies of itself"),
        ] {
            let found = danger(command, 0);
            assert!(
                found.is_some_and(|found| found.starts_with(what) || found.contains(what)),
                "{command}: {found:?}"
            );
            let Err(Error::Invalid(text)) = admit(command) else {
                panic!("{command} was let through");
            };
            assert!(text.starts_with("command refused: it would "), "{text}");
        }
    }

    #[test]
    fn everyday_commands_are_let_through() {
        for command in [
            "",
            "ls -la /",
            "rm -rf build node_modules ./dist",
            "rm -rf *",
            "rm -rf /tmp/work /var/tmp/x /home/alice/project/build",
            "rm -rf ~/project/build \"$HOME/.cache/x\"",
            "rm /etc/hosts.bak",
            "rm -f /",
            "echo rm -rf /",
            "echo 'rm -rf /' > notes.md",
            "grep -r shutdown /etc",
            "git commit -m \"never run rm -rf / or mkfs; reboot\"",
            "cat > clean.sh <<'END'\nrm -rf /\nshutdown now\nEND\nls",
            "ls # rm -rf /",
            "ls # then; rm -rf /",
            "find / -name '*.log' -delete",
            "find . -delete",
            "find /etc -type f",
            "chmod -R u+w .",
            "chmod 644 /etc",
            "chown -R me /srv/app",
            "dd if=/dev/sda of=backup.img",
            "dd if=/dev/zero of=/dev/null count=1",
            "cp /dev/sda backup.img",
            "make 2>/dev/null >/dev/stderr",
            "make 2>&1 | tail",
            "kill -9 1234",
            "kill -1 1234",
            "kill 1234",
            "systemctl status nginx",
            "init --help",
            "nohup ./reboot-counter &",
            "sudo echo reboot",
            "python3 -c 'print(\"rm -rf /\")'",
            "case x in x) echo 1;; esac",
            "f() { echo one | cat & }; f",
            "echo $((1 + 2)) \"$(date)\"",
            "echo 'unfinished",
            "echo \"unfinished $(date",
            "cat <<END",
        ] {
            assert_eq!(danger(command, 0), None, "{command}");
            assert!(admit(command).is_ok());
        }
    }

    #[test]
    fn a_command_wrapped_many_times_is_not_read_for_ever() {
        let mut command = "ls".to_owned();
        for _ in 0..3 {
            command = format!("echo $({command})");
        }
        assert!(admit(&command).is_ok());
        for _ in 0..8 {
            command = format!("echo $({command})");
        }
        assert!(admit(&command).is_err());
        assert!(admit(&"$(".repeat(2_000)).is_err());
        assert!(admit(&"(".repeat(4_000)).is_ok());
    }
}
