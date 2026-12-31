use tauri_build::{AppManifest, Attributes};

fn main() {
    // The interface is built with npm. Without it the workspace still compiles.
    let page = std::path::Path::new("ui/dist/index.html");
    if !page.exists() {
        let text = "<!doctype html><title>Airlock</title>Built without its interface: run npm install and npm run build in crates/airlock-app/ui, then build again.";
        std::fs::create_dir_all("ui/dist").expect("ui/dist can be created");
        std::fs::write(page, text).expect("ui/dist can be written");
        println!("cargo:warning=built without the interface, see README.md");
    }
    println!("cargo:rerun-if-changed=ui/dist");
    // Lists every command, so that each window gets only what capabilities/ grants it.
    let commands = AppManifest::new().commands(&[
        "overview",
        "pending",
        "picture",
        "answer",
        "show_session",
        "take_shown",
        "watch_session",
        "unwatch",
        "take_over",
        "give_back",
        "send_input",
        "choose_files",
        "close_session",
        "add_account",
        "sign_in",
        "finish_sign_in",
        "set_sites",
        "set_guard",
        "set_login",
        "forget_login",
        "history",
        "past_session",
        "past_picture",
        "history_digests",
        "search_history",
        "export_session",
        "check_history",
        "clear_history",
        "undo_account",
        "remove_account",
        "unlock",
        "lock",
        "set_passphrase",
        "save_settings",
        "apply_settings",
        "check_updates",
        "download_update",
        "install_update",
        "open_release",
        "set_beta_builds",
        "language",
        "set_language",
        "tasks",
        "task_view",
        "past_tasks",
        "attach_files",
        "start_task",
        "tell_task",
        "pause_task",
        "go_on_task",
        "set_task_model",
        "end_task",
        "put_away",
        "remove_task",
        "providers",
        "test_provider",
        "save_provider",
        "remove_provider",
        "choose_models",
        "open_provider_page",
        "pause_session",
        "session_entries",
        "note",
        "close_note",
    ]);
    tauri_build::try_build(Attributes::new().app_manifest(commands)).expect("tauri configuration");
}
