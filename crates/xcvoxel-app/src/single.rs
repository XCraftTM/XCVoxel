//! Only one launcher works with a data folder. A second start hands its request over to the
//! first one and ends.

use std::io;
use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep, timeout};
use xcvoxel_net::{HashAlgorithm, hash_bytes};

use crate::request::StartRequest;

/// Nobody needs longer to send or read a few file names.
const PATIENCE: Duration = Duration::from_secs(2);
const MAX_REQUEST: u32 = 64 * 1024;

pub enum Claim {
    /// This launcher is the first one. Requests of later ones arrive here.
    First(Requests),
    /// The launcher that runs already took the request.
    HandedOver,
}

/// Become the launcher for a data folder, or pass the request on to the one that is. An error means
/// that there is another launcher which does not answer.
///
/// `wait` is how long the other one gets to end first, which it does after an update.
pub async fn claim(data_root: &Path, request: &StartRequest, wait: Duration) -> io::Result<Claim> {
    let root = data_root.canonicalize().unwrap_or_else(|_| data_root.to_path_buf());
    let hash = hash_bytes(root.to_string_lossy().as_bytes(), HashAlgorithm::Sha1);
    let name = format!("xcvoxel-{}", &hash[..16]);
    let deadline = Instant::now() + wait;
    loop {
        if let Some(requests) = Requests::listen(&name)? {
            return Ok(Claim::First(requests));
        }
        if Instant::now() >= deadline {
            match timeout(PATIENCE, send(&name, request)).await {
                Ok(Ok(())) => return Ok(Claim::HandedOver),
                Err(_) => return Err(io::ErrorKind::TimedOut.into()),
                Ok(Err(err)) if Instant::now() >= deadline + PATIENCE => return Err(err),
                // The other launcher is ending right now, so its place will be free in a moment.
                Ok(Err(_)) => {}
            }
        }
        sleep(Duration::from_millis(100)).await;
    }
}

/// Returns once the other launcher confirmed that it does what the request asks for.
async fn send(name: &str, request: &StartRequest) -> io::Result<()> {
    let raw = serde_json::to_vec(request)?;
    let length = u32::try_from(raw.len()).map_err(io::Error::other)?;
    let mut first = channel::connect(name).await?;
    first.write_u32(length).await?;
    first.write_all(&raw).await?;
    first.flush().await?;
    first.read_u8().await?;
    Ok(())
}

async fn receive(
    mut sender: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
) -> io::Result<Incoming> {
    let length = sender.read_u32().await?;
    if length > MAX_REQUEST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut raw = vec![0; length as usize];
    sender.read_exact(&mut raw).await?;
    let request = serde_json::from_slice(&raw)?;
    let (taken, confirmation) = oneshot::channel();
    tokio::spawn(async move {
        if confirmation.await.is_ok()
            && sender.write_u8(1).await.is_ok()
            && sender.flush().await.is_ok()
        {
            // The confirmation could get lost if this side hung up first.
            let _ = timeout(PATIENCE, sender.read_u8()).await;
        }
    });
    Ok(Incoming { request, taken })
}

/// What a launcher that was started later wants. If nobody takes it, that launcher goes on by
/// itself.
pub struct Incoming {
    request: StartRequest,
    taken: oneshot::Sender<()>,
}

impl Incoming {
    pub fn take(self) -> StartRequest {
        let _ = self.taken.send(());
        self.request
    }
}

impl From<StartRequest> for Incoming {
    /// For requests that come from the system instead of another launcher.
    fn from(request: StartRequest) -> Self {
        Self { request, taken: oneshot::channel().0 }
    }
}

/// Requests of launchers that were started later.
pub struct Requests(channel::Listener);

impl Requests {
    fn listen(name: &str) -> io::Result<Option<Self>> {
        Ok(channel::Listener::bind(name)?.map(Self))
    }

    pub async fn next(&mut self) -> Incoming {
        loop {
            let Ok(sender) = self.0.accept().await else {
                sleep(Duration::from_millis(200)).await;
                continue;
            };
            if let Ok(Ok(incoming)) = timeout(PATIENCE, receive(sender)).await {
                return incoming;
            }
        }
    }
}

#[cfg(windows)]
mod channel {
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    use super::{AsyncRead, AsyncWrite, Duration, io, sleep};

    /// Windows' answer when somebody else owns the pipe, or serves another client right now.
    const ACCESS_DENIED: i32 = 5;
    const PIPE_BUSY: i32 = 231;

