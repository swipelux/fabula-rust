//! Connections that are not HTTP: to a mail server, a chat, a database. They are encrypted, and certificates are held against those
//! this machine trusts.

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use fabula_core::protocol::AdapterError;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use rustls_platform_verifier::BuilderVerifierExt;

pub fn tls() -> Result<ClientConfig, AdapterError> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let failed = |error: rustls::Error| AdapterError::permanent(format!("TLS cannot be set up: {error}"));
    let builder = ClientConfig::builder_with_provider(provider);
    let builder = builder.with_safe_default_protocol_versions().map_err(failed)?;
    Ok(builder.with_platform_verifier().map_err(failed)?.with_no_client_auth())
}

/// Both ways of a connection, encrypted or not.
pub trait Wire: std::io::Read + std::io::Write + Send {}
impl<T: std::io::Read + std::io::Write + Send> Wire for T {}

pub fn is_this_machine(host: &str) -> bool {
    ["localhost", "127.0.0.1", "::1"].contains(&host)
}

/// How long a read or a write of an open connection may take.
pub struct Patience(TcpStream);

impl Patience {
    pub fn set(&self, patience: Duration) -> Result<(), AdapterError> {
        let set = self.0.set_read_timeout(Some(patience));
        set.and_then(|()| self.0.set_write_timeout(Some(patience)))
            .map_err(|error| AdapterError::transient(format!("the connection broke: {error}")))
    }
}

/// Opens a connection on which nothing takes longer than `patience`. `plain` is without encryption: only for this machine.
pub fn connect(
    host: &str,
    port: u16,
    plain: bool,
    patience: Duration,
) -> Result<(Box<dyn Wire>, Patience), AdapterError> {
    let away =
        |error: std::io::Error| AdapterError::transient(format!("{host}:{port} cannot be reached: {error}"));
    let mut places = (host, port).to_socket_addrs().map_err(away)?;
    let place = places.next().ok_or_else(|| AdapterError::config(format!("no server is called {host}")))?;
    let stream = TcpStream::connect_timeout(&place, Duration::from_secs(15)).map_err(away)?;
    let socket = stream.try_clone().map_err(away)?;
    let wire: Box<dyn Wire> = if plain {
        if !is_this_machine(host) {
            return Err(AdapterError::config("a connection without encryption is only for this machine"));
        }
        Box::new(stream)
    } else {
        let name = ServerName::try_from(host.to_owned())
            .map_err(|_| AdapterError::config(format!("`{host}` is no server's name")))?;
        let secured = ClientConnection::new(Arc::new(tls()?), name);
        let secured =
            secured.map_err(|error| AdapterError::permanent(format!("TLS with {host}: {error}")))?;
        Box::new(StreamOwned::new(secured, stream))
    };
    let how_long = Patience(socket);
    how_long.set(patience)?;
    Ok((wire, how_long))
}
