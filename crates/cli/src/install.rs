//! Per-user installation from a local bundle. Never download or run project files.
use std::env;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn user_bin() -> Result<PathBuf> {
    let (key, suffix) = if cfg!(windows) {
        ("LOCALAPPDATA", r"Qwain\bin")
    } else {
        ("HOME", ".local/bin")
    };
    let base = env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| format!("{key} must be an absolute path."))?;
    if env::join_paths([&base]).is_err() || (cfg!(windows) && base.to_string_lossy().contains(';'))
    {
        return Err(format!("Cannot add {key} to PATH.").into());
    }
    Ok(base.join(suffix))
}

// Compare bounded chunks. A conflicting file may be large or a special file.
fn identical(source: &Path, target: &Path) -> io::Result<bool> {
    let meta = fs::symlink_metadata(target)?;
    if !meta.is_file() || meta.len() != source.metadata()?.len() {
        return Ok(false);
    }
    let (mut original, mut installed) = (File::open(source)?, File::open(target)?);
    let (mut a, mut b) = ([0; 8192], [0; 8192]);
    loop {
        let n = original.read(&mut a)?;
        if n == 0 {
            return Ok(true);
        }
        installed.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            return Ok(false);
        }
    }
}

// Stage a complete file in the same directory. Publishing the link must
// never overwrite a local build, even if another install won the race.
fn copy_cli(source: &Path, target: &Path) -> Result<()> {
    let temporary = target.with_file_name(format!(".qwain-{}.tmp", std::process::id()));
    let mut input = File::open(source)?;
    let mut output = File::create_new(&temporary)?;
    let publish = || -> Result<()> {
        io::copy(&mut input, &mut output)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        output.sync_all()?;
        drop(output);
        match fs::hard_link(&temporary, target) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if identical(source, target)? {
                    return Ok(());
                }
                Err(format!(
                    "Move the existing {} aside before upgrading.",
                    target.display()
                )
                .into())
            }
            Err(e) => Err(format!(
                "Could not install {} ({e}). The destination must support hard links. You can also run the unpacked CLI directly.",
                target.display()
            )
            .into()),
        }
    };
    let result = publish();
    fs::remove_file(temporary)?;
    result
}

#[cfg(windows)]
fn enable_path(bin: &Path) -> Result<()> {
    // Keep file names out of the command text. Only change the per-user value.
    let shell = PathBuf::from(env::var_os("SystemRoot").ok_or("Missing SystemRoot")?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let status = Command::new(shell)
        .env("QWAIN_INSTALL_BIN", bin)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            r#"
$ErrorActionPreference = 'Stop'
$dir = $env:QWAIN_INSTALL_BIN
$key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
try {
    $raw = $key.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    $kind = if ($null -eq $raw) { 'String' } else { $key.GetValueKind('Path').ToString() }
    if ($kind -notin 'String', 'ExpandString') { throw 'Unexpected user Path type.' }
    $expanded = $key.GetValue('Path', '')
    if (($expanded -split ';') -notcontains $dir) {
        $new = if (-not $raw) { $dir } elseif ($raw.EndsWith(';')) { $raw + $dir } else { $raw + ';' + $dir }
        if ($new.Length -ge 32767) { throw 'User Path is too long.' }
        if ($kind -eq 'ExpandString') {
            if ($dir.Contains('%')) { throw 'Cannot put a literal percent in an expandable Path.' }
            $key.SetValue('Path', $new, [Microsoft.Win32.RegistryValueKind]::ExpandString)
            Write-Output 'Sign out and back in if your terminal still uses the old PATH.'
        } else {
            [Environment]::SetEnvironmentVariable('Path', $new, 'User')
        }
    }
} finally { $key.Dispose() }
"#,
        ])
        .status()?;
    if !status.success() {
        return Err(
            "Could not update your user Path. Use --no-path and configure it manually.".into(),
        );
    }
    println!("Open a new terminal to use qwain from your PATH.");
    Ok(())
}

#[cfg(not(windows))]
fn enable_path(bin: &Path) -> Result<()> {
    if !env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|p| p == bin) {
        println!(r#"To use qwain in this shell, run export PATH="$HOME/.local/bin:$PATH""#);
    }
    Ok(())
}

const EDITOR_VERSION: &str = "0.19.0";

