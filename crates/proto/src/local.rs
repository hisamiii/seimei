//! Local (same-machine) sockets.
//!
//! On Unix these are Unix domain sockets. Windows has no Unix domain sockets in tokio, so a
//! Windows listener binds a loopback TCP port and writes the port number to the socket's path;
//! connecting reads that file back. Callers only ever name a path, so the API can stay the same
//! on both platforms.

#[cfg(unix)]
pub use tokio::net::{UnixListener as LocalListener, UnixStream as LocalStream};
/// The write half a local stream splits into; the reader half stays generic over `AsyncRead`.
#[cfg(unix)]
pub type OwnedWriteHalf = tokio::net::unix::OwnedWriteHalf;
#[cfg(windows)]
pub type OwnedWriteHalf = tokio::net::tcp::OwnedWriteHalf;
/// What `LocalListener::accept` returns beside the stream.
#[cfg(unix)]
pub type LocalAddr = tokio::net::unix::SocketAddr;
#[cfg(windows)]
pub type LocalAddr = std::net::SocketAddr;

#[cfg(windows)]
mod windows {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
    use tokio::net::{TcpListener, TcpStream};

    /// A byte stream to a local socket; see the module comment.
    pub struct LocalStream(TcpStream);

    impl LocalStream {
        pub async fn connect(path: &Path) -> io::Result<LocalStream> {
            let port = read_endpoint(path)?;
            Ok(LocalStream(TcpStream::connect(("127.0.0.1", port)).await?))
        }

        pub fn into_split(self) -> (tokio::net::tcp::OwnedReadHalf, tokio::net::tcp::OwnedWriteHalf) {
            self.0.into_split()
        }
    }

    impl AsyncRead for LocalStream {
        fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.get_mut().0).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for LocalStream {
        fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.get_mut().0).poll_write(cx, buf)
        }

        fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.get_mut().0).poll_flush(cx)
        }

        fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.get_mut().0).poll_shutdown(cx)
        }
    }

    /// A listener named by a path; see the module comment.
    pub struct LocalListener {
        listener: TcpListener,
        path: PathBuf,
    }

    impl LocalListener {
        pub fn bind(path: &Path) -> io::Result<LocalListener> {
            let _ = std::fs::remove_file(path);
            let std_listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
            std_listener.set_nonblocking(true)?;
            let port = std_listener.local_addr()?.port();
            let listener = TcpListener::from_std(std_listener)?;
            if let Some(dir) = path.parent()
                && !dir.as_os_str().is_empty()
            {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(path, port.to_string())?;
            Ok(LocalListener { listener, path: path.to_path_buf() })
        }

        pub async fn accept(&self) -> io::Result<(LocalStream, super::LocalAddr)> {
            let (s, a) = self.listener.accept().await?;
            Ok((LocalStream(s), a))
        }

        pub fn local_addr(&self) -> io::Result<super::LocalAddr> {
            self.listener.local_addr()
        }
    }

    impl Drop for LocalListener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    /// The port a listener wrote to its path.
    fn read_endpoint(path: &Path) -> io::Result<u16> {
        let text = std::fs::read_to_string(path)?;
        text.trim()
            .parse::<u16>()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, format!("{}: not a live local socket", path.display())))
    }
}

#[cfg(windows)]
pub use windows::{LocalListener, LocalStream};
