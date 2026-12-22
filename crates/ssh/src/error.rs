use std::io;

/// Every text here goes on the screen as it is.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The name {0} was not found. Check the spelling and your network.")]
    UnknownName(String),
    #[error("{0} did not answer.")]
    Timeout(String),
    #[error("{host} cannot be reached: {reason}")]
    Unreachable {
        host: String,
        reason: String,
        /// The host itself has said no.
        refused: bool,
    },
    #[error("The {vpn} VPN is not connected: {reason}.")]
    Vpn {
        vpn: String,
        reason: String,
        needs_person: bool,
    },
    #[error("The host key of {0} was not accepted, so nothing was sent to it.")]
    HostKey(String),
    #[error("{host} did not accept the sign-in as {user}.")]
    SignIn { host: String, user: String },
    #[error("{0} closed the connection during the sign-in.")]
    Closed(String),
    #[error("The sign-in was cancelled.")]
    Cancelled,
    #[error("The key file {path} cannot be used: {reason}")]
    KeyFile { path: String, reason: String },
    #[error("The list of known hosts cannot be used: {0}")]
    KnownHosts(io::Error),
    #[error("The host does not allow a terminal.")]
    NoShell,
    #[error("{0} does not offer files over SFTP.")]
    NoFiles(String),
    #[error("{path}: {reason}")]
    Path { path: String, reason: String },
    #[error("The copy of {0} is not the same as the original. Start it again.")]
    Different(String),
    #[error("The connection got lost.")]
    Lost,
    #[error("The SSH connection failed: {0}")]
    Ssh(#[from] russh::Error),
}

impl Error {
    /// True when the same thing would happen again without the person.
    pub fn needs_person(&self) -> bool {
        match self {
            Self::Vpn { needs_person, .. } => *needs_person,
            Self::UnknownName(_)
            | Self::Timeout(_)
            | Self::Unreachable { .. }
            | Self::Lost
            | Self::Ssh(_) => false,
            _ => true,
        }
    }
}

impl From<russh::SendError> for Error {
    fn from(_: russh::SendError) -> Self {
        Self::Ssh(russh::Error::SendError)
    }
}
