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

fn editor(source: &Path) -> Result<Command> {
    // Look only beside the running CLI. Never install an arbitrary VSIX from cwd.
    let vsix = source.with_file_name("qwain-vscode-0.11.0.vsix");
    if !fs::symlink_metadata(&vsix).is_ok_and(|m| m.is_file()) {
        return Err("Run install --vscode from the extracted Qwain editor kit.".into());
    }
    let launcher = if cfg!(windows) { "code.cmd" } else { "code" };
    let code = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(launcher))
        .find(|p| p.is_file())
        .ok_or("Add the VS Code command 'code' to PATH or use Extensions: Install from VSIX.")?;
    let mut command = Command::new(code);
    // Only the fixed filename crosses the Windows batch-file boundary.
    // The directory may contain spaces or shell metacharacters.
    command
        .current_dir(vsix.parent().ok_or("Missing kit directory")?)
        .arg("--install-extension")
        .arg(vsix.file_name().ok_or("Missing VSIX filename")?);
    Ok(command)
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
    if let Some(mut cmd) = code {
        if !cmd.status()?.success() {
            return Err("CLI installed. VS Code failed to install the extension. Try Extensions: Install from VSIX.".into());
        }
        println!("Open a .qw file in a trusted folder and click Use installed Qwain.");
    }
    Ok(true)
}