fn reported_version(list: &str) -> Option<&str> {
    let mut matches = list.lines().filter_map(|line| {
        let (id, version) = line.trim().split_once('@')?;
        id.eq_ignore_ascii_case("qwain-language.qwain")
            .then_some(version)
    });
    let version = matches.next()?;
    // Only print an unambiguous Qwain release number, never the extension list.
    let mut parts = version.split('.');
    (matches.next().is_none()
        && (0..3).all(|_| {
            parts
                .next()
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        })
        && parts.next().is_none())
    .then_some(version)
}

struct Editor {
    code: PathBuf,
    kit: PathBuf,
    file: String,
}

fn editor(source: &Path) -> Result<Editor> {
    // Look only beside the running CLI. Never install an arbitrary VSIX from cwd.
    let file = format!("qwain-vscode-{EDITOR_VERSION}.vsix");
    let vsix = source.with_file_name(&file);
    if !fs::symlink_metadata(&vsix).is_ok_and(|m| m.is_file()) {
        return Err("Run install --vscode from the extracted Qwain editor kit.".into());
    }
    let launcher = if cfg!(windows) { "code.cmd" } else { "code" };
    let code = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(launcher))
        .find(|p| p.is_file())
        .ok_or("Add the VS Code command 'code' to PATH or use Extensions: Install from VSIX.")?;
    Ok(Editor {
        code,
        kit: vsix.parent().ok_or("Missing kit directory")?.to_owned(),
        file,
    })
}

fn install_editor(editor: Editor) -> Result<()> {
    // Pass only fixed arguments to code.cmd, even when the kit path contains spaces.
    let status = Command::new(&editor.code)
        .current_dir(&editor.kit)
        .args(["--install-extension", &editor.file])
        .status()?;
    if !status.success() {
        return Err("CLI installed. VS Code failed to install the extension. Try Extensions: Install from VSIX.".into());
    }
    let listing = Command::new(editor.code)
        .current_dir(editor.kit)
        .args(["--list-extensions", "--show-versions"])
        .output();
    let version = listing.as_ref().ok().filter(|out| out.status.success())
        .and_then(|out| std::str::from_utf8(&out.stdout).ok())
        .and_then(reported_version)
        .ok_or_else(|| format!("CLI installed. Could not confirm Qwain {EDITOR_VERSION} in VS Code. Check qwain-language.qwain with 'code --list-extensions --show-versions'."))?;
    if version != EDITOR_VERSION {
        return Err(format!("CLI installed. VS Code reports Qwain {version}, expected {EDITOR_VERSION}. To switch versions, install {} from this kit with Extensions: Install from VSIX.", editor.file).into());
    }
    println!("VS Code reports Qwain {version}.");
    println!("Open a .qw file in a trusted folder and click Use installed Qwain.");
    Ok(())
}

pub(super) fn run(args: &[String]) -> Result<bool> {
    let (mut vscode, mut path) = (false, true);
    for arg in args {
        match arg.as_str() {
            "--vscode" if !vscode => vscode = true,
            "--no-path" if path => path = false,
            _ => return Err("Usage: qwain install [--vscode] [--no-path]".into()),
        }
    }
    let source = env::current_exe()?;
    let code = vscode.then(|| editor(&source)).transpose()?;
    let bin = user_bin()?;
    fs::create_dir_all(&bin)?;
    let target = bin.join(if cfg!(windows) { "qwain.exe" } else { "qwain" });
    copy_cli(&source, &target)?;
    println!("Installed {}", target.display());
    if path {
        enable_path(&bin)?;
    }
    if let Some(editor) = code {
        install_editor(editor)?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::reported_version;

    #[test]
    fn report_only_one_unambiguous_qwain_extension() {
        assert_eq!(
            reported_version("other.qwain@0.19.0\nQwain-Language.Qwain@0.18.0\r\n"),
            Some("0.18.0")
        );
        for list in [
            "",
            "qwain-language.qwain-test@0.19.0",
            "qwain-language.qwain@0.19.0\nqwain-language.qwain@0.18.0",
            "qwain-language.qwain@0.19.0\u{1b}[0m",
            "qwain-language.qwain@.17.0",
            "qwain-language.qwain@0.17",
            "qwain-language.qwain@0.19.0.1",
        ] {
            assert_eq!(reported_version(list), None);
        }
    }
}
