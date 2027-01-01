//! Explicit discovery for hosts that opt into the hc process environment.
use serde::Deserialize;
use std::{
    env, io,
    path::{Path, PathBuf},
};
/// Resolve the endpoint without creating directories or starting a service.
/// Pass an explicit socket to the client instead for isolated hosts and tests.
pub fn discover() -> io::Result<PathBuf> {
    discover_with(|name| env::var_os(name))
}
/// Use the application's settled login environment, without changing the process.
pub fn discover_with(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> io::Result<PathBuf> {
    let path = |name: &str| get(name).filter(|s| !s.is_empty()).map(PathBuf::from);
    let raw = get("HC_SESSION")
        .unwrap_or_default()
        .into_string()
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    let session = match raw.trim() {
        "" => "default",
        name => name,
    };
    if matches!(session, "." | "..")
        || session
            .chars()
            .any(|c| c.is_control() || r#"/\:*?"<>|"#.contains(c))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid HC_SESSION",
        ));
    }
    if let Some(p) = path("HC_SOCKET") {
        return Ok(p);
    }
    let home = path(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .or_else(env::home_dir)
        .ok_or(io::ErrorKind::NotFound)?;
    #[cfg(windows)]
    let config = path("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"));
    #[cfg(unix)]
    let config = home.join(".config");
    let file = path("XDG_CONFIG_HOME")
        .unwrap_or(config)
        .join("herdr-core/config.toml");
    if let Some(p) = configured(&file)? {
        return Ok(p);
    }
    #[cfg(windows)]
    {
        let user: String = get("USERNAME")
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        Ok(PathBuf::from(format!(
            r"\\.\pipe\herdr-core-{user}-{session}.sock"
        )))
    }
    #[cfg(unix)]
    {
        let run = path("XDG_RUNTIME_DIR").or_else(|| {
            // getuid has no preconditions.
            let dir = PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() }));
            dir.is_dir().then_some(dir)
        });
        let root = match run {
            Some(p) => p.join("herdr-core"),
            None => path("XDG_STATE_HOME")
                .unwrap_or_else(|| home.join(".local/state"))
                .join("herdr-core")
                .join(session),
        };
        Ok(root.join(format!("{session}.sock")))
    }
}
fn configured(file: &Path) -> io::Result<Option<PathBuf>> {
    #[derive(Deserialize)]
    struct Config {
        socket: Option<PathBuf>,
    }
    match std::fs::read_to_string(file) {
        Ok(s) => toml::from_str::<Config>(&s)
            .map(|c| c.socket)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
#[cfg(unix)]
pub(crate) type Socket = tokio::net::UnixStream;
#[cfg(windows)]
pub(crate) type Socket = tokio::net::windows::named_pipe::NamedPipeClient;
pub(crate) async fn connect(path: &Path) -> io::Result<Socket> {
    #[cfg(unix)]
    {
        Socket::connect(path).await
    }
    #[cfg(windows)]
    {
        tokio::net::windows::named_pipe::ClientOptions::new().open(path)
    }
}
