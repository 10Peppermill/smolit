# smolit

[![CI](https://github.com/10Peppermill/smolit/actions/workflows/ci.yml/badge.svg)](https://github.com/10Peppermill/smolit/actions/workflows/ci.yml)

Makes Windows paths smol by swapping in environment variables. It detects whether you called it from PowerShell or cmd
and writes the right syntax, quoted when needed, so you can paste the result straight back in.

```console
PS> smolit C:\Users\me\AppData\Local\Temp\foo.txt
$env:TEMP\foo.txt

C:\> smolit C:\Users\me\AppData\Local\Temp\foo.txt
%TEMP%\foo.txt
```

| Path | PowerShell | cmd |
|---|---|---|
| `C:\Program Files\Git\bin` | `$env:ProgramFiles\Git\bin` | `"%ProgramFiles%\Git\bin"` |
| `C:\Program Files (x86)\Foo Bar\x.exe` | `"${env:ProgramFiles(x86)}\Foo Bar\x.exe"` | `"%ProgramFiles(x86)%\Foo Bar\x.exe"` |

## Install

Download the installer, or the standalone exe, from the
[latest release](https://github.com/10Peppermill/smolit/releases/latest). The installer adds `smolit` to your PATH and
doesn't need admin rights. The files aren't code signed, so SmartScreen may warn you the first time.

To check that a download was built by this repository's workflow:

```console
gh attestation verify smolit-0.1.0-x64-setup.exe --repo 10Peppermill/smolit
```

## Use

```console
smolit [OPTIONS] [PATH]...
<command> | smolit [OPTIONS]
```

With no path and nothing piped in, it compacts the current directory. Piped input is one path per line, for example
`(gci).FullName | smolit`.

| Option | |
|---|---|
| `-c`, `--cmd` | write `%VAR%` |
| `-p`, `--powershell` | write `$env:VAR` |
| `-s`, `--system` | only use machine-wide variables |
| `-a`, `--all` | also use variables that exist only in this session |
| `-r`, `--raw` | never quote or escape the result |
| `-l`, `--list` | list the variables that would be used |

### Which variable gets used

- The one that covers the most of the path. Your own variables count too, if they are saved and hold a folder path.
- In an elevated shell, machine-wide variables are preferred and per-user ones are the fallback.
- Variables set only in the current session are skipped, because the result would break in a new window.

## Build

```console
cargo build --release
```

There are no dependencies beyond the Rust standard library. The installer is built with
[Inno Setup](https://jrsoftware.org/isinfo.php); see [`installer/smolit.iss`](installer/smolit.iss).

## Release

1. Set the new `version` in `Cargo.toml`, run `cargo build` to update `Cargo.lock`, and merge to `main`.
2. Tag it: `git tag v0.2.0`, then `git push origin v0.2.0`.

CI tests that commit, checks the tag matches `Cargo.toml`, and publishes a release with the exe, installer and
checksums. If the repository variable `WINGET_ENABLED` is `true`, it also opens the winget update pull request, using a
classic token with the `public_repo` scope from the `WINGET_TOKEN` secret. The package must already be in
[winget-pkgs](https://github.com/microsoft/winget-pkgs) for that step to work.

## License

[MIT](LICENSE)
