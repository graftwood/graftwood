//! Where a tier listens: a TCP address, or a Unix socket named `unix:PATH`.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;

/// Where to listen: a TCP address, or `unix:` and the path of a socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listen {
    /// A TCP address. Port 0 picks a free port.
    Tcp(SocketAddr),
    /// A Unix socket, created mode `0600` in a directory only its user can enter.
    Unix(PathBuf),
}

impl FromStr for Listen {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        match text.strip_prefix("unix:") {
            Some("") => Err("a unix: address needs a path".to_owned()),
            Some(path) => Ok(Self::Unix(PathBuf::from(path))),
            None => text
                .parse()
                .map(Self::Tcp)
                .map_err(|_| format!("{text} is neither a socket address nor unix:PATH")),
        }
    }
}

impl fmt::Display for Listen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp(addr) => write!(f, "{addr}"),
            Self::Unix(path) => write!(f, "unix:{}", path.display()),
        }
    }
}

#[cfg(test)]
mod test {
    #![allow(clippy::unwrap_used)]

    use super::Listen;

    #[test]
    fn an_address_is_a_socket_address_or_unix_and_a_path() {
        assert_eq!(
            "127.0.0.1:7878".parse::<Listen>().unwrap(),
            Listen::Tcp("127.0.0.1:7878".parse().unwrap())
        );
        let unix: Listen = "unix:/run/graftwood/a.sock".parse().unwrap();
        assert_eq!(unix, Listen::Unix("/run/graftwood/a.sock".into()));
        assert_eq!(unix.to_string(), "unix:/run/graftwood/a.sock");
        assert_eq!(
            Listen::Tcp("127.0.0.1:1".parse().unwrap()).to_string(),
            "127.0.0.1:1"
        );
        assert!("unix:".parse::<Listen>().is_err());
        assert!("not an address".parse::<Listen>().is_err());
    }
}
