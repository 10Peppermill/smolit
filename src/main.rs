mod win;

use std::cmp::Reverse;
use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;

const HELP: &str = "\
smolit - compact Windows paths using environment variables

USAGE:
    smolit [OPTIONS] [PATH]...
    <command> | smolit [OPTIONS]      one path per line

With no PATH and nothing piped in, compacts the current directory.

OPTIONS:
    -c, --cmd         write %VAR% (default: detected from the calling shell)
    -p, --powershell  write $env:VAR
    -s, --system      only use machine-wide variables
    -a, --all         also use variables that exist only in this session
    -r, --raw         never quote or escape the result
    -l, --list        list the variables that would be used
    -h, --help        show this help
    -V, --version     show the version

In an elevated shell, machine-wide variables are preferred over per-user ones.";

/// Set by Windows itself, so not necessarily found in the registry's
/// Environment keys. When two variables hold the same path the earlier wins.
const MACHINE: &[&str] = &[
    "SystemRoot",
    "windir",
    "ProgramFiles",
    "ProgramW6432",
    "ProgramFiles(x86)",
    "CommonProgramFiles",
    "CommonProgramW6432",
    "CommonProgramFiles(x86)",
    "ProgramData",
    "ALLUSERSPROFILE",
    "PUBLIC",
    "ComSpec",
    "DriverData",
];
const USER: &[&str] = &["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shell {
    Cmd,
    PowerShell,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Scope {
    Machine,
    User,
    Session,
}

#[derive(Debug)]
struct Var {
    name: String,
    value: String,
    scope: Scope,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

fn position(list: &[&str], name: &str) -> Option<usize> {
    list.iter().position(|n| n.eq_ignore_ascii_case(name))
}

/// Backslashes only, long names, no trailing separator.
fn clean(path: &str) -> String {
    win::long_path(path.replace('/', "\\").trim_end_matches('\\'))
}

/// A directory below a drive root or UNC share. Bare drives are no use to us.
fn is_useful(value: &str) -> bool {
    let parts: Vec<&str> = value.split('\\').collect();
    let drive = parts[0].len() == 2 && parts[0].as_bytes()[1] == b':' && parts[0].as_bytes()[0].is_ascii_alphabetic();
    let unc = value.starts_with(r"\\") && parts.len() >= 4;
    !value.contains(';') && ((drive && parts.len() >= 2) || unc)
}

fn scope_of(name: &str, value: &str) -> Scope {
    if position(MACHINE, name).is_some() || win::machine_var(name).is_some_and(|v| same(&v, value)) {
        Scope::Machine
    } else if position(USER, name).is_some() || win::user_vars(name).any(|v| same(&v, value)) {
        Scope::User
    } else {
        Scope::Session
    }
}

fn load_vars() -> Vec<Var> {
    std::env::vars_os()
        .filter_map(|(n, v)| Some((n.into_string().ok()?, v.into_string().ok()?)))
        // Names that could not be written back in both shells' syntax.
        .filter(|(n, _)| !n.contains(['=', '%', ':', '{', '}', '`']))
        .filter_map(|(name, raw)| {
            let value = clean(&raw);
            is_useful(&value).then(|| Var {
                scope: scope_of(&name, &raw),
                name,
                value,
            })
        })
        .collect()
}

/// What is left of `path` below `prefix`, matching whole components only.
fn strip<'a>(path: &'a str, prefix: &str) -> Option<Vec<&'a str>> {
    let mut parts = path.split('\\');
    prefix
        .split('\\')
        .all(|p| parts.next().is_some_and(|q| same(p, q)))
        .then(|| parts.collect())
}

/// Pick the variable covering the most of `path`. When elevated, machine-wide
/// variables come first and per-user ones are only a fallback.
fn best<'a>(path: &str, vars: &'a [Var], elevated: bool) -> Option<(&'a Var, String)> {
    vars.iter()
        .filter_map(|v| Some((v, strip(path, &v.value)?)))
        .min_by_key(|(v, rest)| {
            let known = position(MACHINE, &v.name)
                .or(position(USER, &v.name))
                .unwrap_or(usize::MAX);
            (
                elevated && v.scope != Scope::Machine,
                rest.len(),
                known,
                v.name.len(),
                v.name.clone(),
            )
        })
        .map(|(v, rest)| (v, rest.iter().map(|p| format!("\\{p}")).collect()))
}

fn reference(name: &str, shell: Shell) -> String {
    match shell {
        Shell::Cmd => format!("%{name}%"),
        Shell::PowerShell if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => format!("$env:{name}"),
        Shell::PowerShell => format!("${{env:{name}}}"),
    }
}

