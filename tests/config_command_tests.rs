//! Runs the real binary with a temporary home directory, to check what the
//! config-update commands write to the config file, when the app asks for the
//! API domain, and how a failed `--once` ends.
#![cfg(unix)]

use std::fs::File;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const FILE_DOMAIN: &str = "https://file.example.com";

/// Where `dirs::config_dir()` puts the config file for this home directory.
fn config_file(home: &Path) -> PathBuf {
    let config_dir = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join(".config")
    };
    config_dir.join("liiga_teletext/config.toml")
}

fn write_config(home: &Path, content: &str) -> PathBuf {
    let path = config_file(home);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
    path
}

/// Starts a plain HTTP server that answers every request with `status`.
/// Returns its URL.
fn start_server(status: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let response = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n");
            let _ = stream.write_all(response.as_bytes());
        }
    });
    url
}

/// Starts a server where `tournament=playoffs` fails and every other
/// tournament has one game on `date`.
fn start_server_without_playoffs(date: &str) -> String {
    let games = format!(
        r#"{{"games":[{{"id":1,"season":2027,"start":"{date}T15:30:00Z","homeTeam":{{"teamId":"1:TPS","teamName":"TPS","goals":0,"goalEvents":[]}},"awayTeam":{{"teamId":"2:HIFK","teamName":"HIFK","goals":0,"goalEvents":[]}},"finishedType":null,"started":false,"ended":false,"gameTime":0,"serie":"RUNKOSARJA"}}],"previousGameDate":null,"nextGameDate":null}}"#
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0u8; 1024];
            let length = stream.read(&mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..length]).into_owned();
            let (status, body) = if request.contains("tournament=playoffs") {
                ("500 Internal Server Error", "")
            } else {
                ("200 OK", games.as_str())
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    url
}

/// How a run of the binary ended, and what it printed.
struct Run {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

/// Runs the binary with only the given `LIIGA_*` variables set and `input`
/// on stdin. The process is killed after 30 seconds, so a prompt that
/// waits for more input fails the test instead of hanging it.
fn run(home: &TempDir, args: &[&str], env: &[(&str, &str)], input: &str) -> Run {
    let stdout_path = home.path().join("stdout.txt");
    let stderr_path = home.path().join("stderr.txt");
    let mut command = Command::new(env!("CARGO_BIN_EXE_liiga_teletext"));
    command
        .args(args)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join(".config"))
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .env_remove("LIIGA_API_DOMAIN")
        .env_remove("LIIGA_LOG_FILE")
        .env_remove("LIIGA_HTTP_TIMEOUT")
        .env_remove("LIIGA_BLACK_BACKGROUND")
        // Nothing here needs the internet; this stops the version check
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("NO_PROXY", "127.0.0.1")
        .stdin(Stdio::piped())
        .stdout(File::create(&stdout_path).unwrap())
        .stderr(File::create(&stderr_path).unwrap());
    for (key, value) in env {
        command.env(key, value);
    }

    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return Run {
                status,
                stdout: std::fs::read_to_string(&stdout_path).unwrap(),
                stderr: std::fs::read_to_string(&stderr_path).unwrap(),
            };
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("{args:?} did not finish in 30 seconds (waiting for input?)");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn set_log_file_does_not_save_environment_overrides() {
    let home = tempfile::tempdir().unwrap();
    let config_path = write_config(home.path(), &format!("api_domain = \"{FILE_DOMAIN}\"\n"));
    let log_path = home.path().join("custom.log");

    let Run { status, .. } = run(
        &home,
        &["--set-log-file", log_path.to_str().unwrap()],
        &[
            ("LIIGA_API_DOMAIN", "https://env.example.com"),
            ("LIIGA_HTTP_TIMEOUT", "99"),
        ],
        "",
    );

    assert!(status.success(), "command failed: {status}");
    let saved = std::fs::read_to_string(&config_path).unwrap();
    assert!(saved.contains(FILE_DOMAIN), "saved domain changed: {saved}");
    assert!(
        !saved.contains("env.example.com"),
        "env domain saved: {saved}"
    );
    assert!(!saved.contains("99"), "env timeout saved: {saved}");
    assert!(saved.contains("custom.log"), "log path not saved: {saved}");
}

#[test]
fn set_log_file_keeps_an_invalid_config_file() {
    let home = tempfile::tempdir().unwrap();
    let broken = format!("api_domain = \"{FILE_DOMAIN}\"\nhttp_timeout_seconds = \n");
    let config_path = write_config(home.path(), &broken);

    let result = run(&home, &["--set-log-file", "/tmp/unused.log"], &[], "");

    assert!(!result.status.success(), "should fail on an invalid file");
    assert!(
        result.stderr.contains("Invalid config file"),
        "must not fall back to defaults: {}",
        result.stderr
    );
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), broken);
}

#[test]
fn set_black_background_saves_the_choice_and_keeps_the_rest() {
    let home = tempfile::tempdir().unwrap();
    let config_path = write_config(
        home.path(),
        &format!("api_domain = \"{FILE_DOMAIN}\"\nhttp_timeout_seconds = 25\n"),
    );

    for (choice, saved_line) in [
        ("off", "black_background = false"),
        ("on", "black_background = true"),
    ] {
        let result = run(&home, &["--set-black-background", choice], &[], "");

        assert!(result.status.success(), "{}", result.stderr);
        let saved = std::fs::read_to_string(&config_path).unwrap();
        assert!(saved.contains(saved_line), "{choice}: {saved}");
        assert!(saved.contains(FILE_DOMAIN), "{saved}");
        assert!(saved.contains("http_timeout_seconds = 25"), "{saved}");
    }
}

