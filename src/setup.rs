//! Human-invoked setup only. No assistant request can choose an interpreter or a package.

use crate::bridge::python_command;
use crate::profiles::{interpreter, private_dir};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub const SDK_VERSION: &str = "0.2.0.dev3";
const PLAYWRIGHT: &str = "1.62.0";
const VENV_PYTHON: &str = if cfg!(windows) {
    "Scripts/python.exe"
} else {
    "bin/python"
};
const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);

// -S prevents sitecustomize and .pth execution. Inspect only this environment's
// metadata, including on Python 3.11-3.13 where -S leaves sys.prefix at the base.
const VERIFY: &str = r#"
from importlib.metadata import distributions
from pathlib import Path
import sys, sysconfig
root = Path(sys.argv[1])
lib = Path(sysconfig.get_path("purelib", vars={"base":str(root), "platbase":str(root)}))
if not lib.resolve().is_relative_to(root.resolve()):
    sys.exit(1)
found = {d.name.lower(): d.version for d in distributions(path=[str(lib)]) if d.name}
wanted = {"crimsonbrowser":sys.argv[2], "playwright":sys.argv[3]}
files = ("crimsonbrowser/__main__.py", "crimson/pkgman.py", "crimson/data/release-trust.json", "playwright/async_api/__init__.py")
if sys.version_info < (3,11) or not wanted.items() <= found.items() or not all((lib/f).is_file() for f in files):
    sys.exit(1)
"#;

#[derive(Clone, Copy)]
struct Installation<'a> {
    deadline: Instant,
    cancel: &'a AtomicBool,
}

fn run(cmd: &mut Command, task: Installation<'_>, failure: &str) -> Result<(), String> {
    if task.cancel.load(Ordering::Acquire) {
        return Err("sdk_setup_cancelled".into());
    }
    if Instant::now() >= task.deadline {
        return Err("sdk_setup_timeout".into());
    }
    let mut child = cmd.spawn().map_err(|_| "sdk_interpreter_unavailable")?;
    #[cfg(windows)]
    let _job = crate::bridge::contain(&child).map_err(|_| {
        let _ = child.kill();
        let _ = child.wait();
        "containment_failed"
    })?;
    loop {
        let reason = match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(failure.into())
                };
            }
            Ok(None) if task.cancel.load(Ordering::Acquire) => "sdk_setup_cancelled",
            Ok(None) if Instant::now() < task.deadline => {
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            Ok(None) => "sdk_setup_timeout",
            Err(_) => failure,
        };
        #[cfg(windows)]
        drop(_job);
        #[cfg(unix)]
        // SAFETY: python_command starts this child in a new process group.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
        return Err(reason.into());
    }
}

fn python(path: &Path, root: &Path) -> Command {
    let mut cmd = python_command(path);
    cmd.current_dir(root).args(["-I", "-B"]).env(
        "PIP_CONFIG_FILE",
        if cfg!(windows) { "nul" } else { "/dev/null" },
    );
    cmd
}

fn verify(root: &Path, task: Installation<'_>) -> Result<PathBuf, String> {
    let exe = root.join(VENV_PYTHON);
    let config =
        fs::read_to_string(root.join("pyvenv.cfg")).map_err(|_| "sdk_environment_incomplete")?;
    let mut settings = config
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| {
            key.trim()
                .eq_ignore_ascii_case("include-system-site-packages")
        });
    if !settings
        .next()
        .is_some_and(|(_, v)| v.trim().eq_ignore_ascii_case("false"))
        || settings.next().is_some()
    {
        return Err("sdk_environment_invalid".into());
    }
    if !exe.is_file() {
        return Err("sdk_environment_incomplete".into());
    }
    run(
        python(&exe, root)
            .args(["-S", "-c", VERIFY])
            .arg(root)
            .args([SDK_VERSION, PLAYWRIGHT]),
        task,
        "sdk_environment_invalid",
    )?;
    Ok(exe)
}

fn provision(base: &Path, root: &Path, task: Installation<'_>) -> Result<PathBuf, String> {
    run(
        python(base, root).args([
            "-S",
            "-c",
            "import sys, ensurepip; sys.exit(sys.version_info < (3,11))",
        ]),
        task,
        "python_311_with_venv_required",
    )?;
    run(
        python(base, root)
            .args(["-S", "-m", "venv", "--copies"])
            .arg(root),
        task,
        "sdk_environment_failed",
    )?;
    let exe = root.join(VENV_PYTHON);
    run(
        python(&exe, root).args([
            "-m",
            "pip",
            "--isolated",
            "--disable-pip-version-check",
            "--no-input",
            "--no-cache-dir",
            "--timeout",
            "30",
            "install",
            "--only-binary=:all:",
            "--index-url",
            "https://pypi.org/simple",
            &format!("crimsonbrowser=={SDK_VERSION}"),
            &format!("playwright=={PLAYWRIGHT}"),
        ]),
        task,
        "sdk_wheel_install_failed",
    )?;
    verify(root, task)
}

// The archive pin is reviewed with the manager. A catalog response cannot
// change which interpreter receives a delegated SDK authorization.
const PYTHON_BUILD: &str = "3.12.16+20261215";

