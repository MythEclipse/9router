use std::io::{self, IsTerminal, Write};
use std::process::{Command, ExitCode, Stdio};

/// Parsed launcher invocation.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// No arguments in an interactive terminal: show the menu.
    Menu,
    /// Print the binary version and exit immediately.
    Version,
    /// Run the server with launcher options.
    Serve {
        port: u16,
        host: String,
        tray: bool,
        background: bool,
        skip_update: bool,
    },
    /// Not a launcher invocation; let the framework handle it.
    PassThrough,
}

/// Decide what the launcher should do for the given CLI arguments.
pub fn parse(args: &[String]) -> Action {
    if args.is_empty() {
        return Action::Menu;
    }
    if args.len() == 1 && matches!(args[0].as_str(), "--version" | "-V") {
        return Action::Version;
    }
    let mut port: u16 = 20128;
    let mut host = "0.0.0.0".to_string();
    let mut tray = false;
    let mut background = false;
    let mut skip_update = false;
    let mut launcher_flag = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--launcher" => launcher_flag = true,
            "--tray" => {
                tray = true;
                launcher_flag = true;
            }
            "--background" => {
                background = true;
                launcher_flag = true;
            }
            "--skip-update" => {
                skip_update = true;
                launcher_flag = true;
            }
            "--port" => {
                index += 1;
                match args.get(index).and_then(|value| value.parse::<u16>().ok()) {
                    Some(value) => {
                        port = value;
                        launcher_flag = true;
                    }
                    None => return Action::PassThrough,
                }
            }
            "--host" => {
                index += 1;
                match args.get(index) {
                    Some(value) => {
                        host = value.clone();
                        launcher_flag = true;
                    }
                    None => return Action::PassThrough,
                }
            }
            _ => return Action::PassThrough,
        }
        index += 1;
    }
    if launcher_flag {
        Action::Serve {
            port,
            host,
            tray,
            background,
            skip_update,
        }
    } else {
        Action::PassThrough
    }
}

fn exe() -> String {
    std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "9router".into())
}

fn run_child(args: &[String]) -> ExitCode {
    match Command::new(exe()).args(args).status() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(status) => ExitCode::from(status.code().unwrap_or(1) as u8),
        Err(error) => {
            eprintln!("Failed to launch 9router: {error}");
            ExitCode::FAILURE
        }
    }
}

fn exec_or_run(args: &[String]) -> ExitCode {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = Command::new(exe()).args(args).exec();
        eprintln!("Failed to launch 9router: {error}");
        ExitCode::FAILURE
    }
    #[cfg(not(unix))]
    {
        run_child(args)
    }
}

fn spawn_background(port: u16, host: &str, tray: bool, skip_update: bool) -> ExitCode {
    let log_dir = std::env::var("DATA_DIR")
        .ok()
        .map(|dir| dir.trim().to_string())
        .filter(|dir| !dir.is_empty())
        .map(|dir| std::path::PathBuf::from(dir).join("logs"))
        .unwrap_or_else(|| std::path::PathBuf::from("storage/logs"));
    let _ = std::fs::create_dir_all(&log_dir);
    let log_path = log_dir.join("server.log");
    let log = match std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("Failed to open {}: {error}", log_path.display());
            return ExitCode::FAILURE;
        }
    };
    let log_err = match log.try_clone() {
        Ok(file) => file,
        Err(error) => {
            eprintln!("Failed to prepare log file: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut command = Command::new(exe());
    command.args(["serve", "--port", &port.to_string(), "--host", host]);
    if tray {
        command.arg("--tray");
    }
    if skip_update {
        command.arg("--skip-update");
    }
    match command
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .spawn()
    {
        Ok(child) => {
            println!(
                "9router started in background (pid {}), listening on http://{host}:{port}",
                child.id()
            );
            println!("Logs: {}", log_path.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Failed to start 9router: {error}");
            ExitCode::FAILURE
        }
    }
}

fn menu() -> ExitCode {
    loop {
        println!("9router launcher (v{})", env!("CARGO_PKG_VERSION"));
        println!("  1) Start server (foreground)");
        println!("  2) Start server in background");
        println!("  3) Show connection info");
        println!("  4) MITM certificate status");
        println!("  5) Tray autostart status");
        println!("  6) Check / install update");
        println!("  0) Exit");
        print!("Choice: ");
        let _ = io::stdout().flush();
        let mut line = String::new();
        if io::stdin().read_line(&mut line).is_err() {
            return ExitCode::SUCCESS;
        }
        match line.trim() {
            "1" => return exec_or_run(&["serve".to_string()]),
            "2" => return spawn_background(20128, "0.0.0.0", false, false),
            "3" => {
                let _ = run_child(&["connect".to_string()]);
            }
            "4" => {
                let _ = run_child(&["mitm:status".to_string()]);
            }
            "5" => {
                let _ = run_child(&["tray".to_string()]);
            }
            "6" => {
                let _ = run_child(&["update".to_string()]);
            }
            "0" | "q" | "quit" => return ExitCode::SUCCESS,
            "" => {}
            _ => println!("Unknown choice"),
        }
        println!();
    }
}

/// Intercept launcher invocations before the framework parses arguments.
/// Returns `Some(exit_code)` when the launcher handled the invocation.
pub fn run() -> Option<ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse(&args) {
        Action::PassThrough => None,
        Action::Version => {
            println!("9router {}", env!("CARGO_PKG_VERSION"));
            Some(ExitCode::SUCCESS)
        }
        Action::Menu => {
            if io::stdin().is_terminal() {
                Some(menu())
            } else {
                None
            }
        }
        Action::Serve {
            port,
            host,
            tray,
            background,
            skip_update,
        } => {
            if background {
                Some(spawn_background(port, &host, tray, skip_update))
            } else {
                let mut args = vec![
                    "serve".to_string(),
                    "--port".to_string(),
                    port.to_string(),
                    "--host".to_string(),
                    host,
                ];
                if tray {
                    args.push("--tray".to_string());
                }
                if skip_update {
                    args.push("--skip-update".to_string());
                }
                Some(exec_or_run(&args))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn parses_launcher_flags() {
        assert_eq!(
            parse(&args(&[
                "--port",
                "3010",
                "--host",
                "127.0.0.1",
                "--background",
                "--tray",
                "--skip-update",
            ])),
            Action::Serve {
                port: 3010,
                host: "127.0.0.1".into(),
                tray: true,
                background: true,
                skip_update: true,
            }
        );
    }

    #[test]
    fn parses_version_flags() {
        assert_eq!(parse(&args(&["--version"])), Action::Version);
        assert_eq!(parse(&args(&["-V"])), Action::Version);
    }

    #[test]
    fn empty_args_open_menu() {
        assert_eq!(parse(&[]), Action::Menu);
    }

    #[test]
    fn framework_commands_pass_through() {
        assert_eq!(parse(&args(&["serve", "--port", "20128"])), Action::PassThrough);
        assert_eq!(parse(&args(&["migrate"])), Action::PassThrough);
        assert_eq!(parse(&args(&["--port", "bad"])), Action::PassThrough);
    }
}
