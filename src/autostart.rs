// AMR Autostart Management (Linux XDG & Windows Registry)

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

pub fn set_autostart(enable: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        if let Some(config_dir) = dirs::config_dir() {
            let autostart_dir = config_dir.join("autostart");
            let desktop_file = autostart_dir.join("amr.desktop");

            if enable {
                let _ = std::fs::create_dir_all(&autostart_dir);
                let current_exe = current_executable_path();
                let exe_escaped = current_exe
                    .to_string_lossy()
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('%', "%%");
                let entry_content = format!(
                    "[Desktop Entry]\nType=Application\nVersion=1.0\nName=AMR\nComment=AMR (Antigravity Manager Rust) AI Protocol Proxy Daemon\nExec=\"{}\" --start-minimized\nTerminal=false\nIcon=amr\nCategories=Utility;Development;\nStartupNotify=false\nStartupWMClass=amr\n",
                    exe_escaped
                );
                std::fs::write(&desktop_file, entry_content)
                    .map_err(|e| format!("Failed to create autostart entry: {}", e))?;
            } else if desktop_file.exists() {
                let _ = std::fs::remove_file(&desktop_file);
            }
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        let current_exe = current_executable_path();
        let exe_raw = current_exe.to_string_lossy();
        let quoted_exe = if exe_raw.starts_with('"') {
            exe_raw.to_string()
        } else {
            format!("\"{}\"", exe_raw)
        };
        let auto = auto_launch::AutoLaunchBuilder::new()
            .set_app_name("AMR")
            .set_app_path(&quoted_exe)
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