fn is_plain(s: &str) -> bool {
    s.chars().all(|c| c.is_alphanumeric() || r"\:._-+~".contains(c))
}

fn render(path: &str, vars: &[Var], elevated: bool, shell: Shell, raw: bool) -> String {
    let (var, rest) = match best(path, vars, elevated) {
        Some((v, rest)) => (Some(v), rest),
        None => (None, path.to_string()),
    };
    let head = var.map(|v| reference(&v.name, shell)).unwrap_or_default();
    if raw {
        return head + &rest;
    }
    match shell {
        // cmd splits after expansion, so spaces inside the value matter too.
        Shell::Cmd if is_plain(&rest) && var.is_none_or(|v| is_plain(&v.value)) => head + &rest,
        Shell::Cmd => format!("\"{head}{rest}\""),
        Shell::PowerShell if is_plain(&rest) && !head.starts_with("${") => head + &rest,
        Shell::PowerShell => {
            let mut out = format!("\"{head}");
            for c in rest.chars() {
                // PowerShell treats typographic double quotes as real ones.
                if "$`\u{201c}\u{201d}\u{201e}".contains(c) {
                    out.push('`');
                }
                out.push(c);
            }
            out + "\""
        }
    }
}

/// Expand a leading `$env:VAR` or `${env:VAR}`, for when it arrives unexpanded.
fn expand_powershell(s: &str) -> Option<String> {
    let lower = s.to_ascii_lowercase();
    let (name, rest) = if lower.starts_with("${env:") {
        s[6..].split_once('}')?
    } else if lower.starts_with("$env:") {
        let s = &s[5..];
        s.split_at(s.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(s.len()))
    } else {
        return None;
    };
    Some(std::env::var(name).ok()? + rest)
}

