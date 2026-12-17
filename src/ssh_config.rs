//! Minimal ~/.ssh/config reader: Host blocks, wildcards, Include, and the
//! options Cefiro Terminal uses (HostName, User, Port, IdentityFile, ProxyJump).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
struct Block {
    patterns: Vec<String>,
    options: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
pub struct SshConfig {
    blocks: Vec<Block>,
    /// Files and wildcard-include directories consulted when loading.
    sources: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Resolved {
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_files: Vec<PathBuf>,
    pub proxy_jump: Option<String>,
    pub proxy_command: Option<String>,
    pub forward_agent: Option<bool>,
    pub forward_x11: Option<bool>,
    pub identities_only: Option<bool>,
    /// LocalForward / RemoteForward / DynamicForward, all accumulated.
    pub forwards: Vec<crate::forward::Forward>,
}

pub fn expand_tilde(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(p)
}

/// Shell-style glob with `*` and `?`.
pub fn glob_match(pat: &str, s: &str) -> bool {
    let (p, s): (Vec<char>, Vec<char>) = (pat.chars().collect(), s.chars().collect());
    let (mut pi, mut si, mut star, mut mark) = (0, 0, None, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi].eq_ignore_ascii_case(&s[si])) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = si;
            pi += 1;
        } else if let Some(st) = star {
            pi = st + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn block_matches(patterns: &[String], host: &str) -> bool {
    let mut matched = false;
    for p in patterns {
        if let Some(neg) = p.strip_prefix('!') {
            if glob_match(neg, host) {
                return false;
            }
        } else if glob_match(p, host) {
            matched = true;
        }
    }
    matched
}

fn split_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let idx = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let key = line[..idx].to_ascii_lowercase();
    let value = line[idx..]
        .trim_start_matches(|c: char| c.is_whitespace() || c == '=')
        .trim();
    let value = value.trim_matches('"').to_string();
    Some((key, value))
}

impl SshConfig {
    pub fn load_default() -> Self {
        let mut cfg = SshConfig::default();
        if let Some(home) = dirs::home_dir() {
            let path = home.join(".ssh/config");
            cfg.push_source(path.clone());
            cfg.load_file(&path, 0);
        }
        cfg
    }

    /// Files and directories consulted while loading this config (for change detection).
    pub fn watch_paths(&self) -> &[PathBuf] {
        &self.sources
    }

    fn push_source(&mut self, path: PathBuf) {
        if !self.sources.contains(&path) {
            self.sources.push(path);
        }
    }

    #[cfg(test)]
    pub fn parse(text: &str) -> Self {
        let mut cfg = SshConfig::default();
        cfg.parse_into(text, Path::new("."), 0);
        cfg
    }

    fn load_file(&mut self, path: &Path, depth: usize) {
        if depth > 8 {
            return;
        }
        self.push_source(path.to_path_buf());
        if let Ok(text) = std::fs::read_to_string(path) {
            let base = path.parent().unwrap_or(Path::new(".")).to_path_buf();
            self.parse_into(&text, &base, depth);
        }
    }

    fn parse_into(&mut self, text: &str, base: &Path, depth: usize) {
        // Options before the first Host apply to everyone.
        self.blocks.push(Block {
            patterns: vec!["*".into()],
            options: vec![],
        });
        for line in text.lines() {
            let Some((key, value)) = split_line(line) else { continue };
            match key.as_str() {
                "host" => self.blocks.push(Block {
                    patterns: value.split_whitespace().map(String::from).collect(),
                    options: vec![],
                }),
                // Match blocks are not supported: skip their options.
                "match" => self.blocks.push(Block {
                    patterns: vec![],
                    options: vec![],
                }),
                "include" => {
                    // The block the Include line sits in; options that follow
                    // the include belong to it, not to the included file's last Host.
                    let enclosing = self.blocks.last().map(|b| b.patterns.clone());
                    for inc in value.split_whitespace() {
                        let p = expand_tilde(inc);
                        let p = if p.is_relative() { base.join(p) } else { p };
                        if p.to_string_lossy().contains(['*', '?'])
                            && let Some(dir) = p.parent()
                        {
                            self.push_source(dir.to_path_buf());
                        }
                        for file in expand_include(&p) {
                            self.load_file(&file, depth + 1);
                        }
                    }
                    // Continue the enclosing block after the include.
                    if let Some(patterns) = enclosing {
                        self.blocks.push(Block {
                            patterns,
                            options: vec![],
                        });
                    }
                }
                _ => {
                    if let Some(b) = self.blocks.last_mut() {
                        b.options.push((key, value));
                    }
                }
            }
        }
    }

    /// Concrete host aliases (no wildcards), in file order.
    pub fn hosts(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for b in &self.blocks {
            for p in &b.patterns {
                if !p.contains(['*', '?', '!']) && !out.contains(p) {
                    out.push(p.clone());
                }
            }
        }
        out
    }

