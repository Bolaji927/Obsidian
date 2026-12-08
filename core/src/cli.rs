//! The `openboard` command: read and change OpenBoard work items from a shell or an agent.
//! The app ships it as a link to its own executable, which calls [`run`] when started under that
//! name; `src/bin/openboard.rs` is the same command for `cargo run` and tests.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::Value;

use crate::ProjectStore;
use crate::agent::{self, Command};

/// Runs one command line (the arguments after the program name) and returns its exit status.
pub fn run(mut args: Vec<String>) -> i32 {
    let store_path = take_store_option(&mut args)
        .or_else(|| std::env::var("OPENBOARD_STORE").ok().filter(|path| !path.is_empty()))
        .unwrap_or_else(default_store);

    let command = match agent::parse_command(&args) {
        Ok(command) => command,
        Err(error) => return fail(&error.to_string()),
    };
    match command {
        Command::Help => {
            println!("{}", agent::guide());
            return 0;
        }
        Command::Refused(message) => return fail(&message),
        _ => {}
    }
    // The app creates the store; an agent pointed at a missing file is most likely a typo.
    if !std::path::Path::new(&store_path).exists() {
        return fail(&format!("No OpenBoard data at {store_path}. Open the app once, or pass --store <path>."));
    }
    let store = match ProjectStore::open(store_path) {
        Ok(store) => store,
        Err(error) => return fail(&error.to_string()),
    };
    match command {
        Command::Mcp => serve_mcp(&store),
        Command::Tool(tool, mut arguments) => {
            // `markdown --out FILE` writes the file instead of printing the text.
            let out = arguments.as_object_mut().and_then(|options| options.remove("out"));
            match agent::call(&store, tool, &arguments) {
                Ok(value) => match out.as_ref().and_then(Value::as_str) {
                    Some(path) => write_markdown(path, &value),
                    None => {
                        println!("{}", serde_json::to_string_pretty(&value).unwrap_or_default());
                        0
                    }
                },
                Err(error) => fail(&error.to_string()),
            }
        }
        Command::Help | Command::Refused(_) => 0,
    }
}

fn write_markdown(path: &str, value: &Value) -> i32 {
    if let Some(pages) = value.get("svg").and_then(Value::as_array) {
        return write_pages(path, value, pages);
    }
    let Some(text) = value.get("markdown").or_else(|| value.get("ics")).and_then(Value::as_str) else {
        return fail("--out works with the markdown, timesheet, calendar-export, and event commands.");
    };
    if let Err(error) = std::fs::write(path, text) {
        return fail(&format!("Couldn't write {path}: {error}"));
    }
    let project = value.get("project").cloned().unwrap_or(Value::Null);
    println!("{}", serde_json::json!({ "project": project, "written": path, "bytes": text.len() }));
    0
}

/// The calendar's SVG pages: one file, or one per month with the month before the extension.
fn write_pages(path: &str, value: &Value, pages: &[Value]) -> i32 {
    let months: Vec<&str> = value
        .get("months")
        .and_then(Value::as_array)
        .map(|m| m.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut written = vec![];
    for (index, page) in pages.iter().enumerate() {
        let file = if pages.len() == 1 {
            path.to_string()
        } else {
            let month = months.get(index).copied().unwrap_or("page");
            match path.rsplit_once('.') {
                Some((stem, extension)) if !extension.contains('/') => format!("{stem}-{month}.{extension}"),
                _ => format!("{path}-{month}.svg"),
            }
        };
        if let Err(error) = std::fs::write(&file, page.as_str().unwrap_or_default()) {
            return fail(&format!("Couldn't write {file}: {error}"));
        }
        written.push(file);
    }
    println!("{}", serde_json::json!({ "written": written }));
    0
}

/// MCP over stdio: one JSON-RPC message per line in, one per line out.
fn serve_mcp(store: &std::sync::Arc<ProjectStore>) -> i32 {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(message) => agent::handle_mcp(store, &message),
            Err(error) => Some(serde_json::json!({
                "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": format!("Parse error: {error}") }
            })),
        };
        if let Some(answer) = answer
            && writeln!(stdout, "{answer}").and_then(|_| stdout.flush()).is_err()
        {
            break;
        }
    }
    0
}

fn take_store_option(args: &mut Vec<String>) -> Option<String> {
    let index = args.iter().position(|arg| arg == "--store")?;
    args.remove(index);
    (index < args.len()).then(|| args.remove(index))
}

fn default_store() -> String {
    let path = default_store_path();
    // Data kept under the app's previous name comes along the first time.
    let _ = crate::previous::adopt_data(&path);
    path.to_string_lossy().into_owned()
}

/// Where the app and the `openboard` command keep their data unless `--store` says otherwise.
/// macOS: `~/Library/Application Support/OpenBoard/OpenBoard.sqlite`.
/// Windows: `%APPDATA%\OpenBoard\OpenBoard.sqlite`.
/// Linux and others: `$XDG_DATA_HOME/OpenBoard/OpenBoard.sqlite`, else `~/.local/share/OpenBoard/…`.
/// Inside a Flatpak, `XDG_DATA_HOME` points into the sandbox (`~/.var/app/…`), so the host's data
/// folder is used instead (the Flatpak shares `xdg-data/OpenBoard`): the app, the command in the
/// sandbox, and a command installed outside it all see the same data.
pub fn default_store_path() -> PathBuf {
    let home =
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    let absolute = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
    let folder = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        absolute("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"))
    } else if std::env::var_os("FLATPAK_ID").is_some() {
        absolute("HOST_XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"))
    } else {
        absolute("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"))
    };
    folder.join("OpenBoard/OpenBoard.sqlite")
}

fn fail(message: &str) -> i32 {
    eprintln!("openboard: {message}");
    1
}