/// Turn user input into a clean absolute path.
fn resolve(input: &str) -> io::Result<String> {
    // A stray closing quote is what `"C:\dir\"` turns into on a command line.
    let s = input.trim().trim_matches('"');
    if s.contains('"') {
        let msg = "stray quote; a quoted path must not end in a backslash when more arguments follow";
        return Err(io::Error::new(io::ErrorKind::InvalidInput, msg));
    }
    let s = expand_powershell(s).unwrap_or_else(|| win::expand(s));
    let s = match s.strip_prefix(r"\\?\") {
        Some(p) if p.get(..4).is_some_and(|u| u.eq_ignore_ascii_case(r"UNC\")) => format!(r"\\{}", &p[4..]),
        Some(p) if p.as_bytes().get(1) == Some(&b':') => p.to_string(),
        _ => s,
    };
    let full = std::path::absolute(&s)?.to_string_lossy().into_owned();
    let out = clean(&full);
    // Keep the root's separator: `C:` alone means something else.
    Ok(if out.ends_with(':') { out + "\\" } else { out })
}

fn detect_shell() -> Shell {
    win::ancestors()
        .iter()
        .find_map(|exe| match exe.as_str() {
            "cmd.exe" => Some(Shell::Cmd),
            "powershell.exe" | "pwsh.exe" | "powershell_ise.exe" => Some(Shell::PowerShell),
            _ => None,
        })
        .unwrap_or(Shell::Cmd)
}

fn run() -> Result<bool, String> {
    let (mut shell, mut system, mut all, mut raw, mut list, mut only_paths) = (None, false, false, false, false, false);
    let mut inputs = Vec::new();
    for arg in std::env::args_os().skip(1) {
        let arg = arg.to_string_lossy().into_owned();
        if only_paths || !arg.starts_with('-') {
            inputs.push(arg);
            continue;
        }
        match arg.as_str() {
            "-c" | "--cmd" => shell = Some(Shell::Cmd),
            "-p" | "--powershell" => shell = Some(Shell::PowerShell),
            "-s" | "--system" => system = true,
            "-a" | "--all" => all = true,
            "-r" | "--raw" => raw = true,
            "-l" | "--list" => list = true,
            "--" => only_paths = true,
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(true);
            }
            "-V" | "--version" => {
                println!("smolit {}", env!("CARGO_PKG_VERSION"));
                return Ok(true);
            }
            _ => return Err(format!("unknown option '{arg}' (see --help)")),
        }
    }

    let shell = shell.unwrap_or_else(detect_shell);
    let elevated = win::is_elevated();
    let mut vars = load_vars();
    vars.retain(|v| match v.scope {
        Scope::Machine => true,
        Scope::User => !system,
        Scope::Session => all && !system,
    });

    let mut out = io::stdout().lock();
    let io_err = |e: io::Error| e.to_string();
    if list {
        vars.sort_by_key(|v| (Reverse(v.scope == Scope::Machine), v.name.to_lowercase()));
        for v in &vars {
            let scope = format!("{:?}", v.scope).to_lowercase();
            writeln!(out, "{scope:<8} {:<32} {}", reference(&v.name, shell), v.value).map_err(io_err)?;
        }
        return Ok(true);
    }

    if inputs.is_empty() {
        if io::stdin().is_terminal() {
            inputs.push(".".into());
        } else {
            let mut bytes = Vec::new();
            io::stdin().read_to_end(&mut bytes).map_err(io_err)?;
            inputs.extend(
                win::decode(&bytes)
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(String::from),
            );
        }
    }

    let mut ok = true;
    for input in &inputs {
        match resolve(input) {
            Ok(path) => writeln!(out, "{}", render(&path, &vars, elevated, shell, raw)).map_err(io_err)?,
            Err(e) => {
                eprintln!("smolit: '{input}': {e}");
                ok = false;
            }
        }
    }
    Ok(ok)
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("smolit: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> Vec<Var> {
        [
            ("windir", r"C:\WINDOWS", Scope::Machine),
            ("SystemRoot", r"C:\WINDOWS", Scope::Machine),
            ("ProgramFiles", r"C:\Program Files", Scope::Machine),
            ("ProgramFiles(x86)", r"C:\Program Files (x86)", Scope::Machine),
            ("ProgramData", r"C:\ProgramData", Scope::Machine),
            ("USERPROFILE", r"C:\Users\me", Scope::User),
            ("LOCALAPPDATA", r"C:\Users\me\AppData\Local", Scope::User),
            ("MYTOOL", r"C:\ProgramData\Tool", Scope::User),
        ]
        .map(|(n, v, scope)| Var {
            name: n.into(),
            value: v.into(),
            scope,
        })
        .into()
    }

    fn cmd(p: &str) -> String {
        render(p, &vars(), false, Shell::Cmd, false)
    }

    fn ps(p: &str) -> String {
        render(p, &vars(), false, Shell::PowerShell, false)
    }

    #[test]
    fn longest_prefix_wins() {
        assert_eq!(cmd(r"C:\Users\me\AppData\Local\x"), r"%LOCALAPPDATA%\x");
        assert_eq!(ps(r"C:\Users\me\AppData\Roaming"), r"$env:USERPROFILE\AppData\Roaming");
        assert_eq!(cmd(r"C:\Users\me"), "%USERPROFILE%");
    }

    #[test]
    fn matches_whole_components_ignoring_case() {
        assert_eq!(cmd(r"C:\Users\megan\x"), r"C:\Users\megan\x");
        assert_eq!(cmd(r"c:\windows\System32"), r"%SystemRoot%\System32");
    }

    #[test]
    fn quotes_when_the_shell_needs_it() {
        assert_eq!(cmd(r"C:\Program Files\Git"), r#""%ProgramFiles%\Git""#);
        assert_eq!(ps(r"C:\Program Files\Git"), r"$env:ProgramFiles\Git");
        assert_eq!(ps(r"C:\Program Files (x86)\Git"), r#""${env:ProgramFiles(x86)}\Git""#);
        assert_eq!(ps(r"C:\Users\me\a $b"), r#""$env:USERPROFILE\a `$b""#);
        assert_eq!(
            render(r"C:\Program Files\a b", &vars(), false, Shell::Cmd, true),
            r"%ProgramFiles%\a b"
        );
    }

    #[test]
    fn elevated_prefers_machine_variables() {
        let p = r"C:\ProgramData\Tool\x";
        assert_eq!(cmd(p), r"%MYTOOL%\x");
        assert_eq!(render(p, &vars(), true, Shell::Cmd, false), r"%ProgramData%\Tool\x");
        assert_eq!(
            render(r"C:\Users\me\x", &vars(), true, Shell::Cmd, false),
            r"%USERPROFILE%\x"
        );
    }

    #[test]
    fn resolves_messy_input() {
        assert_eq!(resolve("\"C:/a//b/../c/\"").unwrap(), r"C:\a\c");
        assert_eq!(resolve(r"\\?\C:\a").unwrap(), r"C:\a");
        assert_eq!(resolve(r"\\?\UNC\srv\share\a").unwrap(), r"\\srv\share\a");
        assert_eq!(resolve(r"C:\").unwrap(), r"C:\");
        assert!(resolve("C:\\a b\" C:\\c").is_err());
    }

    #[test]
    fn ignores_values_that_are_not_directories_below_a_root() {
        assert!(!is_useful("C:"));
        assert!(!is_useful(r"C:\a;C:\b"));
        assert!(!is_useful(r"\Users\me"));
        assert!(!is_useful(""));
        assert!(is_useful(r"\\srv\share"));
    }
}
