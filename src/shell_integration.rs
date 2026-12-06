//! Automatic shell integration for local `zsh`, `bash` and `fish` shells.
//!
//! Injects lightweight OSC 7 (working directory) and OSC 133 (semantic prompt /
//! command boundaries) hooks without modifying the user's shell rc files.
//! Scripts are materialized atomically under `~/Library/Application Support/Rusty/shell-integration/`.

use std::path::{Path, PathBuf};

use portable_pty::CommandBuilder;

const ZSH_ENV: &str = r#"# Rusty automatic zsh integration bootstrap (forwards user .zshenv, keeps ZDOTDIR until .zshrc).
if [[ -n "${RUSTY_ORIG_ZDOTDIR+x}" ]]; then
    builtin export ZDOTDIR="$RUSTY_ORIG_ZDOTDIR"
    builtin unset RUSTY_ORIG_ZDOTDIR
else
    builtin unset ZDOTDIR
fi

{
    builtin typeset _rusty_user_zshenv="${ZDOTDIR:-$HOME}/.zshenv"
    if [[ -f "$_rusty_user_zshenv" && -r "$_rusty_user_zshenv" ]]; then
        builtin source -- "$_rusty_user_zshenv"
    fi
} always {
    builtin unset _rusty_user_zshenv
    if [[ -o interactive && -o rcs && -n "${RUSTY_SHELL_INTEGRATION_DIR:-}" ]]; then
        if [[ -n "${ZDOTDIR+x}" ]]; then
            builtin typeset -g _rusty_zdotdir_set=1
            builtin typeset -g _rusty_zdotdir_val="$ZDOTDIR"
        else
            builtin typeset -g _rusty_zdotdir_set=0
            builtin typeset -g _rusty_zdotdir_val=""
        fi
        builtin export ZDOTDIR="${RUSTY_SHELL_INTEGRATION_DIR}/zsh"
    else
        builtin unset RUSTY_SHELL_INTEGRATION_DIR
    fi
}
"#;

const ZSH_PROFILE: &str = r#"# Rusty automatic zsh integration bootstrap (forwards login .zprofile before .zshrc).
if (( ${_rusty_zdotdir_set:-0} )); then
    builtin export ZDOTDIR="${_rusty_zdotdir_val:-}"
else
    builtin unset ZDOTDIR
fi

{
    builtin typeset _rusty_user_zprofile="${ZDOTDIR:-$HOME}/.zprofile"
    if [[ -f "$_rusty_user_zprofile" && -r "$_rusty_user_zprofile" ]]; then
        builtin source -- "$_rusty_user_zprofile"
    fi
} always {
    builtin unset _rusty_user_zprofile
    if [[ -o interactive && -o rcs && -n "${RUSTY_SHELL_INTEGRATION_DIR:-}" ]]; then
        if [[ -n "${ZDOTDIR+x}" ]]; then
            _rusty_zdotdir_set=1
            _rusty_zdotdir_val="$ZDOTDIR"
        else
            _rusty_zdotdir_set=0
            _rusty_zdotdir_val=""
        fi
        builtin export ZDOTDIR="${RUSTY_SHELL_INTEGRATION_DIR}/zsh"
    else
        builtin unset _rusty_zdotdir_set _rusty_zdotdir_val RUSTY_SHELL_INTEGRATION_DIR
    fi
}
"#;

const ZSH_RC: &str = r#"# Rusty automatic zsh integration bootstrap (restores ZDOTDIR, sources user .zshrc, then hooks).
if (( ${_rusty_zdotdir_set:-0} )); then
    builtin export ZDOTDIR="${_rusty_zdotdir_val:-}"
else
    builtin unset ZDOTDIR
fi
builtin typeset _rusty_si_dir="${RUSTY_SHELL_INTEGRATION_DIR:-}"
builtin unset _rusty_zdotdir_set _rusty_zdotdir_val RUSTY_SHELL_INTEGRATION_DIR

