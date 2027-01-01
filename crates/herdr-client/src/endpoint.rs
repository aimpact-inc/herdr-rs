//! Explicit discovery for hosts that opt into the hc process environment.
use serde::Deserialize;
use std::{
    env, io,
    path::{Path, PathBuf},
};
fn path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}
/// Resolve the endpoint without creating directories or starting a service.
/// Pass an explicit socket to the client instead for isolated hosts and tests.
pub fn discover() -> io::Result<PathBuf> {
    let raw = env::var("HC_SESSION").unwrap_or_default();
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
    let home = env::home_dir().ok_or(io::ErrorKind::NotFound)?;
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
        let user: String = env::var("USERNAME")
            .unwrap_or_default()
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