#[test]
fn set_black_background_keeps_a_saved_http_address() {
    // Nothing tests the address here, so changing it could break the app
    let home = tempfile::tempdir().unwrap();
    let saved_address = "api_domain = \"http://localhost:8080\"\n";
    let config_path = write_config(home.path(), saved_address);

    let result = run(&home, &["--set-black-background", "off"], &[], "");

    assert!(result.status.success(), "{}", result.stderr);
    let saved = std::fs::read_to_string(&config_path).unwrap();
    assert!(saved.contains(saved_address), "{saved}");
}

#[test]
fn list_config_names_the_environment_only_when_its_background_is_used() {
    let home = tempfile::tempdir().unwrap();
    write_config(
        home.path(),
        &format!("api_domain = \"{FILE_DOMAIN}\"\nblack_background = false\n"),
    );

    for (value, from_env) in [("on", true), ("maybe", false)] {
        let env = [("LIIGA_BLACK_BACKGROUND", value)];
        let stdout = run(&home, &["--list-config"], &env, "").stdout;

        assert!(stdout.contains("Black Background"), "{stdout}");
        assert_eq!(
            stdout.contains("Black Background (from env)"),
            from_env,
            "{value}: {stdout}"
        );
    }
}

/// Black in the 256-color palette, as a background.
const BLACK_BACKGROUND: &str = "\x1b[48;5;16m";

#[test]
fn black_background_follows_the_config_file_and_the_environment() {
    let home = tempfile::tempdir().unwrap();
    let api = start_server("400 Bad Request");
    let once = |config: &str, env: &[(&str, &str)]| {
        write_config(home.path(), &format!("api_domain = \"{api}\"\n{config}"));
        let stdout = run(&home, &["--once"], env, "").stdout;
        assert!(stdout.contains("Virhe haettaessa otteluita"), "{stdout}");
        stdout.contains(BLACK_BACKGROUND)
    };

    assert!(once("", &[]), "on by default");
    assert!(!once("black_background = false\n", &[]), "off in the file");
    assert!(
        !once("", &[("LIIGA_BLACK_BACKGROUND", "off")]),
        "off for one run"
    );
    assert!(
        once(
            "black_background = false\n",
            &[("LIIGA_BLACK_BACKGROUND", "on")]
        ),
        "the environment wins over the file"
    );
}

const PROMPT: &str = "API DOMAIN CONFIGURATION";

#[test]
fn list_config_on_a_fresh_install_does_not_ask_for_the_api_domain() {
    let home = tempfile::tempdir().unwrap();

    let result = run(&home, &["--list-config"], &[], "");

    assert!(result.status.success(), "{}", result.stderr);
    assert!(!result.stdout.contains(PROMPT), "{}", result.stdout);
    assert!(result.stdout.contains("No configuration found"));
}

#[test]
fn log_file_variable_works_without_a_config_file() {
    let home = tempfile::tempdir().unwrap();
    let log_dir = home.path().join("my-logs");
    let log_file = log_dir.join("liiga.log");

    let result = run(
        &home,
        &["--list-config"],
        &[("LIIGA_LOG_FILE", log_file.to_str().unwrap())],
        "",
    );

    assert!(result.status.success(), "{}", result.stderr);
    let files: Vec<String> = std::fs::read_dir(&log_dir)
        .expect("the log folder is created")
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].starts_with("liiga.log."), "{files:?}");
}

#[test]
fn cancelled_first_run_asks_for_the_api_domain_once() {
    let home = tempfile::tempdir().unwrap();

    let result = run(&home, &["--once"], &[], "\n\n\n");

    assert!(!result.status.success());
    assert_eq!(result.stdout.matches(PROMPT).count(), 1);
}

#[test]
fn config_tests_the_address_it_saves() {
    // The server speaks only HTTP and the domain is saved as https://, so
    // saving it would leave the app with an address that doesn't work
    let home = tempfile::tempdir().unwrap();
    let http_only = start_server("200 OK");

    let result = run(&home, &["--config", &http_only], &[], "");

    assert!(!result.status.success(), "{}", result.stdout);
    assert!(result.stderr.contains("API test failed"));
    assert!(!result.stdout.contains(PROMPT), "{}", result.stdout);
    assert!(!config_file(home.path()).exists());
}

#[test]
fn failed_once_prints_the_error_and_exits_with_1() {
    let home = tempfile::tempdir().unwrap();
    let api = start_server("400 Bad Request");

    let result = run(&home, &["--once"], &[("LIIGA_API_DOMAIN", &api)], "");

    assert_eq!(
        result.status.code(),
        Some(1),
        "scripts must see the failure"
    );
    assert!(
        result.stdout.contains("Virhe haettaessa otteluita"),
        "stdout: {}\nstderr: {}",
        result.stdout,
        result.stderr
    );
    assert!(
        !result.stdout.contains("\x1b[0J"),
        "must not clear the terminal"
    );
}

#[test]
fn once_with_missing_games_shows_the_rest_and_exits_with_1() {
    let home = tempfile::tempdir().unwrap();
    // Next year, because past dates use another endpoint
    let next_year = liiga_teletext::local_time::today().year() + 1;
    let date = format!("{next_year}-04-10");
    let api = start_server_without_playoffs(&date);

    let result = run(
        &home,
        &["--once", "--date", &date],
        &[("LIIGA_API_DOMAIN", &api)],
        "",
    );

    assert!(result.stdout.contains("TPS"), "stdout: {}", result.stdout);
    assert!(
        result.stderr.contains("some games may be missing"),
        "stderr: {}",
        result.stderr
    );
    assert_eq!(result.status.code(), Some(1));
}
