//! `cop://` links the system opens the app with: tapped in a browser or another app, or passed on
//! the command line. They wait here until the UI takes them and opens their order.
//!
//! - Android hands them over in the intent that starts or resumes `MainActivity`;
//! - Linux and Windows start the app with the link as an argument. If the app already runs, the
//!   new process forwards the link to it ([`forward`]) and ends, so the wallet is never opened
//!   twice;
//! - macOS sends running and starting apps alike an Apple Event ([`macos`]).

use std::{
    collections::VecDeque,
    future::poll_fn,
    sync::Mutex,
    task::{Poll, Waker},
};

#[cfg(target_os = "macos")]
pub mod macos;

/// The links the UI has not taken yet, and what wakes it when one arrives.
static QUEUE: Mutex<(VecDeque<String>, Option<Waker>)> = Mutex::new((VecDeque::new(), None));

/// Whether `text` is a link for the app to open.
pub fn is_link(text: &str) -> bool {
    text.get(..6)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("cop://"))
}

/// Queues `link` for the UI, from any thread.
pub fn deliver(link: String) {
    let link = link.trim().to_string();
    if !is_link(&link) {
        return;
    }
    let waker = {
        let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        queue.0.push_back(link);
        queue.1.take()
    };
    if let Some(waker) = waker {
        waker.wake();
    }
}

/// The next link opened with the app, once there is one.
pub async fn next() -> String {
    poll_fn(|cx| {
        let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        match queue.0.pop_front() {
            Some(link) => Poll::Ready(link),
            None => {
                queue.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    })
    .await
}

#[cfg(not(target_os = "android"))]
pub use desktop::*;

#[cfg(not(target_os = "android"))]
mod desktop {
    //! One instance per data directory: the first listens on a loopback port, written to a file
    //! there, for the links later launches forward to it.

    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
        path::PathBuf,
        time::Duration,
    };

    use super::{deliver, is_link};

    /// What a forwarded link starts with, so nothing else that happens to listen on the port
    /// takes it.
    const GREETING: &str = "caskade-link ";
    /// What the running instance answers once it has the link.
    const TAKEN: &str = "ok";
    /// The longest line a forwarded link may take.
    const MAX_LINE: u64 = 64 * 1024;

    fn port_file() -> PathBuf {
        crate::storage::data_dir().join("links.port")
    }

    /// The link in the command line `args` (the program's name left out), if there is one.
    pub fn link_in(args: impl IntoIterator<Item = String>) -> Option<String> {
        args.into_iter().find(|arg| is_link(arg))
    }

    /// Hands `link` to the instance of the app already running, if there is one. Returns whether
    /// it took it.
    pub fn forward(link: &str) -> bool {
        let send = || -> std::io::Result<bool> {
            let port: u16 = std::fs::read_to_string(port_file())?
                .trim()
                .parse()
                .map_err(std::io::Error::other)?;
            let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(500))?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            stream.write_all(format!("{GREETING}{}\n", link.trim()).as_bytes())?;
            let mut answer = String::new();
            BufReader::new(stream).read_line(&mut answer)?;
            Ok(answer.trim() == TAKEN)
        };
        send().unwrap_or(false)
    }

    /// Takes the links later launches forward, for as long as the app runs.
    pub fn listen() {
        let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) else {
            return;
        };
        let Ok(address) = listener.local_addr() else {
            return;
        };
        let _ = std::fs::create_dir_all(crate::storage::data_dir());
        if std::fs::write(port_file(), address.port().to_string()).is_err() {
            return;
        }
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = take(stream);
            }
        });
    }

    fn take(stream: TcpStream) -> std::io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut line = String::new();
        BufReader::new((&stream).take(MAX_LINE)).read_line(&mut line)?;
        if let Some(link) = line.trim().strip_prefix(GREETING) {
            deliver(link.to_string());
            (&stream).write_all(format!("{TAKEN}\n").as_bytes())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_cop_uris() {
        assert!(is_link("cop://abc#amount=1"));
        assert!(is_link("COP://abc"));
        assert!(!is_link("cop:/abc"));
        assert!(!is_link("--flag"));
        assert!(!is_link("é"));
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn the_link_is_found_among_the_arguments() {
        let args = ["--verbose", "cop://abc"].map(String::from);
        assert_eq!(link_in(args).as_deref(), Some("cop://abc"));
        assert_eq!(link_in(["x".to_string()]), None);
    }
}