{
    builtin typeset _rusty_user_zshrc="${ZDOTDIR:-$HOME}/.zshrc"
    if [[ -f "$_rusty_user_zshrc" && -r "$_rusty_user_zshrc" ]]; then
        builtin source -- "$_rusty_user_zshrc"
    fi
} always {
    builtin unset _rusty_user_zshrc
    if [[ -n "${_rusty_si_dir:-}" ]]; then
        builtin typeset _rusty_si="${_rusty_si_dir}/zsh/rusty.zsh"
        if [[ -f "$_rusty_si" && -r "$_rusty_si" ]]; then
            builtin source -- "$_rusty_si"
        fi
        builtin unset _rusty_si
    fi
    builtin unset _rusty_si_dir
}
"#;

const ZSH_INTEGRATION: &str = r#"# Rusty OSC 7 + OSC 133 integration for interactive zsh.
(( ! $+_rusty_si_loaded )) || return 0
typeset -gi _rusty_si_loaded=1
typeset -gi _rusty_si_cmd_active=0

_rusty_osc7() {
    builtin emulate -L zsh
    builtin local host="${HOST//[[:cntrl:]]/}"
    builtin local dir="${PWD//[[:cntrl:]]/}"
    dir="${dir//\%/%25}"
    dir="${dir// /%20}"
    dir="${dir//\#/%23}"
    dir="${dir//\?/%3F}"
    builtin printf '\e]7;file://%s%s\a' "$host" "$dir"
}

