// Prevents additional console window on Windows in release
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Match the exact Wry runtime discovery used at startup, without creating
    // a window or running setup. Release smoke waits for the explicit receipt.
    #[cfg(windows)]
    {
        let mut args = std::env::args_os().skip(1);
        if args.next().is_some_and(|arg| arg == "--check-webview2") && args.next().is_none() {
            use std::io::Write;
            match tauri::webview_version() {
                Ok(version) if !version.trim().is_empty() => {
                    let mut out = std::io::stdout().lock();
                    if writeln!(out, "AKASHA_WEBVIEW2_VERSION={version}")
                        .and_then(|_| out.flush())
                        .is_err()
                    {
                        std::process::exit(4);
                    }
                    return;
                }
                Ok(_) => eprintln!("WebView2 discovery returned no version"),
                Err(error) => eprintln!("WebView2 discovery failed: {error}"),
            }
            std::process::exit(3);
        }
    }

    akasha_ui_lib::run()
}
