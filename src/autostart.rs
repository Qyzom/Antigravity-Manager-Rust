// AMR Autostart Management (Linux XDG, Windows Registry & macOS LaunchAgents)

use std::path::PathBuf;

pub fn current_executable_path() -> PathBuf {
    // AppImage sets APPIMAGE to the real .AppImage path; std::env::current_exe()
    // returns the (temporary) mounted binary which vanishes after exit.
    if let Ok(appimage) = std::env::var("APPIMAGE") {
        let p = PathBuf::from(appimage);
        if p.exists() {
            return p;
        }
    }
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("amr"))
}

#[cfg(target_os = "linux")]
fn write_entry(path: &std::path::Path, content: &str) -> std::io::Result<()> {
    use std::io::Write;
    if std::fs::read(path).is_ok_and(|bytes| bytes == content.as_bytes()) {
        return Ok(());
    }
    let parent = path.parent().unwrap();
    std::fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(content.as_bytes())?;
    tmp.persist(path)?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn desktop_arg(path: &std::path::Path) -> String {
    let escaped = path
        .to_string_lossy()
        .replace('\\', "\\\\\\\\")
        .replace('"', "\\\\\"")
        .replace('$', "\\\\$")
        .replace('`', "\\\\`")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

#[cfg(target_os = "linux")]
fn linux_exec(exe: &std::path::Path, data: Option<PathBuf>) -> std::io::Result<String> {
    if let Some(data) = data {
        let entry = data.join("applications/amr.desktop");
        let desktop = std::fs::read_to_string(&entry).unwrap_or_default();
        if desktop.lines().any(|l| l == "X-AppImage-Name=AMR")
            && desktop
                .lines()
                .any(|l| l.strip_prefix("TryExec=").map(std::path::Path::new) == Some(exe))
        {
            let script = data.join("amr/appimage-autostart.sh");
            write_entry(&script, include_str!("amr-appimage-autostart.sh"))?;
            return Ok(format!(
                "/bin/sh {} {} {}",
                desktop_arg(&script),
                desktop_arg(&entry),
                desktop_arg(exe)
            ));
        }
    }
    Ok(format!("{} --start-minimized", desktop_arg(exe)))
}

pub fn set_autostart(enable: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let desktop_file = dirs::config_dir()
            .ok_or("Missing XDG config directory")?
            .join("autostart/amr.desktop");
        if enable {
            let exec = linux_exec(&current_executable_path(), dirs::data_dir())
                .map_err(|e| e.to_string())?;
            let content = format!(
                "[Desktop Entry]\nType=Application\nVersion=1.0\nName=AMR\nComment=AMR (Antigravity Manager Rust) AI Protocol Proxy Daemon\nExec={exec}\nTerminal=false\nIcon=amr\nCategories=Utility;Development;\nStartupNotify=false\nStartupWMClass=amr\n"
            );
            write_entry(&desktop_file, &content).map_err(|e| e.to_string())?;
        } else if let Err(e) = std::fs::remove_file(&desktop_file) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(e.to_string());
            }
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        let current_exe = current_executable_path();
        let exe_path = current_exe.to_string_lossy();
        let auto = auto_launch::AutoLaunchBuilder::new()
            .set_app_name("AMR")
            .set_app_path(exe_path.as_ref())
            .set_args(&["--start-minimized"])
            .build();

        if let Ok(auto) = auto {
            if enable {
                let _ = auto.enable();
            } else {
                let _ = auto.disable();
            }
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            let agents_dir = home.join("Library").join("LaunchAgents");
            let plist_path = agents_dir.join("com.qyzom.amr.plist");
            if enable {
                let _ = std::fs::create_dir_all(&agents_dir);
                let current_exe = current_executable_path();
                let exe_escaped = current_exe
                    .to_string_lossy()
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
                    .replace('"', "&quot;")
                    .replace('\'', "&apos;");
                let plist = format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
    <key>Label</key>\n\
    <string>com.qyzom.amr</string>\n\
    <key>ProgramArguments</key>\n\
    <array>\n\
        <string>{}</string>\n\
        <string>--start-minimized</string>\n\
    </array>\n\
    <key>RunAtLoad</key>\n\
    <true/>\n\
</dict>\n\
</plist>\n",
                    exe_escaped
                );
                std::fs::write(&plist_path, plist)
                    .map_err(|e| format!("Failed to create LaunchAgent plist: {}", e))?;
            } else if plist_path.exists() {
                let _ = std::fs::remove_file(&plist_path);
            }
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = enable;
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    #[test]
    fn shelly_upgrade_before_next_login() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let entry = data.join("applications/amr.desktop");
        let old = data.join("AMR old.AppImage");
        let new = data.join("AMR $new; update.AppImage");
        let register = |path: &std::path::Path| {
            write_entry(
                &entry,
                &format!(
                    "[Desktop Entry]\nX-AppImage-Name=AMR\nTryExec={}\n",
                    path.display()
                ),
            )
            .unwrap();
        };
        register(&old);
        let exec = linux_exec(&old, Some(data.to_owned())).unwrap();
        assert!(exec.starts_with("/bin/sh "));
        assert_eq!(
            linux_exec(&new, Some(data.to_owned())).unwrap(),
            format!("{} --start-minimized", desktop_arg(&new))
        );
        let run = || {
            Command::new("/bin/sh")
                .arg(data.join("amr/appimage-autostart.sh"))
                .arg(&entry)
                .arg(&old)
                .output()
                .unwrap()
                .stdout
        };
        for path in [&old, &new] {
            fs::write(path, "#!/bin/sh\necho \"$0 $*\"\n").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::remove_file(&entry).unwrap();
        assert_eq!(
            run(),
            format!("{} --start-minimized\n", old.display()).as_bytes()
        );
        fs::remove_file(&old).unwrap();
        register(&new);
        assert_eq!(
            run(),
            format!("{} --start-minimized\n", new.display()).as_bytes()
        );
    }
}