    /// First value wins, like OpenSSH (IdentityFile accumulates).
    pub fn resolve(&self, host: &str) -> Resolved {
        let mut r = Resolved::default();
        // "none" is a real first value: it wins and blocks later ProxyJump /
        // ProxyCommand lines (e.g. a bastion opting out of a `Host *` jump).
        let (mut jump_set, mut command_set) = (false, false);
        for b in &self.blocks {
            if !block_matches(&b.patterns, host) {
                continue;
            }
            for (k, v) in &b.options {
                match k.as_str() {
                    "hostname" if r.hostname.is_none() => r.hostname = Some(v.replace("%h", host)),
                    "user" if r.user.is_none() => r.user = Some(v.clone()),
                    "port" if r.port.is_none() => r.port = v.parse().ok(),
                    "identityfile" => r.identity_files.push(expand_tilde(v)),
                    "proxyjump" if !jump_set => {
                        jump_set = true;
                        if !v.eq_ignore_ascii_case("none") {
                            r.proxy_jump = Some(v.clone());
                        }
                    }
                    "proxycommand" if !command_set => {
                        command_set = true;
                        if !v.eq_ignore_ascii_case("none") {
                            r.proxy_command = Some(v.clone());
                        }
                    }
                    "forwardagent" if r.forward_agent.is_none() => {
                        r.forward_agent = Some(v.eq_ignore_ascii_case("yes"))
                    }
                    "identitiesonly" if r.identities_only.is_none() => {
                        r.identities_only = Some(v.eq_ignore_ascii_case("yes"))
                    }
                    "forwardx11" if r.forward_x11.is_none() => r.forward_x11 = Some(v.eq_ignore_ascii_case("yes")),
                    "localforward" | "remoteforward" | "dynamicforward" => {
                        use crate::forward::{Forward, ForwardKind};
                        let kind = match k.as_str() {
                            "localforward" => ForwardKind::Local,
                            "remoteforward" => ForwardKind::Remote,
                            _ => ForwardKind::Dynamic,
                        };
                        // "8080 db:5432" in ssh_config is "8080:db:5432" on the command line.
                        let spec = v.split_whitespace().collect::<Vec<_>>().join(":");
                        r.forwards.push(Forward { kind, spec });
                    }
                    _ => {}
                }
            }
        }
        r
    }
}

fn expand_include(p: &Path) -> Vec<PathBuf> {
    let s = p.to_string_lossy();
    if !s.contains(['*', '?']) {
        return vec![p.to_path_buf()];
    }
    let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else {
        return vec![];
    };
    let pat = name.to_string_lossy().to_string();
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| glob_match(&pat, &e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFG: &str = "
User globaluser

Host web prod-*
    HostName %h.example.com
    Port 2222
    IdentityFile ~/.ssh/work

Host prod-db
    User dba
    ProxyJump bastion
    LocalForward 5433 localhost:5432
    DynamicForward 1080
    ForwardAgent yes

Host bastion
    HostName 10.0.0.1
    User jump

Host *
    User fallback
    IdentityFile ~/.ssh/id_ed25519
";

    #[test]
    fn lists_concrete_hosts() {
        assert_eq!(SshConfig::parse(CFG).hosts(), vec!["web", "prod-db", "bastion"]);
    }

    #[test]
    fn first_value_wins_and_identity_accumulates() {
        let r = SshConfig::parse(CFG).resolve("prod-db");
        assert_eq!(r.hostname.as_deref(), Some("prod-db.example.com"));
        assert_eq!(r.port, Some(2222));
        assert_eq!(r.user.as_deref(), Some("globaluser"));
        assert_eq!(r.proxy_jump.as_deref(), Some("bastion"));
        assert_eq!(r.identity_files.len(), 2);
        assert_eq!(r.forward_agent, Some(true));
        assert_eq!(r.forwards.len(), 2);
        assert_eq!(r.forwards[0].spec, "5433:localhost:5432");
        assert!(r.forwards[0].parse().is_ok() && r.forwards[1].parse().is_ok());
    }

    #[test]
    fn none_is_a_value_that_wins() {
        let cfg = SshConfig::parse(
            "Host bastion\n    ProxyJump none\n    ProxyCommand NONE\n\nHost *\n    ProxyJump bastion\n    ProxyCommand nc %h %p\n",
        );
        let b = cfg.resolve("bastion");
        assert_eq!(b.proxy_jump, None);
        assert_eq!(b.proxy_command, None);
        let other = cfg.resolve("web");
        assert_eq!(other.proxy_jump.as_deref(), Some("bastion"));
        assert_eq!(other.proxy_command.as_deref(), Some("nc %h %p"));
    }

    #[test]
    fn options_after_include_stay_in_their_block() {
        let base = std::env::temp_dir().join(format!("cefiro-terminal-ssh-include-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("extra"), "Host other\n    HostName 10.0.0.9\n").unwrap();
        let main = base.join("config");
        std::fs::write(
            &main,
            "Host mine\n    Include extra\n    User me\n    IdentitiesOnly yes\n",
        )
        .unwrap();

        let mut cfg = SshConfig::default();
        cfg.load_file(&main, 0);
        let mine = cfg.resolve("mine");
        assert_eq!(mine.user.as_deref(), Some("me"));
        assert_eq!(mine.identities_only, Some(true));
        assert_eq!(cfg.resolve("other").user, None);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn globs() {
        assert!(glob_match("prod-*", "prod-db"));
        assert!(!glob_match("prod-*", "web"));
        assert!(glob_match("h?st", "host"));
        assert!(!block_matches(&["*".into(), "!web".into()], "web"));
    }

    #[test]
    fn tracks_include_watch_paths() {
        let base = std::env::temp_dir().join(format!("cefiro-terminal-ssh-watch-{}", std::process::id()));
        let conf_d = base.join("config.d");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&conf_d).unwrap();
        let inc = conf_d.join("work");
        std::fs::write(&inc, "Host office\n    HostName 10.0.0.2\n").unwrap();
        let main = base.join("config");
        std::fs::write(&main, "Include config.d/*\n").unwrap();

        let mut cfg = SshConfig::default();
        cfg.load_file(&main, 0);
        assert_eq!(cfg.hosts(), vec!["office"]);
        assert!(cfg.watch_paths().contains(&main));
        assert!(cfg.watch_paths().contains(&conf_d));
        assert!(cfg.watch_paths().contains(&inc));

        let _ = std::fs::remove_dir_all(&base);
    }
}
