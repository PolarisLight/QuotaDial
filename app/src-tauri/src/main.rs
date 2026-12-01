// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod single_instance;

fn main() {
    if std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(std::path::Path::file_stem)
        .is_some_and(|name| {
            name.to_string_lossy()
                .eq_ignore_ascii_case("QuotaDial-Preview")
        })
    {
        app_lib::run_preview();
        return;
    }

    #[cfg(windows)]
    let _instance = match single_instance::acquire("Local\\space.cyhao.yetform.quotadial") {
        Ok(Some(instance)) => instance,
        Ok(None) => return,
        Err(error) => {
            eprintln!("Could not acquire the QuotaDial instance lock: {error}");
            return;
        }
    };

    app_lib::run();
}