_rusty_precmd() {
    builtin local st=$?
    builtin emulate -L zsh
    # Run after any hooks added later (e.g. lazy themes), so the prompt marks
    # wrap the final PS1.
    if [[ "${precmd_functions[-1]:-}" != _rusty_precmd ]]; then
        precmd_functions=(${precmd_functions:#_rusty_precmd} _rusty_precmd)
    fi
    if (( _rusty_si_cmd_active )); then
        builtin printf '\e]133;D;%d\a' "$st"
        _rusty_si_cmd_active=0
    fi
    _rusty_osc7

    if [[ -o prompt_percent ]]; then
        if [[ -n "${_rusty_saved_ps1+x}" && "$PS1" == "$_rusty_marked_ps1" ]]; then
            PS1="$_rusty_saved_ps1"
        fi
        _rusty_saved_ps1="$PS1"
        builtin local body="$PS1"
        # Avoid a trailing single '%' merging with '%{' in the B-marker.
        [[ "$body" == *[^%]% || "$body" == % ]] && body="${body}%"
        PS1=$'%{\e]133;A\a%}'"${body}"$'%{\e]133;B\a%}'
        _rusty_marked_ps1="$PS1"
    else
        builtin printf '\e]133;A\a'
    fi
}

_rusty_preexec() {
    builtin emulate -L zsh
    if [[ -n "${_rusty_saved_ps1+x}" && "$PS1" == "$_rusty_marked_ps1" ]]; then
        PS1="$_rusty_saved_ps1"
    fi
    # Percent-encoded (cmdline_url) so ';' and '%' survive the OSC parameters.
    builtin local cmd="${1:0:200}"
    cmd="${cmd//\%/%25}"
    cmd="${cmd//;/%3B}"
    cmd="${cmd//[[:cntrl:]]/%20}"
    if [[ -n "$cmd" ]]; then
        builtin printf '\e]133;C;cmdline_url=%s\a' "$cmd"
    else
        builtin printf '\e]133;C\a'
    fi
    _rusty_si_cmd_active=1
}

builtin autoload -Uz add-zsh-hook
add-zsh-hook precmd _rusty_precmd
add-zsh-hook preexec _rusty_preexec
add-zsh-hook chpwd _rusty_osc7
"#;

const BASH_INTEGRATION: &str = r#"# Rusty OSC 7 + OSC 133 integration for interactive bash (3.2+ and 5.x).
if [[ -n "${RUSTY_BASH_LOGIN:-}" ]]; then
    unset RUSTY_BASH_LOGIN
    [[ -r /etc/profile ]] && source /etc/profile
    if [[ -r "$HOME/.bash_profile" ]]; then
        source "$HOME/.bash_profile"
    elif [[ -r "$HOME/.bash_login" ]]; then
        source "$HOME/.bash_login"
    elif [[ -r "$HOME/.profile" ]]; then
        source "$HOME/.profile"
    fi
else
    [[ -r "$HOME/.bashrc" ]] && source "$HOME/.bashrc"
fi

[[ $- == *i* ]] || return 0
[[ -z "${_RUSTY_SI_LOADED:-}" ]] || return 0
_RUSTY_SI_LOADED=1
_rusty_si_cmd_active=0
_rusty_si_at_prompt=0

_rusty_osc7() {
    local host="${HOSTNAME:-localhost}"
    local dir="$PWD"
    host="${host//[[:cntrl:]]/}"
    dir="${dir//[[:cntrl:]]/}"
    dir="${dir//%/%25}"
    dir="${dir// /%20}"
    dir="${dir//#/%23}"
    dir="${dir//\?/%3F}"
    printf '\e]7;file://%s%s\a' "$host" "$dir"
}

# First entry of PROMPT_COMMAND. Keeps $? for the entries and the PS1 after it.
_rusty_precmd() {
    local st=$?
    _rusty_si_at_prompt=0
    if [[ "$_rusty_si_cmd_active" == "1" ]]; then
        printf '\e]133;D;%d\a' "$st"
        _rusty_si_cmd_active=0
    fi
    _rusty_osc7
    if [[ "$PS1" != *'133;A'* ]]; then
        PS1='\[\e]133;A\a\]'"$PS1"'\[\e]133;B\a\]'
    fi
    return $st
}

# Last entry of PROMPT_COMMAND: from here on the DEBUG trap sees what the
# user runs, not the other PROMPT_COMMAND entries.
_rusty_prompt_ready() {
    local st=$?
    _rusty_si_at_prompt=1
    return $st
}

_rusty_ret() {
    return "$1"
}

_rusty_debug_trap() {
    [[ "$_rusty_si_at_prompt" == "1" ]] || return 0
    [[ "$BASH_COMMAND" == "_rusty_precmd"* ]] && return 0
    _rusty_si_at_prompt=0
    # Percent-encoded (cmdline_url) so ';' and '%' survive the OSC parameters.
    local cmd="${BASH_COMMAND:0:200}"
    cmd="${cmd//%/%25}"
    cmd="${cmd//;/%3B}"
    cmd="${cmd//[[:cntrl:]]/%20}"
    if [[ -n "$cmd" ]]; then
        printf '\e]133;C;cmdline_url=%s\a' "$cmd"
    else
        printf '\e]133;C\a'
    fi
    _rusty_si_cmd_active=1
}

# Keep a DEBUG trap the user already had (bash-preexec, for example) and run
# it after ours, preserving $? for the chained handler.
_rusty_prev_debug_trap="$(trap -p DEBUG)"
if [[ -n "$_rusty_prev_debug_trap" ]]; then
    # `trap -p` prints: trap -- 'command' DEBUG
    _rusty_prev_debug_trap="${_rusty_prev_debug_trap#trap -- }"
    _rusty_prev_debug_trap="${_rusty_prev_debug_trap% DEBUG}"
    eval "_rusty_prev_debug_trap=$_rusty_prev_debug_trap"
fi
if [[ -n "$_rusty_prev_debug_trap" ]]; then
    trap '_rusty_rc=$?; _rusty_debug_trap; _rusty_ret "$_rusty_rc"; eval -- "$_rusty_prev_debug_trap"' DEBUG
else
    trap '_rusty_debug_trap' DEBUG
fi

if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
    PROMPT_COMMAND=(_rusty_precmd "${PROMPT_COMMAND[@]}" _rusty_prompt_ready)
elif [[ -n "${PROMPT_COMMAND:-}" ]]; then
    PROMPT_COMMAND="_rusty_precmd
${PROMPT_COMMAND}
_rusty_prompt_ready"
else
    PROMPT_COMMAND="_rusty_precmd
_rusty_prompt_ready"
fi
"#;

const FISH_INTEGRATION: &str = r#"# Rusty OSC 7 + OSC 133 integration for interactive fish.
status is-interactive; or exit 0
set -q _rusty_si_loaded; and exit 0
set -g _rusty_si_loaded 1

function _rusty_osc7 --on-variable PWD
    set -l host (string replace -ra '[\x00-\x1f\x7f]' '' -- (hostname))
    set -l dir (string replace -ra '[\x00-\x1f\x7f]' '' -- "$PWD")
    set dir (string replace -a '%' '%25' -- "$dir")
    set dir (string replace -a ' ' '%20' -- "$dir")
    set dir (string replace -a '#' '%23' -- "$dir")
    set dir (string replace -a '?' '%3F' -- "$dir")
    printf '\e]7;file://%s%s\a' "$host" "$dir"
end

function _rusty_preexec --on-event fish_preexec
    # Percent-encoded (cmdline_url) so ';' and '%' survive the OSC parameters.
    set -l cmd (string replace -ra '[\x00-\x1f\x7f]' ' ' -- "$argv[1]")
    set cmd (string sub -l 200 -- "$cmd")
    set cmd (string replace -a '%' '%25' -- "$cmd")
    set cmd (string replace -a ';' '%3B' -- "$cmd")
    if test -n "$cmd"
        printf '\e]133;C;cmdline_url=%s\a' "$cmd"
    else
        printf '\e]133;C\a'
    end
end

function _rusty_postexec --on-event fish_postexec
    printf '\e]133;D;%d\a' $status
end

function _rusty_prompt --on-event fish_prompt
    _rusty_osc7
    printf '\e]133;A\a'
end
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    Zsh,
    Bash,
    Fish,
}

/// Detect whether `shell_path` is a shell with automatic Rusty integration.
pub fn detect_shell(shell_path: &str) -> Option<ShellKind> {
    let name = Path::new(shell_path).file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "zsh" => Some(ShellKind::Zsh),
        "bash" => Some(ShellKind::Bash),
        "fish" => Some(ShellKind::Fish),
        _ => None,
    }
}

