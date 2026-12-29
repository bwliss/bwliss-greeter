// SPDX-License-Identifier: MPL-2.0
//! Login user and Wayland/X11 session discovery for bwliss-greeter.

use std::fs;
use std::path::{Path, PathBuf};

use super::shared::{initials_for, GreeterUser};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionEntry {
    pub id: String,
    pub name: String,
    pub exec: Vec<String>,
    pub wayland: bool,
}

impl SessionEntry {
    pub fn icon(&self) -> &'static str {
        let low = self.name.to_ascii_lowercase();
        if low.contains("bwliss") || low.contains("kit") {
            "auto_awesome"
        } else if self.wayland {
            "desktop_windows"
        } else {
            "terminal"
        }
    }
}

pub fn discover_users() -> Vec<GreeterUser> {
    let content = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let mut users = parse_passwd(&content);
    if users.is_empty() {
        let fallback = std::env::var("USER").unwrap_or_else(|_| "user".to_owned());
        users.push(GreeterUser::new(fallback.clone(), fallback));
    }
    if let Some(last) = load_last_user() {
        if let Some(pos) = users.iter().position(|u| u.username == last) {
            let user = users.remove(pos);
            users.insert(0, user);
        }
    }
    users
}

pub fn parse_passwd(content: &str) -> Vec<GreeterUser> {
    let mut users = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() < 7 {
            continue;
        }
        let username = fields[0].trim();
        let Ok(uid) = fields[2].parse::<u32>() else {
            continue;
        };
        if !(1000..=60_000).contains(&uid) || username == "nobody" {
            continue;
        }
        let shell = fields[6].trim();
        if shell.ends_with("/nologin") || shell.ends_with("/false") || shell.is_empty() {
            continue;
        }
        let gecos = fields[4]
            .split(',')
            .next()
            .unwrap_or("")
            .trim();
        let display = if gecos.is_empty() { username } else { gecos };
        users.push(GreeterUser {
            username: username.to_owned(),
            display_name: display.to_owned(),
            initials: initials_for(display, username),
        });
    }
    users
}

pub fn discover_sessions() -> Vec<SessionEntry> {
    let mut sessions = Vec::new();
    for (dir, wayland) in [
        ("/usr/share/wayland-sessions", true),
        ("/usr/local/share/wayland-sessions", true),
        ("/usr/share/xsessions", false),
    ] {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            if let Ok(content) = fs::read_to_string(&path) {
                if let Some(session) = parse_desktop_session(&path, &content, wayland) {
                    if !sessions.iter().any(|s: &SessionEntry| s.name == session.name) {
                        sessions.push(session);
                    }
                }
            }
        }
    }
    sessions.sort_by(|a, b| {
        let rank = |s: &SessionEntry| -> u8 {
            let low = s.name.to_ascii_lowercase();
            if low.contains("bwliss") {
                0
            } else if low.contains("kit") {
                1
            } else if s.wayland {
                2
            } else {
                3
            }
        };
        rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
    });
    if sessions.is_empty() {
        sessions.push(SessionEntry {
            id: "bwliss".to_owned(),
            name: "Bwliss".to_owned(),
            exec: vec!["bwliss-session".to_owned()],
            wayland: true,
        });
    }
    sessions
}

pub fn parse_desktop_session(path: &Path, content: &str, wayland: bool) -> Option<SessionEntry> {
    let mut in_entry = false;
    let mut name = None;
    let mut exec = None;
    let mut hidden = false;
    for raw in content.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "Name" if name.is_none() => name = Some(value.trim().to_owned()),
            "Exec" => exec = Some(value.trim().to_owned()),
            "Hidden" | "NoDisplay" if value.trim().eq_ignore_ascii_case("true") => hidden = true,
            _ => {}
        }
    }
    if hidden {
        return None;
    }
    let exec_line = exec?;
    let argv = split_exec(&exec_line);
    if argv.is_empty() {
        return None;
    }
    let id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session")
        .to_owned();
    Some(SessionEntry {
        name: name.unwrap_or_else(|| id.clone()),
        id,
        exec: argv,
        wayland,
    })
}

fn split_exec(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in line.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    args
}

fn last_user_path() -> Option<PathBuf> {
    if Path::new("/var/lib/bwliss-greeter").is_dir() {
        Some(PathBuf::from("/var/lib/bwliss-greeter/last-user"))
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
            .map(|dir| dir.join("bwliss-greeter-last-user"))
    }
}

pub fn load_last_user() -> Option<String> {
    let path = last_user_path()?;
    let text = fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub fn save_last_user(username: &str) {
    if username.trim().is_empty() {
        return;
    }
    if let Some(path) = last_user_path() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, username.trim());
    }
}

pub fn read_caps_lock() -> bool {
    let Ok(entries) = fs::read_dir("/sys/class/leds") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().contains("capslock") {
            if let Ok(val) = fs::read_to_string(entry.path().join("brightness")) {
                if val.trim() != "0" {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_passwd_human_users() {
        let passwd = "\
root:x:0:0:root:/root:/bin/bash
nobody:x:65534:65534:Kernel Overflow:/:/usr/sbin/nologin
greeter:x:960:960:greetd:/var/lib/greetd:/usr/bin/nologin
miles:x:1000:1000:Miles Davis,,,:/home/miles:/bin/zsh
arthur:x:1001:1001::/home/arthur:/bin/bash
";
        let users = parse_passwd(passwd);
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].username, "miles");
        assert_eq!(users[0].display_name, "Miles Davis");
        assert_eq!(users[0].initials, "MD");
        assert_eq!(users[1].username, "arthur");
        assert_eq!(users[1].display_name, "arthur");
    }

    #[test]
    fn parses_desktop_session_entry() {
        let content = "[Desktop Entry]\nName=Bwliss\nExec=bwliss-session\nType=Application\n";
        let session =
            parse_desktop_session(Path::new("/usr/share/wayland-sessions/bwliss.desktop"), content, true)
                .unwrap();
        assert_eq!(session.id, "bwliss");
        assert_eq!(session.name, "Bwliss");
        assert_eq!(session.exec, vec!["bwliss-session"]);
        assert!(session.wayland);
    }
}