    pub struct Listener {
        address: String,
        waiting: NamedPipeServer,
    }

    fn address(name: &str) -> String {
        format!(r"\\.\pipe\{name}")
    }

    impl Listener {
        pub fn bind(name: &str) -> io::Result<Option<Self>> {
            let address = address(name);
            match ServerOptions::new().first_pipe_instance(true).create(&address) {
                Ok(waiting) => Ok(Some(Self { address, waiting })),
                Err(err) if err.raw_os_error() == Some(ACCESS_DENIED) => Ok(None),
                Err(err) => Err(err),
            }
        }

        pub async fn accept(
            &mut self,
        ) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>> {
            self.waiting.connect().await?;
            // The next launcher needs a free end while this one is served.
            let next = ServerOptions::new().create(&self.address)?;
            Ok(std::mem::replace(&mut self.waiting, next))
        }
    }

    pub async fn connect(name: &str) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + use<>> {
        loop {
            match ClientOptions::new().open(address(name)) {
                Err(err) if err.raw_os_error() == Some(PIPE_BUSY) => {
                    sleep(Duration::from_millis(50)).await;
                }
                result => return result,
            }
        }
    }
}

#[cfg(unix)]
mod channel {
    use std::path::PathBuf;

    use tokio::net::{UnixListener, UnixStream};

    use super::{AsyncRead, AsyncWrite, io};

    pub struct Listener {
        path: PathBuf,
        socket: UnixListener,
    }

    /// Socket paths have to be short, so they cannot be inside of the data folder.
    fn address(name: &str) -> PathBuf {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        runtime
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("{name}.sock"))
    }

    impl Listener {
        pub fn bind(name: &str) -> io::Result<Option<Self>> {
            let path = address(name);
            match UnixListener::bind(&path) {
                Ok(socket) => Ok(Some(Self { path, socket })),
                Err(err) if err.kind() == io::ErrorKind::AddrInUse => {
                    if std::os::unix::net::UnixStream::connect(&path).is_ok() {
                        return Ok(None);
                    }
                    // Left behind by a launcher that did not end properly.
                    std::fs::remove_file(&path)?;
                    Ok(Some(Self { socket: UnixListener::bind(&path)?, path }))
                }
                Err(err) => Err(err),
            }
        }

        pub async fn accept(
            &mut self,
        ) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>> {
            Ok(self.socket.accept().await?.0)
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    pub async fn connect(name: &str) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + use<>> {
        UnixStream::connect(address(name)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::OpenTarget;

    #[tokio::test]
    async fn a_second_start_hands_its_request_over() {
        let dir = tempfile::tempdir().expect("temp dir");
        let nothing = StartRequest::default();
        let at_once = Duration::ZERO;
        let Ok(Claim::First(mut requests)) = claim(dir.path(), &nothing, at_once).await else {
            panic!("the first start has to become the launcher");
        };
        for name in ["one.mrpack", "two.mrpack"] {
            let request = StartRequest {
                open: vec![OpenTarget::Pack(name.into())],
                ..StartRequest::default()
            };
            let second = claim(dir.path(), &request, at_once);
            let received = async { requests.next().await.take() };
            let (second, received) = tokio::join!(second, timeout(PATIENCE, received));
            assert!(matches!(second, Ok(Claim::HandedOver)));
            assert_eq!(received.expect("in time"), request);
        }

        let other = tempfile::tempdir().expect("temp dir");
        assert!(
            matches!(claim(other.path(), &nothing, at_once).await, Ok(Claim::First(_))),
            "another data folder has its own launcher"
        );
        // Nobody listens any more, so nothing may be handed over.
        assert!(claim(dir.path(), &nothing, at_once).await.is_err());
        // After an update, the new version takes over as soon as the old one is gone.
        let new_version = claim(dir.path(), &nothing, Duration::from_secs(10));
        let old_version = async {
            sleep(Duration::from_millis(150)).await;
            drop(requests);
        };
        let (new_version, ()) = tokio::join!(new_version, old_version);
        let Ok(Claim::First(mut requests)) = new_version else {
            panic!("the new version has to take over");
        };

        // A launcher that is ending does not take the request any more.
        let next = claim(dir.path(), &nothing, at_once);
        let ending = async {
            drop(requests.next().await);
            drop(requests);
        };
        let (next, ()) = tokio::join!(next, ending);
        assert!(matches!(next, Ok(Claim::First(_))));
    }
}