/// Root directory where integration scripts are materialized.
pub fn base_dir() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join("Library/Application Support/Rusty/shell-integration"))
}

/// Ensure the integration scripts exist on disk and match this version of Rusty.
pub fn ensure_installed(root: &Path) -> std::io::Result<()> {
    let files = [
        (root.join("zsh/.zshenv"), ZSH_ENV),
        (root.join("zsh/.zprofile"), ZSH_PROFILE),
        (root.join("zsh/.zshrc"), ZSH_RC),
        (root.join("zsh/rusty.zsh"), ZSH_INTEGRATION),
        (root.join("bash/rusty.bash"), BASH_INTEGRATION),
        (root.join("fish/vendor_conf.d/rusty.fish"), FISH_INTEGRATION),
    ];
    for (path, content) in files {
        if std::fs::read_to_string(&path).ok().as_deref() != Some(content) {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            crate::profiles::atomic_write_private(&path, content).map_err(std::io::Error::other)?;
        }
    }
    Ok(())
}

/// Configure `cmd` (arguments and environment) for automatic shell integration.
///
/// `login` indicates whether a login shell was requested; for `bash`, login rc
/// sourcing is delegated to `rusty.bash` via `RUSTY_BASH_LOGIN=1` because GNU
/// bash ignores `--init-file` when `-l` is also passed.
///
/// Returns `true` if `cmd` already had its shell invocation flags configured
/// (currently `bash`, so the caller must skip adding `-l`).
pub fn configure_command(
    cmd: &mut CommandBuilder,
    shell_path: &str,
    login: bool,
    custom_args: bool,
    custom_env: &[(String, String)],
) -> bool {
    if custom_args {
        return false;
    }
    let Some(kind) = detect_shell(shell_path) else {
        return false;
    };
    let Some(root) = base_dir() else {
        return false;
    };
    if ensure_installed(&root).is_err() {
        return false;
    }

    match kind {
        ShellKind::Zsh => {
            // Respect explicit ZDOTDIR set by the user in this profile.
            if custom_env.iter().any(|(k, _)| k == "ZDOTDIR") {
                return false;
            }
            if let Ok(orig) = std::env::var("ZDOTDIR") {
                cmd.env("RUSTY_ORIG_ZDOTDIR", orig);
            }
            cmd.env("RUSTY_SHELL_INTEGRATION_DIR", &root);
            cmd.env("ZDOTDIR", root.join("zsh"));
            false
        }
        ShellKind::Bash => {
            let init = root.join("bash/rusty.bash");
            cmd.arg("--init-file");
            cmd.arg(init);
            if login {
                cmd.env("RUSTY_BASH_LOGIN", "1");
            }
            true
        }
        ShellKind::Fish => {
            let fish_dir = root.join("fish");
            let existing = custom_env
                .iter()
                .rev()
                .find(|(k, _)| k == "XDG_DATA_DIRS")
                .map(|(_, v)| v.clone())
                .or_else(|| std::env::var("XDG_DATA_DIRS").ok())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
            cmd.env("XDG_DATA_DIRS", format!("{}:{existing}", fish_dir.display()));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_shells() {
        assert_eq!(detect_shell("/bin/zsh"), Some(ShellKind::Zsh));
        assert_eq!(detect_shell("/opt/homebrew/bin/bash"), Some(ShellKind::Bash));
        assert_eq!(detect_shell("/opt/homebrew/bin/fish"), Some(ShellKind::Fish));
        assert_eq!(detect_shell("/bin/sh"), None);
        assert_eq!(detect_shell("/usr/bin/top"), None);
    }

    #[test]
    fn installs_scripts_idempotently() {
        let dir = std::env::temp_dir().join(format!("rusty-si-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ensure_installed(&dir).unwrap();
        assert!(dir.join("zsh/.zshenv").is_file());
        assert!(dir.join("zsh/.zprofile").is_file());
        assert!(dir.join("zsh/.zshrc").is_file());
        assert!(dir.join("zsh/rusty.zsh").is_file());
        assert!(dir.join("bash/rusty.bash").is_file());
        assert!(dir.join("fish/vendor_conf.d/rusty.fish").is_file());
        // Second call is a no-op and succeeds.
        ensure_installed(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn run_pty_transcript(cmd: CommandBuilder, script: &[(&str, &str)]) -> String {
        use std::io::{Read, Write};
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let pty = portable_pty::native_pty_system()
            .openpty(portable_pty::PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut child = pty.slave.spawn_command(cmd).unwrap();
        drop(pty.slave);
        let mut reader = pty.master.try_clone_reader().unwrap();
        let mut writer = pty.master.take_writer().unwrap();

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let reader_thread = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });

        let mut out = String::new();
        let mut cursor = 0usize;
        let mut wait_for = |needle: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(pos) = out[cursor..].find(needle) {
                    cursor += pos + needle.len();
                    return;
                }
                let rem = deadline.saturating_duration_since(Instant::now());
                assert!(!rem.is_zero(), "timed out waiting for {needle:?} in {out:?}");
                match rx.recv_timeout(rem) {
                    Ok(chunk) => out.push_str(&String::from_utf8_lossy(&chunk)),
                    Err(e) => panic!("PTY closed while waiting for {needle:?} ({e:?}): {out:?}"),
                }
            }
        };

        for (expect, send) in script {
            if !expect.is_empty() {
                wait_for(expect);
            }
            if !send.is_empty() {
                writer.write_all(send.as_bytes()).unwrap();
                writer.flush().unwrap();
            }
        }
        drop(writer);
        let _ = child.wait();
        drop(pty.master);
        let deadline = Instant::now() + Duration::from_secs(2);
        while let Ok(chunk) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            out.push_str(&String::from_utf8_lossy(&chunk));
        }
        let _ = reader_thread.join();
        out
    }

    #[test]
    fn zsh_first_prompt_keeps_osc133_with_theme_precmd() {
        let root = std::env::temp_dir().join(format!("rusty-si-zsh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let si = root.join("si");
        let home = root.join("home");
        let custom_z = root.join("custom_z");
        ensure_installed(&si).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&custom_z).unwrap();

        std::fs::write(
            home.join(".zshenv"),
            format!("export ZDOTDIR=\"{}\"\necho \"<USER_ZSHENV>\"\n", custom_z.display()),
        )
        .unwrap();
        std::fs::write(custom_z.join(".zprofile"), "echo \"<USER_ZPROFILE:$ZDOTDIR>\"\n").unwrap();
        std::fs::write(
            custom_z.join(".zshrc"),
            "echo \"<USER_ZSHRC:$ZDOTDIR:${RUSTY_SHELL_INTEGRATION_DIR-<unset>}>\"\n\
             theme_precmd() { local rc=$?; PS1=\"THEME($rc)> \"; }\n\
             precmd_functions+=(theme_precmd)\n",
        )
        .unwrap();
        std::fs::write(custom_z.join(".zlogin"), "echo \"<USER_ZLOGIN:$ZDOTDIR>\"\n").unwrap();

        let mut cmd = CommandBuilder::new("/bin/zsh");
        cmd.arg("-l");
        cmd.env("HOME", &home);
        cmd.env("TERM", "xterm-256color");
        cmd.env("ZDOTDIR", si.join("zsh"));
        cmd.env("RUSTY_SHELL_INTEGRATION_DIR", &si);

        let out = run_pty_transcript(
            cmd,
            &[
                ("THEME(0)> ", "false\n"),
                ("THEME(1)> ", "echo hi; echo 100%\n"),
                ("THEME(0)> ", "exit\n"),
            ],
        );
        let _ = std::fs::remove_dir_all(&root);

        assert!(out.contains("<USER_ZSHENV>"), "{out:?}");
        assert!(
            out.contains(&format!("<USER_ZPROFILE:{}>", custom_z.display())),
            "{out:?}"
        );
        assert!(
            out.contains(&format!("<USER_ZSHRC:{}:<unset>>", custom_z.display())),
            "{out:?}"
        );
        assert!(
            out.contains(&format!("<USER_ZLOGIN:{}>", custom_z.display())),
            "{out:?}"
        );
        assert!(
            out.contains("\x1b]133;A\x07THEME(0)> \x1b]133;B\x07"),
            "first prompt missing OSC 133 marks: {out:?}"
        );
        assert!(out.contains("\x1b]133;D;1\x07"), "{out:?}");
        assert!(
            out.contains("\x1b]133;C;cmdline_url=echo hi%3B echo 100%25\x07"),
            "{out:?}"
        );
    }

    #[test]
    fn bash_chained_debug_trap_preserves_exit_status() {
        let root = std::env::temp_dir().join(format!("rusty-si-bash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let si = root.join("si");
        let home = root.join("home");
        ensure_installed(&si).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        std::fs::write(
            home.join(".bashrc"),
            "my_prev_trap() { local rc=$?; printf '<PREV cmd=%s rc=%d>\\n' \"$BASH_COMMAND\" \"$rc\"; }\n\
             trap 'my_prev_trap' DEBUG\n\
             my_pc() { local rc=$?; printf '<PC rc=%d>\\n' \"$rc\"; return $rc; }\n\
             PROMPT_COMMAND='my_pc'\n\
             PS1='B$ '\n",
        )
        .unwrap();

        let mut cmd = CommandBuilder::new("/bin/bash");
        cmd.arg("--init-file");
        cmd.arg(si.join("bash/rusty.bash"));
        cmd.env("HOME", &home);
        cmd.env("TERM", "xterm-256color");

        let out = run_pty_transcript(cmd, &[("B$ ", "false\n"), ("B$ ", "echo ok\n"), ("B$ ", "exit\n")]);
        let _ = std::fs::remove_dir_all(&root);

        assert!(out.contains("<PREV cmd=_rusty_precmd rc=1>"), "{out:?}");
        assert!(out.contains("<PREV cmd=echo ok rc=1>"), "{out:?}");
        assert!(out.contains("<PC rc=1>"), "{out:?}");
        assert!(out.contains("\x1b]133;D;1\x07"), "{out:?}");
    }
}