fn python_archive() -> Result<(&'static str, &'static str), String> {
    Ok(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => (
            "aarch64-apple-darwin",
            "608715a9847420a9928bdf8d2fb8138b85fdd688880a5f957c25513160597255",
        ),
        ("windows", "aarch64") => (
            "aarch64-pc-windows-msvc",
            "64477f2573a4acc1c61310ea50e5d02320da04c0529a61e1f93bc52325b53fcc",
        ),
        ("linux", "aarch64") => (
            "aarch64-unknown-linux-gnu",
            "377068f63325422b75679c9c1b3f9a73d5630ea545b289cfe4bc6b969dfd1c20",
        ),
        ("macos", "x86_64") => (
            "x86_64-apple-darwin",
            "c6383b7e07bfda82bde259e716b1a66b57e794601bc883c4a60a14d5685fa995",
        ),
        ("windows", "x86_64") => (
            "x86_64-pc-windows-msvc",
            "51ce1061f62891598a63d3adefd55d4e6381ac82f2d2dbc7fe352511789831da",
        ),
        ("linux", "x86_64") => (
            "x86_64-unknown-linux-gnu",
            "482ab7e324d42b0701f9ae88a8a86e9591b84a9a89d69e91d760796474609aad",
        ),
        _ => return Err("unsupported_runtime".into()),
    })
}

fn fetch_runtime(
    dest: &Path,
    spec: &str,
    expected: &str,
    cancel: &AtomicBool,
) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(35))
        .timeout(Duration::from_secs(600))
        .build();
    let url = format!(
        "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-{}-{spec}-install_only_stripped.tar.gz",
        PYTHON_BUILD.replace('+', "%2B")
    );
    let request = |url: &str| agent.get(url).call().map_err(|_| "runtime_download_failed");
    let mut response = request(&url)?;
    if matches!(response.status(), 301 | 302 | 303 | 307 | 308) {
        let redirect = response
            .header("Location")
            .filter(|v| v.starts_with("https://release-assets.githubusercontent.com/"))
            .ok_or("runtime_download_failed")?;
        response = request(redirect)?;
    }
    if response.status() != 200 {
        return Err("runtime_download_failed".into());
    }
    let mut file = fs::File::create_new(dest).map_err(|_| "private_storage_unavailable")?;
    let mut stream = response.into_reader();
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 32768];
    let mut size = 0;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err("operation_cancelled".into());
        }
        let n = stream
            .read(&mut buffer)
            .map_err(|_| "runtime_download_failed")?;
        if n == 0 {
            break;
        }
        size += n;
        if size > 96 * 1024 * 1024 {
            return Err("runtime_verification_failed".into());
        }
        hash.update(&buffer[..n]);
        file.write_all(&buffer[..n])
            .map_err(|_| "private_storage_unavailable")?;
    }
    if format!("{:x}", hash.finalize()) != expected {
        return Err("runtime_verification_failed".into());
    }
    Ok(())
}

pub(crate) fn managed_runtime(dir: &Path, cancel: &AtomicBool) -> Result<PathBuf, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("operation_cancelled".into());
    }
    let (spec, digest) = python_archive()?;
    private_dir(dir)?;
    let root = dir.join("runtime");
    private_dir(&root)?;
    let target = root.join(format!("{PYTHON_BUILD}-{spec}"));
    let python = if cfg!(windows) {
        "python.exe"
    } else {
        "bin/python3.12"
    };
    if !target
        .try_exists()
        .map_err(|_| "private_storage_unavailable")?
    {
        let temp = root.join(format!(".install-{:032x}", rand::random::<u128>()));
        fs::create_dir(&temp).map_err(|_| "private_storage_unavailable")?;
        let install = || -> Result<(), String> {
            let archive = temp.join("runtime.tar.gz");
            fetch_runtime(&archive, spec, digest, cancel)?;
            #[cfg(windows)]
            let extractor =
                PathBuf::from(std::env::var_os("SYSTEMROOT").ok_or("runtime_extractor_missing")?)
                    .join("System32/tar.exe");
            #[cfg(unix)]
            let extractor = PathBuf::from("/usr/bin/tar");
            if !extractor.is_absolute() || !extractor.is_file() {
                return Err("runtime_extractor_missing".into());
            }
            run(
                python_command(&extractor)
                    .current_dir(&temp)
                    .args(["-xzf", "runtime.tar.gz"]),
                Installation {
                    deadline: Instant::now() + Duration::from_secs(150),
                    cancel,
                },
                "runtime_install_failed",
            )?;
            let extracted = temp.join("python");
            if !extracted.join(python).is_file() || !extracted.join("LICENSE.txt").is_file() {
                return Err("runtime_install_failed".into());
            }
            fs::rename(&extracted, &target).map_err(|_| "runtime_install_failed")?;
            Ok(())
        };
        let result = install();
        let canonical = root.canonicalize().map_err(|_| "sdk_cleanup_failed")?;
        let owned = temp.canonicalize().map_err(|_| "sdk_cleanup_failed")?;
        if owned.parent() != Some(&canonical)
            || owned.file_name() != temp.file_name()
            || !temp.symlink_metadata().is_ok_and(|m| m.is_dir())
        {
            return Err("sdk_cleanup_failed".into());
        }
        fs::remove_dir_all(owned).map_err(|_| "sdk_cleanup_failed")?;
        result?;
    }
    private_dir(&target)?;
    let exe = target.join(python);
    interpreter(&exe)?;
    Ok(exe)
}

