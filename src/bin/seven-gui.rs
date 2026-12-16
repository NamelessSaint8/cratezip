#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use seven_rust::desktop::{ShellAction, launch};
use std::path::PathBuf;

fn main() {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let action = match arguments.as_slice() {
        [] => None,
        [command, path] => command
            .to_str()
            .and_then(|command| ShellAction::from_command(command, PathBuf::from(path))),
        _ => None,
    };
    if arguments.is_empty() || action.is_some() {
        launch(action);
    } else {
        rfd::MessageDialog::new()
            .set_title("CrateZip")
            .set_description("Select one archive or one numbered volume.")
            .set_level(rfd::MessageLevel::Error)
            .show();
        std::process::exit(2);
    }
}