pub fn setup(python: &Path, dir: &Path) -> Result<PathBuf, String> {
    setup_cancellable(python, dir, &AtomicBool::new(false))
}

pub fn setup_cancellable(
    python: &Path,
    dir: &Path,
    cancel: &AtomicBool,
) -> Result<PathBuf, String> {
    interpreter(python)?;
    if !dir.is_absolute() || dir.components().any(|c| c == Component::ParentDir) {
        return Err("private_storage_unavailable".into());
    }
    private_dir(dir)?;
    let parent = dir.join("sdk");
    private_dir(&parent)?;
    let target = parent.join(SDK_VERSION);
    // Venv entry points contain absolute paths. Create at the final location
    // exclusively and never repair or remove an installation we did not create.
    match fs::create_dir(&target) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            private_dir(&target)?;
            return verify(
                &target,
                Installation {
                    deadline: Instant::now() + Duration::from_secs(20),
                    cancel,
                },
            );
        }
        Err(_) => return Err("private_storage_unavailable".into()),
    }
    let result = provision(
        python,
        &target,
        Installation {
            deadline: Instant::now() + INSTALL_TIMEOUT,
            cancel,
        },
    );
    if result.is_err() {
        let parent = parent.canonicalize().map_err(|_| "sdk_cleanup_failed")?;
        let owned = target.canonicalize().map_err(|_| "sdk_cleanup_failed")?;
        if owned != parent.join(SDK_VERSION) || !target.symlink_metadata().is_ok_and(|m| m.is_dir())
        {
            return Err("sdk_cleanup_failed".into());
        }
        fs::remove_dir_all(owned).map_err(|_| "sdk_cleanup_failed")?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::tests::Workspace;

    #[test]
    fn shutdown_cancels_an_active_installer_before_the_next_write() {
        let temp = Workspace::new();
        let marker = temp.0.join("ready");
        let canceled = AtomicBool::new(false);
        let deadline = Instant::now() + Duration::from_secs(8);
        thread::scope(|scope| {
            scope.spawn(|| {
                while !marker.exists() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(10));
                }
                assert!(marker.exists());
                canceled.store(true, Ordering::Release);
            });
            let mut cmd = python(&crate::bridge::tests::test_python(), &temp.0);
            cmd.args(["-S", "-c",
                "import pathlib,time; pathlib.Path('ready').touch(); time.sleep(2); pathlib.Path('done').touch()"]);
            let result = run(
                &mut cmd,
                Installation {
                    deadline,
                    cancel: &canceled,
                },
                "provision_failed",
            );
            assert_eq!(result.unwrap_err(), "sdk_setup_cancelled");
            assert!(!temp.0.join("done").exists());
        });
    }

    #[test]
    fn cancelling_a_new_installation_returns_its_directory_for_reuse() {
        let temp = Workspace::new();
        let root = temp.0.canonicalize().unwrap();
        let exe = std::env::current_exe().unwrap();
        let cancelled = AtomicBool::new(true);
        assert_eq!(
            setup_cancellable(&exe, &root, &cancelled).unwrap_err(),
            "sdk_setup_cancelled"
        );
        assert!(!root.join("sdk").join(SDK_VERSION).exists());
    }

    #[test]
    fn rejects_relative_arguments() {
        assert_eq!(
            setup(Path::new("python"), &std::env::temp_dir()).unwrap_err(),
            "invalid_python_path"
        );
        assert_eq!(
            setup(&std::env::current_exe().unwrap(), Path::new("profiles")).unwrap_err(),
            "private_storage_unavailable"
        );
    }

    #[test]
    fn failed_setup_leaves_existing_environments_untouched() {
        let temp = Workspace::new();
        let root = temp.0.canonicalize().unwrap();
        let target = root.join("sdk").join(SDK_VERSION);
        let previous = root.join("sdk").join("older");
        fs::create_dir_all(&previous).unwrap();
        let exe = std::env::current_exe().unwrap();
        assert_eq!(
            setup(&exe, &root).unwrap_err(),
            "python_311_with_venv_required"
        );
        assert!(!target.exists());
        fs::create_dir(&target).unwrap();
        let marker = target.join("preserve");
        fs::write(&marker, b"existing").unwrap();
        assert_eq!(
            setup(&exe, &root).unwrap_err(),
            "sdk_environment_incomplete"
        );
        fs::write(
            target.join("pyvenv.cfg"),
            b"include-system-site-packages = true\n",
        )
        .unwrap();
        assert_eq!(setup(&exe, &root).unwrap_err(), "sdk_environment_invalid");
        assert!(previous.is_dir() && fs::read(&marker).unwrap() == b"existing");
    }
}
